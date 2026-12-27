use crate::device::{
    collect_still_playlist, is_dcvid, is_gif, is_video, load_still, playlist_signature,
    gif_frame_index_at, gif_next_boundary, load_gif_first, push_gif_cache,
    spawn_gif_thumb_rgba, spawn_preview_rgba, DcVidClip, DeviceStatus, DigitalPreset, DigitalSlot,
    GifEvent, GifStream, ImageTransition, LmDeviceState, LmMode, MediaPlayer, Rgb565Frame,
    TransitionInterval, VideoStream,
};
use crate::monitor::SystemSnapshot;
use crate::settings::{format_watts, TempUnit};
use crate::theme::{self, ACCENT, BG_INPUT, TEXT, TEXT_DIM, TEXT_MUTED};
use crate::ui::crop_modal::{jobs_from_paths, CropCommit, CropModal};
use crate::ui::widgets::{cpu_temp_service_hint, dashed_add_tile, radio_row};
use egui::{ColorImage, ComboBox, RichText, Sense, TextureHandle, Ui, Vec2};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};

/// UI 预览动态播放（GIF / 视频），静图不走这里。
enum PreviewAnim {
    Gif {
        stream: Option<GifStream>,
        frames: Vec<Rgb565Frame>,
        starts: Vec<Duration>,
        decoded: Duration,
        done: bool,
        started: Instant,
    },
    Video {
        path: PathBuf,
        stream: Option<VideoStream>,
        /// 后台打开 FFmpeg，避免卡 UI
        opening: Option<Receiver<Result<VideoStream, String>>>,
    },
    DcVid {
        clip: DcVidClip,
        /// 墙钟起点：用 elapsed/delay 直接算帧号，落后即跳帧
        started: Instant,
        file: std::fs::File,
    },
}

pub struct DeviceUiExtras {
    pub textures: HashMap<String, TextureHandle>,
    pub preview: Option<TextureHandle>,
    pub preview_path: Option<String>,
    pub toast: Option<String>,
    /// 异步缩略图
    thumb_rx: Vec<(String, Receiver<Result<(u32, u32, Vec<u8>), String>>)>,
    /// 上传框选弹窗
    crop: Option<CropModal>,
    /// GIF/视频循环预览
    preview_anim: Option<PreviewAnim>,
    /// 静图切换预览（与 daemon MediaPlayer 同逻辑）
    image_player: Option<MediaPlayer>,
    image_player_sig: u64,
    image_out: Vec<u8>,
    /// 与播放列表对齐的静图路径，轮播时用来移动选中框
    slideshow_paths: Vec<String>,
    /// 上次写入预览纹理的像素，避免重复 tex.set 闪烁
    preview_pixels: Option<Vec<u8>>,
}

impl Default for DeviceUiExtras {
    fn default() -> Self {
        Self {
            textures: HashMap::new(),
            preview: None,
            preview_path: None,
            toast: None,
            thumb_rx: Vec::new(),
            crop: None,
            preview_anim: None,
            image_player: None,
            image_player_sig: 0,
            image_out: vec![0u8; 320 * 240 * 2],
            slideshow_paths: Vec::new(),
            preview_pixels: None,
        }
    }
}

impl DeviceUiExtras {
    fn clear_preview(&mut self) {
        self.preview = None;
        self.preview_path = None;
        self.preview_anim = None;
        self.image_player = None;
        self.image_player_sig = 0;
        self.slideshow_paths.clear();
        self.preview_pixels = None;
    }

    fn clear_image_slideshow(&mut self) {
        self.image_player = None;
        self.image_player_sig = 0;
        self.slideshow_paths.clear();
    }

    fn slideshow_highlight_path(&self) -> Option<&str> {
        let player = self.image_player.as_ref()?;
        self.slideshow_paths
            .get(player.highlight_index())
            .map(String::as_str)
    }

    fn set_preview_rgba(&mut self, ctx: &egui::Context, rgba: &[u8], w: usize, h: usize) {
        let color = ColorImage::from_rgba_unmultiplied([w, h], rgba);
        if let Some(tex) = &mut self.preview {
            tex.set(color, Default::default());
        } else {
            self.preview = Some(ctx.load_texture("mm_preview", color, Default::default()));
        }
    }

    fn set_preview_frame(&mut self, ctx: &egui::Context, frame: &Rgb565Frame) {
        let img = frame.to_rgba_preview();
        self.set_preview_rgba(ctx, img.as_raw(), img.width() as usize, img.height() as usize);
    }

    fn poll_async(&mut self, ctx: &egui::Context) {
        let mut pending = Vec::new();
        let mut done: Vec<(String, ColorImage)> = Vec::new();
        for (path, rx) in self.thumb_rx.drain(..) {
            match rx.try_recv() {
                Ok(Ok((w, h, rgba))) => {
                    if let Some(img) = image::RgbaImage::from_raw(w, h, rgba) {
                        let thumb = image::imageops::resize(
                            &img,
                            72,
                            72,
                            image::imageops::FilterType::Triangle,
                        );
                        done.push((
                            path,
                            ColorImage::from_rgba_unmultiplied([72, 72], thumb.as_raw()),
                        ));
                    }
                }
                Ok(Err(_)) => {}
                Err(std::sync::mpsc::TryRecvError::Empty) => pending.push((path, rx)),
                Err(_) => {}
            }
        }
        self.thumb_rx = pending;
        for (path, color) in done {
            self.textures.insert(
                path.clone(),
                ctx.load_texture(format!("thumb_{path}"), color, Default::default()),
            );
        }
        if !self.thumb_rx.is_empty() {
            ctx.request_repaint_after(Duration::from_millis(120));
        }

        self.tick_live_preview(ctx);
    }

    fn tick_image_slideshow(&mut self, ctx: &egui::Context, device: &LmDeviceState) {
        if !wants_image_slideshow(device) {
            return;
        }
        let sleep = {
            let Some(player) = self.image_player.as_mut() else {
                return;
            };
            let ok = player.compose_into(&mut self.image_out, device.transition, device.interval);
            let sleep = player.suggested_sleep_ms(device.interval);
            if !ok {
                ctx.request_repaint_after(Duration::from_millis(sleep));
                return;
            }
            sleep
        };
        // 画面没变就别 tex.set，避免预览区闪一下
        if self.preview_pixels.as_deref() != Some(self.image_out.as_slice()) {
            let frame = Rgb565Frame {
                pixels: self.image_out.clone(),
                delay: None,
            };
            self.set_preview_frame(ctx, &frame);
            self.preview_pixels = Some(self.image_out.clone());
        }
        if let Some(path) = self.slideshow_highlight_path() {
            self.preview_path = Some(path.to_string());
        }
        ctx.request_repaint_after(Duration::from_millis(sleep));
    }

    fn tick_live_preview(&mut self, ctx: &egui::Context) {
        if self.image_player.is_some() {
            return;
        }
        // 需要后台重新打开解码时：丢掉旧流，发起 opening
        let spawn_open = match &self.preview_anim {
            Some(PreviewAnim::Video {
                path,
                stream: None,
                opening: None,
            }) => Some(path.clone()),
            Some(PreviewAnim::Video {
                path,
                stream: Some(s),
                opening: None,
            }) if s.ended() || s.path() != path.as_path() => Some(path.clone()),
            _ => None,
        };
        if let Some(path) = spawn_open {
            let (tx, rx) = std::sync::mpsc::channel();
            let path_bg = path.clone();
            std::thread::Builder::new()
                .name("ui-video-open".into())
                .spawn(move || {
                    let _ = tx.send(VideoStream::open(&path_bg));
                })
                .ok();
            self.preview_anim = Some(PreviewAnim::Video {
                path,
                stream: None,
                opening: Some(rx),
            });
        }

        let mut rgba_frame: Option<Vec<u8>> = None;
        let mut gif_update: Option<(Vec<u8>, Duration)> = None;
        let mut dcvid_delay: Option<Duration> = None;
        let mut open_err: Option<String> = None;
        let mut opened: Option<VideoStream> = None;

        {
            let Some(anim) = self.preview_anim.as_mut() else {
                return;
            };
            match anim {
                PreviewAnim::Gif {
                    stream,
                    frames,
                    starts,
                    decoded,
                    done,
                    started,
                    ..
                } => {
                    if let Some(s) = stream.as_ref() {
                        while let Some(ev) = s.try_next() {
                            match ev {
                                GifEvent::Frame(frame) => {
                                    push_gif_cache(frames, starts, decoded, frame);
                                }
                                GifEvent::Finished => {
                                    *done = true;
                                    *stream = None;
                                    break;
                                }
                                GifEvent::Failed(e) => {
                                    open_err = Some(e);
                                    break;
                                }
                            }
                        }
                    }
                    if frames.is_empty() {
                        ctx.request_repaint_after(Duration::from_millis(16));
                    } else if !decoded.is_zero() {
                        let elapsed = started.elapsed();
                        let index = if *done {
                            gif_frame_index_at(starts, *decoded, elapsed)
                        } else if elapsed >= *decoded {
                            frames.len() - 1
                        } else {
                            gif_frame_index_at(starts, *decoded, elapsed)
                        };
                        let rgba = frames[index.min(frames.len() - 1)]
                            .to_rgba_preview()
                            .into_raw();
                        let t = if *done {
                            Duration::from_nanos(
                                (elapsed.as_nanos() % decoded.as_nanos().max(1)) as u64,
                            )
                        } else {
                            elapsed.min(*decoded)
                        };
                        let remain = gif_next_boundary(starts, *decoded, index)
                            .saturating_sub(t)
                            .max(Duration::from_millis(1));
                        gif_update = Some((rgba, remain));
                    }
                }
                PreviewAnim::Video {
                    stream, opening, ..
                } => {
                    if let Some(rx) = opening.take() {
                        match rx.try_recv() {
                            Ok(Ok(s)) => opened = Some(s),
                            Ok(Err(e)) => open_err = Some(e),
                            Err(std::sync::mpsc::TryRecvError::Empty) => {
                                *opening = Some(rx);
                                ctx.request_repaint_after(Duration::from_millis(50));
                            }
                            Err(_) => open_err = Some("预览启动中断".into()),
                        }
                    }
                    if let Some(s) = stream.as_ref() {
                        let mut last = None;
                        while let Some(f) = s.try_next() {
                            last = Some(f);
                        }
                        if let Some(pixels) = last {
                            let frame = Rgb565Frame {
                                pixels,
                                delay: None,
                            };
                            rgba_frame = Some(frame.to_rgba_preview().into_raw());
                        }
                    }
                    let ft = stream
                        .as_ref()
                        .map(|s| s.frame_time())
                        .unwrap_or_else(VideoStream::default_frame_time);
                    ctx.request_repaint_after(ft);
                }
                PreviewAnim::DcVid {
                    clip,
                    started,
                    file,
                } => {
                    let d = clip.delay();
                    let n = clip.frame_count.max(1);
                    let elapsed = started.elapsed();
                    let idx = if d.is_zero() {
                        0
                    } else {
                        ((elapsed.as_nanos() / d.as_nanos().max(1)) as u32) % n
                    };
                    let mut pixels = vec![0u8; 320 * 240 * 2];
                    if crate::device::read_dcvid_frame_at(file, idx, &mut pixels).is_ok() {
                        let frame = Rgb565Frame {
                            pixels,
                            delay: Some(d),
                        };
                        rgba_frame = Some(frame.to_rgba_preview().into_raw());
                    }
                    let into_frame = elapsed.as_nanos() % d.as_nanos().max(1);
                    let remain = d.saturating_sub(Duration::from_nanos(into_frame as u64));
                    dcvid_delay = Some(remain.max(Duration::from_millis(1)));
                }
            }
        }

        if let Some(e) = open_err {
            self.toast = Some(format!("预览失败: {e}"));
            self.preview_anim = None;
            return;
        }
        if let Some(s) = opened {
            if let Some(PreviewAnim::Video { stream, opening, .. }) = self.preview_anim.as_mut() {
                *stream = Some(s);
                *opening = None;
            }
        }
        if let Some((rgba, delay)) = gif_update {
            self.set_preview_rgba(ctx, &rgba, 320, 240);
            ctx.request_repaint_after(delay);
        }
        if let Some(rgba) = rgba_frame {
            self.set_preview_rgba(ctx, &rgba, 320, 240);
        }
        if let Some(d) = dcvid_delay {
            ctx.request_repaint_after(d);
        }
    }

    fn request_video_thumb(&mut self, path: &str) {
        self.request_async_thumb(path, false);
    }

    fn request_gif_thumb(&mut self, path: &str) {
        self.request_async_thumb(path, true);
    }

    fn request_async_thumb(&mut self, path: &str, gif: bool) {
        if self.textures.contains_key(path) {
            return;
        }
        if self.thumb_rx.iter().any(|(p, _)| p == path) {
            return;
        }
        let rx = if gif {
            spawn_gif_thumb_rgba(PathBuf::from(path))
        } else {
            spawn_preview_rgba(PathBuf::from(path))
        };
        self.thumb_rx.push((path.to_string(), rx));
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeviceDetailAction {
    Stay,
    Back,
    OpenSettings,
}

pub fn show_device(
    ui: &mut Ui,
    device: &mut LmDeviceState,
    snap: &SystemSnapshot,
    temp_unit: TempUnit,
    usb_status: &DeviceStatus,
    extras: &mut DeviceUiExtras,
) -> DeviceDetailAction {
    let mut go_back = false;
    ui.horizontal(|ui| {
        let back = ui.add(
            egui::Label::new(RichText::new("‹  设备").color(ACCENT).size(20.0).strong())
                .sense(Sense::click()),
        );
        if back.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        if back.clicked() {
            go_back = true;
        }
        ui.label(
            RichText::new(format!(" / {}", device.model))
                .color(TEXT)
                .size(20.0)
                .strong(),
        );
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let (label, color) = if usb_status.connected {
                // 展示瞬时 FPS，避免累计帧数一直涨看起来像在「堆」
                (
                    format!("USB 已连接 · 约 {:.1} FPS", usb_status.push_fps),
                    ACCENT,
                )
            } else if let Some(err) = &usb_status.last_error {
                (format!("{err}"), TEXT_MUTED)
            } else {
                ("未连接 · 预览模式".into(), TEXT_MUTED)
            };
            ui.label(RichText::new(label).color(color).size(12.0));
        });
    });
    ui.add_space(4.0);
    ui.separator();
    ui.add_space(10.0);
    let open_settings = cpu_temp_service_hint(ui, snap.cpu_temp_c);

    ui.horizontal(|ui| {
        ui.label(RichText::new("个性化设置").color(TEXT_DIM).size(13.0));
        let before = device.mode;
        ComboBox::from_id_salt("lm_mode")
            .selected_text(device.mode.label())
            .width(140.0)
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut device.mode, LmMode::Multimedia, "多媒体模式");
                ui.selectable_value(&mut device.mode, LmMode::Digital, "数字模式");
            });
        if device.mode != before {
            device.push_config();
        }
    });
    ui.add_space(10.0);

    if let Some(msg) = &extras.toast {
        ui.colored_label(theme::WARN, msg);
        ui.add_space(6.0);
    }

    // 左右各半：左亮度（无卡片），右预览+底部选项同宽
    ui.columns(2, |cols| {
        show_brightness_panel(&mut cols[0], device);
        match device.mode {
            LmMode::Multimedia => show_multimedia(&mut cols[1], device, extras),
            LmMode::Digital => show_digital(&mut cols[1], device, snap, temp_unit),
        }
    });

    poll_crop_modal(ui.ctx(), device, extras);
    if open_settings {
        DeviceDetailAction::OpenSettings
    } else if go_back {
        DeviceDetailAction::Back
    } else {
        DeviceDetailAction::Stay
    }
}

fn poll_crop_modal(ctx: &egui::Context, device: &mut LmDeviceState, extras: &mut DeviceUiExtras) {
    let outcome = {
        let Some(modal) = extras.crop.as_mut() else {
            return;
        };
        if modal.is_finished() {
            CropOutcome::Close
        } else if let Some((commit, next)) = modal.show(ctx) {
            CropOutcome::Commit { commit, next }
        } else if modal.is_finished() {
            CropOutcome::Close
        } else {
            CropOutcome::Idle
        }
    };
    match outcome {
        CropOutcome::Commit { commit, next } => {
            apply_crop_commit(device, extras, commit);
            extras.crop = next;
        }
        CropOutcome::Close => extras.crop = None,
        CropOutcome::Idle => {}
    }
}

enum CropOutcome {
    Idle,
    Close,
    Commit {
        commit: CropCommit,
        next: Option<CropModal>,
    },
}

fn apply_crop_commit(
    device: &mut LmDeviceState,
    extras: &mut DeviceUiExtras,
    commit: CropCommit,
) {
    match commit {
        CropCommit::Still(path) => {
            let s = path.to_string_lossy().to_string();
            if !device.images.contains(&s) {
                device.images.push(s.clone());
            }
            extras.clear_preview();
            extras.preview_path = Some(s.clone());
            device.focus_path = Some(s);
            device.restart_slideshow();
        }
        CropCommit::Gif(path) => {
            let s = path.to_string_lossy().to_string();
            if !device.gifs.contains(&s) {
                device.gifs.push(s.clone());
            }
            extras.clear_preview();
            extras.preview_path = Some(s.clone());
            device.focus_path = Some(s);
        }
        CropCommit::Video(path) => {
            let s = path.to_string_lossy().to_string();
            if !device.videos.contains(&s) {
                device.videos.push(s.clone());
            }
            extras.request_video_thumb(&s);
            extras.clear_preview();
            extras.preview_path = Some(s.clone());
            device.focus_path = Some(s);
        }
    }
    extras.toast = None;
    device.push_config();
}

fn show_brightness_panel(ui: &mut Ui, device: &mut LmDeviceState) {
    section_label(ui, "亮度控制");
    let mut level = device.brightness.clamp(10, 100) as f32;
    // 适中长度，与官方 UI 相近，不占满左栏
    ui.spacing_mut().slider_width = 220.0;
    let resp = ui.add(
        egui::Slider::new(&mut level, 10.0..=100.0)
            .show_value(false)
            .clamping(egui::SliderClamping::Always),
    );
    // 拖动中只改本地显示；松手（或点击步进）再写入配置，供 daemon 下发
    if resp.changed() {
        device.brightness = level.round() as u16;
    }
    if resp.drag_stopped() || (resp.changed() && !ui.input(|i| i.pointer.primary_down())) {
        device.push_config();
    }
}

fn show_multimedia(ui: &mut Ui, device: &mut LmDeviceState, extras: &mut DeviceUiExtras) {
    refresh_preview(ui.ctx(), device, extras);
    extras.poll_async(ui.ctx());
    extras.tick_image_slideshow(ui.ctx(), device);

    egui::ScrollArea::vertical()
        .id_salt("mm_right")
        .show(ui, |ui| {
            ui.label(RichText::new("预览").color(ACCENT).size(13.0).strong());
            ui.add_space(8.0);
            theme::card_frame().show(ui, |ui| {
                stretch_card_width(ui);
                ui.add_space(16.0);
                paint_preview_frame(ui, extras, !device.videos.is_empty());
                ui.add_space(16.0);
            });

            ui.add_space(12.0);
            theme::card_frame().show(ui, |ui| {
                    stretch_card_width(ui);
                    section_label(ui, "图片");
                    ui.horizontal_wrapped(|ui| {
                        if dashed_add_tile(ui, Vec2::splat(72.0), "添加") {
                            pick_images(device, extras, false);
                        }
                        let mut remove: Option<usize> = None;
                        let mut preview: Option<String> = None;
                        let ctx = ui.ctx().clone();
                        let showing = extras
                            .slideshow_highlight_path()
                            .map(str::to_string)
                            .or_else(|| device.focus_path.clone());
                        for (i, path) in device.images.iter().enumerate() {
                            let selected = showing.as_deref() == Some(path.as_str());
                            match media_thumb(ui, &ctx, path, &mut extras.textures, selected) {
                                ThumbAction::Delete => remove = Some(i),
                                ThumbAction::Preview => preview = Some(path.clone()),
                                ThumbAction::None => {}
                            }
                        }
                        if let Some(p) = preview {
                            set_media_focus(device, extras, p);
                        }
                        if let Some(i) = remove {
                            let removed = device.images.remove(i);
                            if device.focus_path.as_deref() == Some(removed.as_str()) {
                                device.focus_path = None;
                            }
                            device.restart_slideshow();
                            device.push_config();
                            extras.clear_preview();
                        }
                    });

                    ui.add_space(12.0);
                    section_label(ui, "图片切换动画");
                    // 每项都要画，不能写成 ||：点中前一项时后续选项仍需占位。
                    let mut trans_changed = false;
                    trans_changed |=
                        radio_row(ui, &mut device.transition, ImageTransition::Single, "单张图片");
                    trans_changed |=
                        radio_row(ui, &mut device.transition, ImageTransition::Slide, "平移");
                    trans_changed |=
                        radio_row(ui, &mut device.transition, ImageTransition::Fade, "淡入/淡出");
                    if trans_changed {
                        if device.transition == ImageTransition::Single {
                            if let Some(path) = extras.slideshow_highlight_path() {
                                device.focus_path = Some(path.to_string());
                            }
                        } else {
                            device.restart_slideshow();
                        }
                        device.push_config();
                    }

                    ui.add_space(12.0);
                    section_label(ui, "图片切换时间");
                    let mut interval_changed = false;
                    interval_changed |=
                        radio_row(ui, &mut device.interval, TransitionInterval::Sec3, "3 s");
                    interval_changed |=
                        radio_row(ui, &mut device.interval, TransitionInterval::Sec5, "5 s");
                    interval_changed |=
                        radio_row(ui, &mut device.interval, TransitionInterval::Sec7, "7 s");
                    if interval_changed {
                        device.restart_slideshow();
                        device.push_config();
                    }

                    ui.add_space(12.0);
                    section_label(ui, "GIF");
                    ui.horizontal_wrapped(|ui| {
                        if dashed_add_tile(ui, Vec2::splat(72.0), "添加") {
                            pick_images(device, extras, true);
                        }
                        let mut remove: Option<usize> = None;
                        let mut preview: Option<String> = None;
                        for path in &device.gifs {
                            extras.request_gif_thumb(path);
                        }
                        let ctx = ui.ctx().clone();
                        for (i, path) in device.gifs.iter().enumerate() {
                            let selected = device.focus_path.as_deref() == Some(path.as_str());
                            match media_thumb(ui, &ctx, path, &mut extras.textures, selected) {
                                ThumbAction::Delete => remove = Some(i),
                                ThumbAction::Preview => preview = Some(path.clone()),
                                ThumbAction::None => {}
                            }
                        }
                        if let Some(p) = preview {
                            set_media_focus(device, extras, p);
                        }
                        if let Some(i) = remove {
                            let removed = device.gifs.remove(i);
                            if device.focus_path.as_deref() == Some(removed.as_str()) {
                                device.focus_path = None;
                            }
                            device.push_config();
                            extras.clear_preview();
                        }
                    });

                    ui.add_space(12.0);
                    section_label(ui, "视频");
                    ui.add_space(6.0);
                    ui.horizontal_wrapped(|ui| {
                        if dashed_add_tile(ui, Vec2::splat(72.0), "添加") {
                            pick_videos(device, extras);
                        }
                        let mut remove: Option<usize> = None;
                        let mut preview: Option<String> = None;
                        for path in &device.videos {
                            extras.request_video_thumb(path);
                        }
                        let ctx = ui.ctx().clone();
                        for (i, path) in device.videos.iter().enumerate() {
                            let selected = device.focus_path.as_deref() == Some(path.as_str());
                            match media_thumb(ui, &ctx, path, &mut extras.textures, selected) {
                                ThumbAction::Delete => remove = Some(i),
                                ThumbAction::Preview => preview = Some(path.clone()),
                                ThumbAction::None => {}
                            }
                        }
                        if let Some(p) = preview {
                            set_media_focus(device, extras, p);
                        }
                        if let Some(i) = remove {
                            let path = device.videos.remove(i);
                            if device.focus_path.as_deref() == Some(path.as_str()) {
                                device.focus_path = None;
                            }
                            let _ = std::fs::remove_file(&path);
                            device.push_config();
                            extras.clear_preview();
                        }
                    });
            });
        });
}

/// 让卡片吃满右栏可用宽度，避免内容较窄时上下卡片不等宽。
fn stretch_card_width(ui: &mut Ui) {
    let w = ui.available_width();
    let _ = ui.allocate_exact_size(Vec2::new(w, 0.0), Sense::hover());
}

/// LM 屏 320×240 → 4:3。居中显示，不铺满整栏；厚深灰边框。
fn paint_lcd_bezel(ui: &mut Ui) -> egui::Rect {
    const ASPECT: f32 = 320.0 / 240.0;
    const BEZEL: f32 = 12.0;
    // 预览框固定适中尺寸，不占满整张卡片宽度
    const MAX_OUTER_W: f32 = 300.0;

    let outer_w = ui.available_width().min(MAX_OUTER_W).max(180.0);
    let screen_w = (outer_w - BEZEL * 2.0).max(80.0);
    let screen_h = screen_w / ASPECT;
    let outer_h = screen_h + BEZEL * 2.0;

    let mut outer = egui::Rect::NOTHING;
    ui.horizontal(|ui| {
        let spare = (ui.available_width() - outer_w).max(0.0);
        ui.add_space(spare * 0.5);
        let (rect, _) = ui.allocate_exact_size(Vec2::new(outer_w, outer_h), Sense::hover());
        outer = rect;
    });
    if !outer.is_positive() {
        return outer;
    }

    let shell = egui::Color32::from_rgb(48, 52, 58);
    let shell_edge = egui::Color32::from_rgb(32, 35, 40);
    ui.painter().rect_filled(outer, 5.0, shell);
    ui.painter().rect_stroke(
        outer,
        5.0,
        egui::Stroke::new(1.0_f32, shell_edge),
        egui::StrokeKind::Outside,
    );
    let lip = outer.shrink(3.5);
    ui.painter()
        .rect_filled(lip, 3.0, egui::Color32::from_rgb(26, 28, 32));

    let screen = outer.shrink(BEZEL);
    ui.painter()
        .rect_filled(screen, 2.0, egui::Color32::from_rgb(8, 10, 12));
    ui.painter().rect_stroke(
        screen,
        2.0,
        egui::Stroke::new(1.0_f32, egui::Color32::from_rgb(62, 66, 72)),
        egui::StrokeKind::Outside,
    );
    screen
}

fn paint_preview_frame(ui: &mut Ui, extras: &DeviceUiExtras, has_videos: bool) {
    let screen = paint_lcd_bezel(ui);
    if !screen.is_positive() {
        return;
    }

    if let Some(tex) = &extras.preview {
        egui::Image::new(tex)
            .fit_to_exact_size(screen.size())
            .maintain_aspect_ratio(false)
            .paint_at(ui, screen);
    } else if extras.preview_anim.is_none() {
        let hint = if has_videos {
            "视频已添加；预览需 FFmpeg"
        } else {
            "添加媒体后在此预览"
        };
        ui.painter().text(
            screen.center(),
            egui::Align2::CENTER_CENTER,
            hint,
            egui::FontId::proportional(13.0),
            TEXT_MUTED,
        );
    }
}

/// 预览选中项；GIF/视频会锁定只播该项，静图在平移/淡入下仍参与轮播。
fn set_media_focus(device: &mut LmDeviceState, extras: &mut DeviceUiExtras, path: String) {
    extras.clear_preview();
    extras.preview_path = Some(path.clone());
    let image_focus = device.images.iter().any(|p| p == &path);
    let focus_changed = device.focus_path.as_deref() != Some(path.as_str());
    if focus_changed {
        device.focus_path = Some(path);
    }
    if image_focus {
        // 点选静图后从这一张重新轮播，预览和冷头屏一起对齐
        device.restart_slideshow();
        device.push_config();
    } else if focus_changed {
        device.push_config();
    }
}

fn wants_image_slideshow(device: &LmDeviceState) -> bool {
    if device.images.len() < 2 || device.transition == ImageTransition::Single {
        return false;
    }
    if let Some(focus) = device.focus_path.as_deref() {
        let p = Path::new(focus);
        if is_gif(p) || is_video(p) || is_dcvid(p) {
            return false;
        }
    }
    true
}

fn pick_videos(_device: &mut LmDeviceState, extras: &mut DeviceUiExtras) {
    let Some(paths) = rfd::FileDialog::new()
        .add_filter("视频", &["mp4", "avi", "mkv", "mov", "webm", "wmv", "m4v"])
        .pick_files()
    else {
        return;
    };

    let mut jobs = Vec::new();
    for path in paths {
        if !is_video(&path) {
            extras.toast = Some("请选择常见视频格式（mp4/mkv/mov 等）".into());
            continue;
        }
        jobs.push(crate::ui::crop_modal::CropJob {
            src: path,
            kind: crate::ui::crop_modal::CropKind::Video,
        });
    }
    if jobs.is_empty() {
        return;
    }
    extras.crop = CropModal::begin(jobs);
}

fn pick_images(_device: &mut LmDeviceState, extras: &mut DeviceUiExtras, gif_only: bool) {
    let filter = if gif_only {
        rfd::FileDialog::new().add_filter("GIF", &["gif"])
    } else {
        rfd::FileDialog::new().add_filter("图片", &["png", "jpg", "jpeg", "bmp", "webp", "gif"])
    };

    let Some(paths) = filter.pick_files() else {
        return;
    };

    let jobs = jobs_from_paths(paths, gif_only);
    if jobs.is_empty() {
        extras.toast = Some("未选择有效文件".into());
        return;
    }
    // 图片入口误选视频时提示
    if jobs
        .iter()
        .any(|j| matches!(j.kind, crate::ui::crop_modal::CropKind::Video))
    {
        extras.toast = Some("视频请使用下方「视频」添加".into());
        let jobs: Vec<_> = jobs
            .into_iter()
            .filter(|j| !matches!(j.kind, crate::ui::crop_modal::CropKind::Video))
            .collect();
        if jobs.is_empty() {
            return;
        }
        extras.crop = CropModal::begin(jobs);
        return;
    }
    extras.crop = CropModal::begin(jobs);
}

fn refresh_preview(ctx: &egui::Context, device: &mut LmDeviceState, extras: &mut DeviceUiExtras) {
    // 多张静图 + 平移/淡入：预览走与设备相同的切换状态机
    if wants_image_slideshow(device) {
        if device.slideshow_epoch_ms == 0 {
            device.restart_slideshow();
            device.push_config();
        }
        let sig = playlist_signature(
            &device.images,
            &[],
            &[],
            device.focus_path.as_deref(),
            device.transition,
            device.interval,
            device.slideshow_epoch_ms,
        );
        if extras.image_player_sig != sig {
            let (frames, paths) = collect_still_playlist(&device.images);
            let start = device
                .focus_path
                .as_deref()
                .and_then(|focus| paths.iter().position(|p| p == focus))
                .unwrap_or(0);
            let mut player = MediaPlayer::new();
            player.sync_playlist(
                frames,
                sig,
                start,
                device.interval,
                device.slideshow_epoch_ms,
            );
            extras.image_player = Some(player);
            extras.image_player_sig = sig;
            extras.slideshow_paths = paths;
            extras.preview_anim = None;
            extras.preview_path = extras
                .slideshow_highlight_path()
                .map(str::to_string)
                .or_else(|| device.images.first().cloned());
            extras.toast = None;
        }
        return;
    }
    extras.clear_image_slideshow();

    let path = extras
        .preview_path
        .clone()
        .or_else(|| device.focus_path.clone())
        .or_else(|| device.videos.first().cloned())
        .or_else(|| device.gifs.first().cloned())
        .or_else(|| device.images.first().cloned());

    let Some(path) = path else {
        extras.clear_preview();
        return;
    };

    // 已在播同一媒体：只推进动画
    if extras.preview_path.as_deref() == Some(path.as_str())
        && (extras.preview.is_some() || extras.preview_anim.is_some())
    {
        return;
    }

    extras.preview_anim = None;
    extras.preview = None;
    extras.preview_path = Some(path.clone());

    let p = Path::new(&path);
    if is_video(p) && !is_dcvid(p) {
        extras.preview_anim = Some(PreviewAnim::Video {
            path: PathBuf::from(&path),
            stream: None,
            opening: None,
        });
        ctx.request_repaint();
        return;
    }

    if is_dcvid(p) {
        match DcVidClip::open(p) {
            Ok(clip) => match std::fs::File::open(p) {
                Ok(mut file) => {
                    let mut pixels = vec![0u8; 320 * 240 * 2];
                    if crate::device::read_dcvid_frame_at(&mut file, 0, &mut pixels).is_ok() {
                        extras.set_preview_frame(
                            ctx,
                            &Rgb565Frame {
                                pixels,
                                delay: Some(clip.delay()),
                            },
                        );
                    }
                    extras.preview_anim = Some(PreviewAnim::DcVid {
                        clip,
                        started: Instant::now(),
                        file,
                    });
                    extras.toast = None;
                    ctx.request_repaint();
                }
                Err(e) => extras.toast = Some(format!("预览失败: {e}")),
            },
            Err(e) => extras.toast = Some(format!("预览失败: {e}")),
        }
        return;
    }

    if is_gif(p) {
        extras.toast = None;
        match load_gif_first(p) {
            Ok(frame) => extras.set_preview_frame(ctx, &frame),
            Err(e) => {
                extras.toast = Some(format!("预览失败: {e}"));
                return;
            }
        }
        match GifStream::open(p) {
            Ok(stream) => {
                extras.preview_anim = Some(PreviewAnim::Gif {
                    stream: Some(stream),
                    frames: Vec::new(),
                    starts: Vec::new(),
                    decoded: Duration::ZERO,
                    done: false,
                    started: Instant::now(),
                });
                ctx.request_repaint();
            }
            Err(e) => extras.toast = Some(format!("预览失败: {e}")),
        }
        return;
    }

    match load_still(p) {
        Ok(frame) => {
            extras.set_preview_frame(ctx, &frame);
            extras.toast = None;
        }
        Err(e) => extras.toast = Some(format!("预览失败: {e}")),
    }
}

enum ThumbAction {
    None,
    Preview,
    Delete,
}

fn media_thumb(
    ui: &mut Ui,
    ctx: &egui::Context,
    path: &str,
    textures: &mut HashMap<String, TextureHandle>,
    selected: bool,
) -> ThumbAction {
    if !textures.contains_key(path) {
        let p = Path::new(path);
        let frame = if is_dcvid(p) {
            DcVidClip::open(p).and_then(|c| c.preview_frame())
        } else if is_gif(p) || is_video(p) {
            // GIF/视频缩略图走后台，避免列表一出来就卡住
            Err("async thumb".into())
        } else {
            load_still(p)
        };
        if let Ok(frame) = frame {
            let img = frame.to_rgba_preview();
            let thumb =
                image::imageops::resize(&img, 72, 72, image::imageops::FilterType::Triangle);
            let color = ColorImage::from_rgba_unmultiplied([72, 72], thumb.as_raw());
            textures.insert(
                path.to_string(),
                ctx.load_texture(format!("thumb_{path}"), color, Default::default()),
            );
        }
    }

    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(72.0), Sense::click());
    ui.painter().rect_filled(rect, 3.0, BG_INPUT);
    // 仅选中项描边，便于确认当前预览/推送的是哪一张
    if selected {
        ui.painter().rect_stroke(
            rect,
            3.0,
            egui::Stroke::new(2.0_f32, ACCENT),
            egui::StrokeKind::Outside,
        );
    }

    if let Some(tex) = textures.get(path) {
        ui.painter().image(
            tex.id(),
            rect.shrink(2.0),
            egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
            egui::Color32::WHITE,
        );
    } else {
        let name = Path::new(path)
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("?");
        ui.painter().text(
            rect.center(),
            egui::Align2::CENTER_CENTER,
            name,
            egui::FontId::proportional(9.0),
            TEXT_DIM,
        );
    }

    let resp = resp.on_hover_text("左键预览 · 右键删除");
    if resp.secondary_clicked() {
        ThumbAction::Delete
    } else if resp.clicked() {
        ThumbAction::Preview
    } else {
        ThumbAction::None
    }
}

fn show_digital(
    ui: &mut Ui,
    device: &mut LmDeviceState,
    snap: &SystemSnapshot,
    temp_unit: TempUnit,
) {
    egui::ScrollArea::vertical()
        .id_salt("digital_right")
        .show(ui, |ui| {
            ui.label(RichText::new("预览").color(ACCENT).size(13.0).strong());
            ui.add_space(8.0);
            theme::card_frame().show(ui, |ui| {
                stretch_card_width(ui);
                ui.add_space(16.0);
                let screen = paint_lcd_bezel(ui);
                if screen.is_positive() {
                    let main = slot_value(device.main_data, snap, temp_unit);
                    let a1 = slot_value(device.aux1, snap, temp_unit);
                    let a2 = slot_value(device.aux2, snap, temp_unit);

                    ui.painter().text(
                        screen.center() - Vec2::new(0.0, 28.0),
                        egui::Align2::CENTER_CENTER,
                        device.main_data.label().to_uppercase(),
                        egui::FontId::proportional(11.0),
                        TEXT_MUTED,
                    );
                    ui.painter().text(
                        screen.center() - Vec2::new(0.0, 4.0),
                        egui::Align2::CENTER_CENTER,
                        &main,
                        egui::FontId::proportional(28.0),
                        ACCENT,
                    );
                    ui.painter().text(
                        screen.center() + Vec2::new(0.0, 36.0),
                        egui::Align2::CENTER_CENTER,
                        format!("{}  ·  {}", a1, a2),
                        egui::FontId::proportional(12.0),
                        TEXT_DIM,
                    );
                }
                ui.add_space(16.0);
            });

            ui.add_space(12.0);
            theme::card_frame().show(ui, |ui| {
                stretch_card_width(ui);
                section_label(ui, "调整显示数据");
                let mut slot_changed = false;
                egui::Grid::new("digital_slot_grid")
                    .num_columns(2)
                    .spacing(egui::vec2(10.0, 8.0))
                    .min_col_width(52.0)
                    .show(ui, |ui| {
                        slot_changed |= slot_combo(ui, "slot_main", "主数据", &mut device.main_data);
                        ui.end_row();
                        slot_changed |= slot_combo(ui, "slot_aux1", "辅助数据", &mut device.aux1);
                        ui.end_row();
                        slot_changed |= slot_combo(ui, "slot_aux2", "辅助数据", &mut device.aux2);
                        ui.end_row();
                    });
                if slot_changed {
                    device.preset = DigitalPreset::Custom;
                    device.push_config();
                }

                ui.add_space(14.0);
                section_label(ui, "推荐组合");
                if radio_row(
                    ui,
                    &mut device.preset,
                    DigitalPreset::CpuMonitor,
                    "CPU监控：CPU温度 (主) + CPU频率 + CPU功耗",
                ) {
                    DigitalPreset::CpuMonitor.apply(device);
                    device.push_config();
                }
                if radio_row(
                    ui,
                    &mut device.preset,
                    DigitalPreset::GpuMonitor,
                    "GPU监控：CPU温度 (主) + GPU温度 + GPU功耗",
                ) {
                    DigitalPreset::GpuMonitor.apply(device);
                    device.push_config();
                }
                if radio_row(
                    ui,
                    &mut device.preset,
                    DigitalPreset::PowerMonitor,
                    "功耗监控：CPU功耗 (主) + CPU温度 + GPU功耗",
                ) {
                    DigitalPreset::PowerMonitor.apply(device);
                    device.push_config();
                }
            });
        });
}

fn section_label(ui: &mut Ui, text: &str) {
    ui.label(RichText::new(text).color(TEXT).size(13.0).strong());
    ui.add_space(6.0);
}

fn slot_combo(ui: &mut Ui, id: &str, label: &str, slot: &mut DigitalSlot) -> bool {
    ui.label(RichText::new(label).color(TEXT_DIM).size(12.0));
    let before = *slot;
    ComboBox::from_id_salt(id)
        .selected_text(slot.label())
        .width(160.0)
        .show_ui(ui, |ui| {
            for s in DigitalSlot::all() {
                ui.selectable_value(slot, *s, s.label());
            }
        });
    *slot != before
}

fn slot_value(slot: DigitalSlot, snap: &SystemSnapshot, temp_unit: TempUnit) -> String {
    match slot {
        DigitalSlot::CpuTemp => temp_unit.format_opt(snap.cpu_temp_c),
        DigitalSlot::CpuFreq => format!("{} MHz", snap.cpu_freq_mhz),
        DigitalSlot::CpuPower => format_watts(snap.cpu_power_w),
        DigitalSlot::GpuTemp => temp_unit.format_opt(snap.gpu.temperature_c),
        DigitalSlot::GpuPower => format_watts(snap.gpu.power_w),
        DigitalSlot::GpuLoad => snap
            .gpu
            .load
            .map(|value| format!("{value:.0}%"))
            .unwrap_or_else(|| "—".into()),
        DigitalSlot::MemUsage => format!("{:.0}/{:.0} GB", snap.mem_used_gb, snap.mem_total_gb),
    }
}
