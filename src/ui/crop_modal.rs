//! 上传/编辑弹窗：图片·GIF 框选；视频带网格、时间轴裁切与试播。

use crate::device::{
    bake_gif, bake_still, find_ffmpeg, is_gif, is_video, load_editor_rgba, spawn_bake_dcvid,
    spawn_editor_rgba, spawn_editor_rgba_at, spawn_filmstrip, NormRect, VideoEdit,
};
use crate::theme::{self, ACCENT, BORDER, TEXT_MUTED};
use egui::{
    Color32, ColorImage, CornerRadius, Pos2, Rect, RichText, Sense, TextureHandle, Ui, Vec2,
};
use image::RgbaImage;
use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CropKind {
    Still,
    Gif,
    Video,
}

pub struct CropJob {
    pub src: PathBuf,
    pub kind: CropKind,
}

pub enum CropCommit {
    Still(PathBuf),
    Gif(PathBuf),
    Video(PathBuf),
}

enum DragMode {
    None,
    Move { grab: Vec2 },
    Resize { corner: Corner, start: NormRect },
    TrimStart,
    TrimEnd,
}

#[derive(Clone, Copy)]
enum Corner {
    Nw,
    Ne,
    Sw,
    Se,
    N,
    S,
    E,
    W,
}

struct StripThumb {
    tex: TextureHandle,
}

pub struct CropModal {
    queue: VecDeque<CropJob>,
    kind: CropKind,
    src: PathBuf,
    src_img: Option<RgbaImage>,
    tex: Option<TextureHandle>,
    preview_tex: Option<TextureHandle>,
    rect: NormRect,
    zoom: f32,
    drag: DragMode,
    loading: Option<Receiver<Result<(u32, u32, Vec<u8>), String>>>,
    error: Option<String>,
    title: String,
    // —— 视频编辑 ——
    trim_start: f32,
    trim_end: f32,
    playhead: f32,
    playing: bool,
    play_tick: Instant,
    duration: f64,
    filmstrip: Vec<StripThumb>,
    filmstrip_rx: Option<Receiver<Result<(f64, Vec<(f32, u32, u32, Vec<u8>)>), String>>>,
    seek_rx: Option<Receiver<Result<(u32, u32, Vec<u8>), String>>>,
    last_seek_at: f32,
    /// 确认后后台转 .dcvid
    bake_rx: Option<Receiver<Result<PathBuf, String>>>,
    baking: bool,
}

impl CropModal {
    pub fn begin(jobs: Vec<CropJob>) -> Option<Self> {
        let mut queue = VecDeque::from(jobs);
        let first = queue.pop_front()?;
        Some(Self::from_job(first, queue))
    }

    fn from_job(job: CropJob, queue: VecDeque<CropJob>) -> Self {
        let title = match job.kind {
            CropKind::Still => "上传图片",
            CropKind::Gif => "上传 GIF",
            CropKind::Video => "编辑 视频",
        }
        .to_string();

        let mut modal = Self {
            queue,
            kind: job.kind,
            src: job.src.clone(),
            src_img: None,
            tex: None,
            preview_tex: None,
            rect: NormRect {
                x: 0.0,
                y: 0.0,
                w: 1.0,
                h: 0.75,
            },
            zoom: 1.0,
            drag: DragMode::None,
            loading: None,
            error: None,
            title,
            trim_start: 0.0,
            trim_end: 1.0,
            playhead: 0.0,
            playing: false,
            play_tick: Instant::now(),
            duration: 0.0,
            filmstrip: Vec::new(),
            filmstrip_rx: None,
            seek_rx: None,
            last_seek_at: -1.0,
            bake_rx: None,
            baking: false,
        };

        match job.kind {
            CropKind::Video => {
                // 编辑预览/转码需要 FFmpeg；播放阶段用 .dcvid，不再依赖
                if find_ffmpeg().is_none() {
                    modal.error = Some(
                        "未找到 FFmpeg，无法编辑/转码视频。\n请将 ffmpeg.exe 放到程序同目录或 vendor\\ffmpeg\\（仅导入时需要，播放不依赖）。"
                            .into(),
                    );
                } else {
                    modal.loading = Some(spawn_editor_rgba(job.src));
                }
            }
            CropKind::Still | CropKind::Gif => match load_editor_rgba(&job.src) {
                Ok((w, h, rgba)) => modal.set_pixels(w, h, rgba),
                Err(e) => modal.error = Some(e),
            },
        }
        modal
    }

    fn set_pixels(&mut self, w: u32, h: u32, rgba: Vec<u8>) {
        if let Some(img) = RgbaImage::from_raw(w, h, rgba) {
            self.rect = NormRect::cover(w, h);
            self.src_img = Some(img);
            self.tex = None;
        } else {
            self.error = Some("无法解码预览图".into());
        }
    }

    fn poll_load(&mut self, ctx: &egui::Context) {
        if let Some(rx) = self.loading.take() {
            match rx.try_recv() {
                Ok(Ok((w, h, rgba))) => {
                    self.set_pixels(w, h, rgba);
                    self.ensure_textures(ctx);
                    if self.kind == CropKind::Video
                        && self.filmstrip_rx.is_none()
                        && self.filmstrip.is_empty()
                    {
                        self.filmstrip_rx = Some(spawn_filmstrip(self.src.clone()));
                    }
                }
                Ok(Err(e)) => self.error = Some(e),
                Err(std::sync::mpsc::TryRecvError::Empty) => {
                    self.loading = Some(rx);
                    ctx.request_repaint_after(Duration::from_millis(50));
                }
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    self.error = Some("预览加载失败（解码进程已退出）".into());
                }
            }
        }

        if let Some(rx) = self.filmstrip_rx.take() {
            match rx.try_recv() {
                Ok(Ok((duration, frames))) => {
                    self.duration = duration;
                    self.filmstrip.clear();
                    for (t, w, h, rgba) in frames {
                        let color =
                            ColorImage::from_rgba_unmultiplied([w as usize, h as usize], &rgba);
                        let tex = ctx.load_texture(
                            format!("film_{}_{}", self.src.display(), t),
                            color,
                            Default::default(),
                        );
                        let _ = t;
                        self.filmstrip.push(StripThumb { tex });
                    }
                }
                Ok(Err(e)) => {
                    if self.error.is_none() {
                        self.error = Some(e);
                    }
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => {
                    self.filmstrip_rx = Some(rx);
                    ctx.request_repaint_after(Duration::from_millis(100));
                }
                Err(_) => {}
            }
        }

        if let Some(rx) = self.seek_rx.take() {
            match rx.try_recv() {
                Ok(Ok((w, h, rgba))) => {
                    if let Some(img) = RgbaImage::from_raw(w, h, rgba) {
                        self.src_img = Some(img);
                        self.tex = None;
                        self.ensure_textures(ctx);
                        self.refresh_preview(ctx);
                    }
                }
                Ok(Err(_)) => {}
                Err(std::sync::mpsc::TryRecvError::Empty) => {
                    self.seek_rx = Some(rx);
                    ctx.request_repaint_after(Duration::from_millis(50));
                }
                Err(_) => {}
            }
        }

        if self.playing && self.kind == CropKind::Video && self.duration > 0.0 {
            let dt = self.play_tick.elapsed().as_secs_f32();
            self.play_tick = Instant::now();
            let span = (self.trim_end - self.trim_start).max(0.02);
            self.playhead += dt / (span * self.duration as f32).max(0.05);
            if self.playhead >= self.trim_end {
                self.playhead = self.trim_start;
            }
            self.request_seek_if_needed(ctx);
            ctx.request_repaint();
        }
    }

    fn request_seek_if_needed(&mut self, ctx: &egui::Context) {
        if self.seek_rx.is_some() {
            return;
        }
        if (self.playhead - self.last_seek_at).abs() < 0.01 {
            return;
        }
        if self.duration <= 0.0 {
            return;
        }
        self.last_seek_at = self.playhead;
        let secs = self.playhead as f64 * self.duration;
        self.seek_rx = Some(spawn_editor_rgba_at(self.src.clone(), secs));
        ctx.request_repaint_after(Duration::from_millis(40));
    }

    fn ensure_textures(&mut self, ctx: &egui::Context) {
        let Some(img) = &self.src_img else {
            return;
        };
        if self.tex.is_none() {
            let color = ColorImage::from_rgba_unmultiplied(
                [img.width() as usize, img.height() as usize],
                img.as_raw(),
            );
            self.tex = Some(ctx.load_texture("crop_src", color, Default::default()));
        }
        if self.kind != CropKind::Video {
            let preview = crate::device::preview_crop_rgba(img, self.rect);
            let color = ColorImage::from_rgba_unmultiplied(
                [preview.width() as usize, preview.height() as usize],
                preview.as_raw(),
            );
            self.preview_tex = Some(ctx.load_texture("crop_preview", color, Default::default()));
        }
    }

    fn refresh_preview(&mut self, ctx: &egui::Context) {
        let Some(img) = &self.src_img else {
            return;
        };
        if self.kind == CropKind::Video {
            return;
        }
        let preview = crate::device::preview_crop_rgba(img, self.rect);
        let color = ColorImage::from_rgba_unmultiplied(
            [preview.width() as usize, preview.height() as usize],
            preview.as_raw(),
        );
        self.preview_tex = Some(ctx.load_texture("crop_preview", color, Default::default()));
    }

    pub fn show(
        &mut self,
        ctx: &egui::Context,
    ) -> Option<(CropCommit, Option<CropModal>)> {
        self.poll_load(ctx);
        if self.src_img.is_some() {
            self.ensure_textures(ctx);
        }

        let mut confirmed: Option<CropCommit> = None;
        let mut closed = false;
        let mut apply_err: Option<String> = None;

        // 轮询 .dcvid 转码
        if let Some(rx) = self.bake_rx.take() {
            match rx.try_recv() {
                Ok(Ok(path)) => {
                    self.baking = false;
                    confirmed = Some(CropCommit::Video(path));
                }
                Ok(Err(e)) => {
                    self.baking = false;
                    self.error = Some(format!("转码失败: {e}"));
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => {
                    self.bake_rx = Some(rx);
                    ctx.request_repaint_after(Duration::from_millis(100));
                }
                Err(_) => {
                    self.baking = false;
                    self.error = Some("转码中断".into());
                }
            }
        }

        let screen = ctx.screen_rect();
        egui::Area::new(egui::Id::new("crop_modal_dim"))
            .fixed_pos(screen.min)
            .order(egui::Order::Middle)
            .sense(Sense::hover())
            .interactable(false)
            .show(ctx, |ui| {
                ui.painter()
                    .rect_filled(screen, 0.0, Color32::from_black_alpha(160));
            });

        // 每帧按屏幕中心锚定，避免内容变高后看起来「靠上」
        let win_w = if self.kind == CropKind::Video {
            580.0
        } else {
            520.0
        };
        let win_h = if self.kind == CropKind::Video {
            460.0
        } else {
            420.0
        };
        let win_pos = screen.center() - Vec2::new(win_w * 0.5, win_h * 0.5);

        egui::Window::new(&self.title)
            .id(egui::Id::new("crop_modal"))
            .collapsible(false)
            .resizable(false)
            .title_bar(false)
            .fixed_pos(win_pos)
            .default_size(Vec2::new(win_w, win_h))
            .order(egui::Order::Foreground)
            .frame(
                egui::Frame::NONE
                    .fill(Color32::from_rgb(245, 246, 248))
                    .stroke(egui::Stroke::new(1.0_f32, BORDER))
                    .corner_radius(CornerRadius::same(8))
                    .inner_margin(egui::Margin::same(16)),
            )
            .show(ctx, |ui| {
                ui.set_min_size(Vec2::new(win_w - 32.0, 0.0));
                ui.set_max_width(win_w - 32.0);
                ui.colored_label(
                    Color32::from_rgb(40, 44, 48),
                    RichText::new(&self.title).size(15.0).strong(),
                );
                ui.add_space(10.0);

                if self.baking {
                    ui.colored_label(
                        ACCENT,
                        RichText::new("正在转码为设备格式（.dcvid）…\n仅导入时需要，完成后播放不再依赖 FFmpeg。")
                            .size(13.0),
                    );
                    ui.ctx()
                        .request_repaint_after(Duration::from_millis(100));
                } else if let Some(err) = &self.error {
                    ui.colored_label(theme::WARN, err);
                } else if self.src_img.is_none() && self.loading.is_some() {
                    // 先画出编辑壳，避免整窗只显示一行字干等
                    self.draw_editor_shell(ui, "正在加载预览…");
                    ui.ctx()
                        .request_repaint_after(Duration::from_millis(50));
                } else {
                    self.draw_editor(ui);
                }

                ui.add_space(12.0);
                ui.horizontal(|ui| {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let confirm_label = if self.baking { "转码中…" } else { "确认" };
                        let confirm = egui::Button::new(
                            RichText::new(confirm_label).color(Color32::WHITE).strong(),
                        )
                        .fill(ACCENT)
                        .min_size(Vec2::new(88.0, 32.0));
                        let close = egui::Button::new(
                            RichText::new("关闭").color(Color32::from_rgb(80, 86, 94)),
                        )
                        .fill(Color32::WHITE)
                        .stroke(egui::Stroke::new(1.0_f32, Color32::from_rgb(200, 204, 210)))
                        .min_size(Vec2::new(88.0, 32.0));

                        let confirm_resp = ui.add_enabled(!self.baking, confirm);
                        if confirm_resp.clicked() {
                            match self.kind {
                                CropKind::Video => {
                                    if find_ffmpeg().is_none() {
                                        apply_err = Some(
                                            "未找到 FFmpeg，无法转码。请将 ffmpeg.exe 放到程序同目录。"
                                                .into(),
                                        );
                                    } else if !self.baking {
                                        let mut edit = VideoEdit::from_rect(self.rect);
                                        edit.start = self.trim_start;
                                        edit.end = self.trim_end;
                                        self.bake_rx =
                                            Some(spawn_bake_dcvid(self.src.clone(), edit));
                                        self.baking = true;
                                        self.playing = false;
                                        self.error = None;
                                    }
                                }
                                _ => match self.apply() {
                                    Ok(c) => confirmed = Some(c),
                                    Err(e) => apply_err = Some(e),
                                },
                            }
                        }
                        if ui.add_enabled(!self.baking, close).clicked() {
                            closed = true;
                        }
                    });
                });
            });

        if let Some(e) = apply_err {
            self.error = Some(e);
        }

        if let Some(commit) = confirmed {
            let next = self.queue.pop_front().map(|j| {
                let q = std::mem::take(&mut self.queue);
                Self::from_job(j, q)
            });
            return Some((commit, next));
        }

        if closed {
            if let Some(job) = self.queue.pop_front() {
                let q = std::mem::take(&mut self.queue);
                *self = Self::from_job(job, q);
            } else {
                self.error = Some("__closed__".into());
            }
        }

        None
    }

    pub fn is_finished(&self) -> bool {
        self.error.as_deref() == Some("__closed__")
    }

    fn apply(&self) -> Result<CropCommit, String> {
        match self.kind {
            CropKind::Still => Ok(CropCommit::Still(bake_still(&self.src, self.rect)?)),
            CropKind::Gif => Ok(CropCommit::Gif(bake_gif(&self.src, self.rect)?)),
            CropKind::Video => Err("视频请走异步转码".into()),
        }
    }

    fn draw_editor_shell(&mut self, ui: &mut Ui, hint: &str) {
        let view_size = if self.kind == CropKind::Video {
            Vec2::new(520.0, 260.0)
        } else {
            Vec2::new(480.0, 300.0)
        };
        let mut view = Rect::NOTHING;
        ui.horizontal(|ui| {
            let spare = (ui.available_width() - view_size.x).max(0.0);
            ui.add_space(spare * 0.5);
            let (r, _) = ui.allocate_exact_size(view_size, Sense::hover());
            view = r;
        });
        ui.painter()
            .rect_filled(view, 0.0, Color32::from_rgb(20, 22, 24));
        ui.painter().text(
            view.center(),
            egui::Align2::CENTER_CENTER,
            hint,
            egui::FontId::proportional(13.0),
            TEXT_MUTED,
        );
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            let _ = zoom_btn(ui, "+");
            let _ = zoom_btn(ui, "−");
        });
        if self.kind == CropKind::Video {
            ui.add_space(10.0);
            let (bar, _) =
                ui.allocate_exact_size(Vec2::new(ui.available_width(), 52.0), Sense::hover());
            ui.painter()
                .rect_filled(bar, 3.0, Color32::from_rgb(40, 44, 48));
            ui.painter().text(
                bar.center(),
                egui::Align2::CENTER_CENTER,
                "时间轴加载中…",
                egui::FontId::proportional(12.0),
                TEXT_MUTED,
            );
        }
    }

    fn draw_editor(&mut self, ui: &mut Ui) {
        let view_size = if self.kind == CropKind::Video {
            Vec2::new(520.0, 260.0)
        } else {
            Vec2::new(480.0, 300.0)
        };
        let mut view = Rect::NOTHING;
        let mut resp = ui.allocate_exact_size(Vec2::ZERO, Sense::hover()).1;
        ui.horizontal(|ui| {
            let spare = (ui.available_width() - view_size.x).max(0.0);
            ui.add_space(spare * 0.5);
            let (r, rresp) = ui.allocate_exact_size(view_size, Sense::click_and_drag());
            view = r;
            resp = rresp;
        });
        if self.kind == CropKind::Video {
            ui.painter()
                .rect_filled(view, 0.0, Color32::from_rgb(20, 22, 24));
        } else {
            paint_checkerboard(ui, view);
        }

        let Some(tex) = &self.tex else {
            ui.painter().text(
                view.center(),
                egui::Align2::CENTER_CENTER,
                "正在加载预览…",
                egui::FontId::proportional(13.0),
                TEXT_MUTED,
            );
            return;
        };
        let Some(img) = &self.src_img else {
            return;
        };
        let (iw, ih) = (img.width() as f32, img.height() as f32);
        let (sw, sh) = (img.width(), img.height());

        let fit = (view.width() / iw).min(view.height() / ih);
        let scale = fit * self.zoom;
        let disp = Vec2::new(iw * scale, ih * scale);
        let img_rect = Rect::from_center_size(view.center(), disp);
        egui::Image::new(tex)
            .fit_to_exact_size(disp)
            .paint_at(ui, img_rect);

        let sel = Rect::from_min_size(
            Pos2::new(
                img_rect.min.x + self.rect.x * disp.x,
                img_rect.min.y + self.rect.y * disp.y,
            ),
            Vec2::new(self.rect.w * disp.x, self.rect.h * disp.y),
        );

        let dim = Color32::from_black_alpha(110);
        for r in [
            Rect::from_min_max(view.min, Pos2::new(view.max.x, sel.min.y)),
            Rect::from_min_max(Pos2::new(view.min.x, sel.max.y), view.max),
            Rect::from_min_max(
                Pos2::new(view.min.x, sel.min.y),
                Pos2::new(sel.min.x, sel.max.y),
            ),
            Rect::from_min_max(
                Pos2::new(sel.max.x, sel.min.y),
                Pos2::new(view.max.x, sel.max.y),
            ),
        ] {
            let clip = r.intersect(view);
            if clip.is_positive() {
                ui.painter().rect_filled(clip, 0.0, dim);
            }
        }

        let is_video = self.kind == CropKind::Video;
        let stroke_color = if is_video {
            Color32::from_rgb(230, 234, 238)
        } else {
            Color32::from_rgb(40, 120, 255)
        };
        let stroke = egui::Stroke::new(1.5_f32, stroke_color);
        if is_video {
            // 虚线感：画网格三分线
            paint_rule_of_thirds(ui, sel, stroke_color);
        }
        ui.painter()
            .rect_stroke(sel, 0.0, stroke, egui::StrokeKind::Outside);

        let handle = if is_video { 8.0 } else { 10.0 };
        let corners = [
            (sel.left_top(), Corner::Nw),
            (sel.right_top(), Corner::Ne),
            (sel.left_bottom(), Corner::Sw),
            (sel.right_bottom(), Corner::Se),
            (sel.center_top(), Corner::N),
            (sel.center_bottom(), Corner::S),
            (sel.left_center(), Corner::W),
            (sel.right_center(), Corner::E),
        ];
        for (p, _) in &corners {
            ui.painter().rect_filled(
                Rect::from_center_size(*p, Vec2::splat(handle)),
                1.0,
                stroke_color,
            );
        }

        let pointer = ui.ctx().pointer_interact_pos().or_else(|| resp.hover_pos());
        let primary_pressed = ui.input(|i| i.pointer.primary_pressed());
        let primary_down = ui.input(|i| i.pointer.primary_down());
        let primary_released = ui.input(|i| i.pointer.primary_released());

        if let Some(pos) = pointer {
            let over_handle = corners
                .iter()
                .find(|(p, _)| (*p - pos).length() <= handle * 1.6);
            if over_handle.is_some() {
                ui.ctx()
                    .set_cursor_icon(egui::CursorIcon::ResizeNwSe);
            } else if sel.contains(pos) {
                ui.ctx().set_cursor_icon(egui::CursorIcon::Grab);
            }

            if primary_pressed && (resp.hovered() || view.contains(pos)) {
                if let Some((_, c)) = over_handle {
                    self.drag = DragMode::Resize {
                        corner: *c,
                        start: self.rect,
                    };
                } else if sel.contains(pos) {
                    self.drag = DragMode::Move {
                        grab: pos - sel.min,
                    };
                } else {
                    self.drag = DragMode::None;
                }
            }
        }

        if primary_down && matches!(self.drag, DragMode::Move { .. } | DragMode::Resize { .. }) {
            if let Some(pos) = pointer {
                let wh_ratio = NormRect::norm_wh_ratio(sw, sh);
                match self.drag {
                    DragMode::Move { grab } => {
                        let min = pos - grab;
                        let x = ((min.x - img_rect.min.x) / disp.x).clamp(0.0, 1.0 - self.rect.w);
                        let y = ((min.y - img_rect.min.y) / disp.y).clamp(0.0, 1.0 - self.rect.h);
                        self.rect.x = x;
                        self.rect.y = y;
                        self.rect = self.rect.clamp_in(sw, sh);
                    }
                    DragMode::Resize { corner, start } => {
                        let nx = ((pos.x - img_rect.min.x) / disp.x).clamp(0.0, 1.0);
                        let ny = ((pos.y - img_rect.min.y) / disp.y).clamp(0.0, 1.0);
                        let mut r = start;
                        match corner {
                            Corner::Se => {
                                let w = (nx - r.x).max(0.08);
                                r.w = w;
                                r.h = w / wh_ratio;
                            }
                            Corner::Nw => {
                                let x1 = start.x + start.w;
                                let y1 = start.y + start.h;
                                let w = (x1 - nx).max(0.08);
                                let h = w / wh_ratio;
                                r.x = x1 - w;
                                r.y = y1 - h;
                                r.w = w;
                                r.h = h;
                            }
                            Corner::Ne => {
                                let y1 = start.y + start.h;
                                let w = (nx - start.x).max(0.08);
                                let h = w / wh_ratio;
                                r.w = w;
                                r.h = h;
                                r.y = y1 - h;
                            }
                            Corner::Sw => {
                                let x1 = start.x + start.w;
                                let w = (x1 - nx).max(0.08);
                                let h = w / wh_ratio;
                                r.x = x1 - w;
                                r.w = w;
                                r.h = h;
                            }
                            Corner::E => {
                                let w = (nx - start.x).max(0.08);
                                r.w = w;
                                r.h = w / wh_ratio;
                                let cy = start.y + start.h * 0.5;
                                r.y = cy - r.h * 0.5;
                            }
                            Corner::W => {
                                let x1 = start.x + start.w;
                                let w = (x1 - nx).max(0.08);
                                r.w = w;
                                r.h = w / wh_ratio;
                                r.x = x1 - w;
                                let cy = start.y + start.h * 0.5;
                                r.y = cy - r.h * 0.5;
                            }
                            Corner::S => {
                                let h = (ny - start.y).max(0.08);
                                r.h = h;
                                r.w = h * wh_ratio;
                                let cx = start.x + start.w * 0.5;
                                r.x = cx - r.w * 0.5;
                            }
                            Corner::N => {
                                let y1 = start.y + start.h;
                                let h = (y1 - ny).max(0.08);
                                r.h = h;
                                r.w = h * wh_ratio;
                                r.y = y1 - h;
                                let cx = start.x + start.w * 0.5;
                                r.x = cx - r.w * 0.5;
                            }
                        }
                        self.rect = r.clamp_in(sw, sh);
                    }
                    _ => {}
                }
                self.refresh_preview(ui.ctx());
                ui.ctx().request_repaint();
            }
        }

        if primary_released
            && matches!(self.drag, DragMode::Move { .. } | DragMode::Resize { .. })
        {
            self.refresh_preview(ui.ctx());
            self.drag = DragMode::None;
        }

        ui.add_space(8.0);
        ui.horizontal(|ui| {
            if zoom_btn(ui, "+").clicked() {
                self.zoom = (self.zoom * 1.15).min(4.0);
            }
            if zoom_btn(ui, "−").clicked() {
                self.zoom = (self.zoom / 1.15).max(0.5);
            }
        });

        if self.kind == CropKind::Video {
            ui.add_space(10.0);
            self.draw_timeline(ui);
        } else {
            ui.add_space(8.0);
            if let Some(prev) = &self.preview_tex {
                let size = Vec2::new(96.0, 72.0);
                let (r, _) = ui.allocate_exact_size(size, Sense::hover());
                ui.painter().rect_stroke(
                    r,
                    2.0,
                    egui::Stroke::new(2.0_f32, Color32::from_rgb(40, 120, 255)),
                    egui::StrokeKind::Outside,
                );
                egui::Image::new(prev)
                    .fit_to_exact_size(size)
                    .paint_at(ui, r);
            }
        }
    }

    fn draw_timeline(&mut self, ui: &mut Ui) {
        let strip_h = 52.0;
        let play_w = 36.0;
        let full = ui.available_width();
        let (bar, _) = ui.allocate_exact_size(Vec2::new(full, strip_h), Sense::click_and_drag());

        let play_rect = Rect::from_min_size(bar.min, Vec2::new(play_w, strip_h));
        let strip = Rect::from_min_max(
            Pos2::new(bar.min.x + play_w + 6.0, bar.min.y),
            bar.max,
        );

        // 播放按钮
        let play_resp = ui.interact(play_rect, ui.id().with("vplay"), Sense::click());
        ui.painter()
            .circle_filled(play_rect.center(), 14.0, ACCENT);
        if self.playing {
            // 暂停：两竖条
            let c = play_rect.center();
            ui.painter().rect_filled(
                Rect::from_center_size(c + Vec2::new(-4.0, 0.0), Vec2::new(3.0, 12.0)),
                1.0,
                Color32::WHITE,
            );
            ui.painter().rect_filled(
                Rect::from_center_size(c + Vec2::new(4.0, 0.0), Vec2::new(3.0, 12.0)),
                1.0,
                Color32::WHITE,
            );
        } else {
            let c = play_rect.center() + Vec2::new(1.0, 0.0);
            let pts = [
                c + Vec2::new(-5.0, -8.0),
                c + Vec2::new(-5.0, 8.0),
                c + Vec2::new(8.0, 0.0),
            ];
            ui.painter()
                .add(egui::Shape::convex_polygon(pts.to_vec(), Color32::WHITE, egui::Stroke::NONE));
        }
        if play_resp.clicked() {
            self.playing = !self.playing;
            self.play_tick = Instant::now();
            if self.playing && self.playhead < self.trim_start {
                self.playhead = self.trim_start;
            }
            ui.ctx().request_repaint();
        }

        // 胶片底
        ui.painter()
            .rect_filled(strip, 3.0, Color32::from_rgb(40, 44, 48));
        let n = self.filmstrip.len().max(1);
        let cell_w = strip.width() / n as f32;
        for (i, thumb) in self.filmstrip.iter().enumerate() {
            let r = Rect::from_min_size(
                Pos2::new(strip.min.x + i as f32 * cell_w, strip.min.y),
                Vec2::new(cell_w, strip_h),
            );
            egui::Image::new(&thumb.tex)
                .fit_to_exact_size(r.size())
                .paint_at(ui, r);
        }
        if self.filmstrip.is_empty() {
            ui.painter().text(
                strip.center(),
                egui::Align2::CENTER_CENTER,
                if self.filmstrip_rx.is_some() {
                    "生成时间轴…"
                } else {
                    "无时间轴"
                },
                egui::FontId::proportional(12.0),
                TEXT_MUTED,
            );
        }

        // 裁切区高亮框
        let x0 = strip.min.x + self.trim_start * strip.width();
        let x1 = strip.min.x + self.trim_end * strip.width();
        let sel = Rect::from_min_max(
            Pos2::new(x0, strip.min.y),
            Pos2::new(x1, strip.max.y),
        );
        // 外侧压暗
        if x0 > strip.min.x {
            ui.painter().rect_filled(
                Rect::from_min_max(strip.min, Pos2::new(x0, strip.max.y)),
                0.0,
                Color32::from_black_alpha(140),
            );
        }
        if x1 < strip.max.x {
            ui.painter().rect_filled(
                Rect::from_min_max(Pos2::new(x1, strip.min.y), strip.max),
                0.0,
                Color32::from_black_alpha(140),
            );
        }
        ui.painter().rect_stroke(
            sel,
            2.0,
            egui::Stroke::new(2.5_f32, ACCENT),
            egui::StrokeKind::Outside,
        );

        // 左右裁切柄
        let handle_w = 10.0;
        let left_h = Rect::from_center_size(
            Pos2::new(x0, strip.center().y),
            Vec2::new(handle_w, strip_h - 4.0),
        );
        let right_h = Rect::from_center_size(
            Pos2::new(x1, strip.center().y),
            Vec2::new(handle_w, strip_h - 4.0),
        );
        for h in [left_h, right_h] {
            ui.painter().rect_filled(h, 2.0, ACCENT);
            ui.painter().text(
                h.center(),
                egui::Align2::CENTER_CENTER,
                "‖",
                egui::FontId::proportional(11.0),
                Color32::WHITE,
            );
        }

        // 播放头
        let px = strip.min.x + self.playhead.clamp(0.0, 1.0) * strip.width();
        ui.painter().line_segment(
            [Pos2::new(px, strip.min.y), Pos2::new(px, strip.max.y)],
            egui::Stroke::new(2.0_f32, Color32::WHITE),
        );

        let strip_resp = ui.interact(strip, ui.id().with("vstrip"), Sense::click_and_drag());
        let pointer = ui.ctx().pointer_interact_pos();
        let pressed = ui.input(|i| i.pointer.primary_pressed());
        let down = ui.input(|i| i.pointer.primary_down());
        let released = ui.input(|i| i.pointer.primary_released());

        if pressed {
            if let Some(pos) = pointer {
                if left_h.expand(4.0).contains(pos) {
                    self.drag = DragMode::TrimStart;
                } else if right_h.expand(4.0).contains(pos) {
                    self.drag = DragMode::TrimEnd;
                } else if strip.contains(pos) {
                    let t = ((pos.x - strip.min.x) / strip.width()).clamp(0.0, 1.0);
                    self.playhead = t.clamp(self.trim_start, self.trim_end);
                    self.request_seek_if_needed(ui.ctx());
                }
            }
        }
        if down {
            if let Some(pos) = pointer {
                let t = ((pos.x - strip.min.x) / strip.width()).clamp(0.0, 1.0);
                match self.drag {
                    DragMode::TrimStart => {
                        self.trim_start = t.min(self.trim_end - 0.02).max(0.0);
                        if self.playhead < self.trim_start {
                            self.playhead = self.trim_start;
                        }
                    }
                    DragMode::TrimEnd => {
                        self.trim_end = t.max(self.trim_start + 0.02).min(1.0);
                        if self.playhead > self.trim_end {
                            self.playhead = self.trim_end;
                        }
                    }
                    _ => {
                        if strip_resp.dragged()
                            && !matches!(self.drag, DragMode::TrimStart | DragMode::TrimEnd)
                        {
                            self.playhead = t.clamp(self.trim_start, self.trim_end);
                            self.request_seek_if_needed(ui.ctx());
                        }
                    }
                }
                ui.ctx().request_repaint();
            }
        }
        if released && matches!(self.drag, DragMode::TrimStart | DragMode::TrimEnd) {
            self.drag = DragMode::None;
            self.request_seek_if_needed(ui.ctx());
        }
    }
}

fn paint_rule_of_thirds(ui: &mut Ui, sel: Rect, color: Color32) {
    let stroke = egui::Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), 160));
    let x1 = sel.min.x + sel.width() / 3.0;
    let x2 = sel.min.x + sel.width() * 2.0 / 3.0;
    let y1 = sel.min.y + sel.height() / 3.0;
    let y2 = sel.min.y + sel.height() * 2.0 / 3.0;
    ui.painter()
        .line_segment([Pos2::new(x1, sel.min.y), Pos2::new(x1, sel.max.y)], stroke);
    ui.painter()
        .line_segment([Pos2::new(x2, sel.min.y), Pos2::new(x2, sel.max.y)], stroke);
    ui.painter()
        .line_segment([Pos2::new(sel.min.x, y1), Pos2::new(sel.max.x, y1)], stroke);
    ui.painter()
        .line_segment([Pos2::new(sel.min.x, y2), Pos2::new(sel.max.x, y2)], stroke);
}

fn zoom_btn(ui: &mut Ui, label: &str) -> egui::Response {
    let size = Vec2::splat(28.0);
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    let fill = if resp.hovered() {
        Color32::from_rgb(230, 232, 236)
    } else {
        Color32::from_rgb(255, 255, 255)
    };
    ui.painter().circle_filled(rect.center(), 13.0, fill);
    ui.painter().circle_stroke(
        rect.center(),
        13.0,
        egui::Stroke::new(1.0_f32, Color32::from_rgb(180, 186, 194)),
    );
    ui.painter().text(
        rect.center(),
        egui::Align2::CENTER_CENTER,
        label,
        egui::FontId::proportional(16.0),
        Color32::from_rgb(60, 66, 74),
    );
    resp
}

fn paint_checkerboard(ui: &mut Ui, rect: Rect) {
    ui.painter()
        .rect_filled(rect, 0.0, Color32::from_rgb(210, 210, 210));
    let cell = 12.0;
    let light = Color32::from_rgb(240, 240, 240);
    let mut y = rect.min.y;
    let mut row = 0i32;
    while y < rect.max.y {
        let mut x = rect.min.x;
        let mut col = 0i32;
        while x < rect.max.x {
            if (row + col) % 2 == 0 {
                let r = Rect::from_min_size(Pos2::new(x, y), Vec2::new(cell, cell)).intersect(rect);
                if r.is_positive() {
                    ui.painter().rect_filled(r, 0.0, light);
                }
            }
            x += cell;
            col += 1;
        }
        y += cell;
        row += 1;
    }
    ui.painter().rect_stroke(
        rect,
        0.0,
        egui::Stroke::new(1.0_f32, Color32::from_rgb(190, 194, 200)),
        egui::StrokeKind::Outside,
    );
}

pub fn jobs_from_paths(paths: Vec<PathBuf>, gif_only: bool) -> Vec<CropJob> {
    paths
        .into_iter()
        .filter_map(|src| {
            if !src.is_file() {
                return None;
            }
            let kind = if is_video(&src) {
                CropKind::Video
            } else if is_gif(&src) || gif_only {
                CropKind::Gif
            } else {
                CropKind::Still
            };
            Some(CropJob { src, kind })
        })
        .collect()
}
