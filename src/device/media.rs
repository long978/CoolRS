//! 多媒体：解码图片/GIF → 320×240 RGB565，供预览与 USB 下发。

use super::protocol::{FRAME_BYTES, HEIGHT, WIDTH};
use super::{ImageTransition, TransitionInterval};
use image::imageops::FilterType;
use image::{AnimationDecoder, DynamicImage, RgbaImage};
use std::fs::File;
use std::io::BufReader;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

/// 按时间轴找当前帧：elapsed 落到哪一段 delay。
fn frame_index_at(starts: &[Duration], loop_total: Duration, elapsed: Duration) -> usize {
    if starts.is_empty() || loop_total.is_zero() {
        return 0;
    }
    let t = Duration::from_nanos((elapsed.as_nanos() % loop_total.as_nanos()) as u64);
    match starts.binary_search(&t) {
        Ok(i) => i,
        Err(i) => i.saturating_sub(1),
    }
}

#[derive(Clone)]
pub struct Rgb565Frame {
    pub pixels: Vec<u8>,
    /// GIF 帧延迟；静态图为 None
    pub delay: Option<Duration>,
}

impl Rgb565Frame {
    pub fn from_rgba(img: &RgbaImage) -> Self {
        let mut pixels = vec![0u8; FRAME_BYTES];
        for y in 0..HEIGHT {
            for x in 0..WIDTH {
                let p = img.get_pixel(x as u32, y as u32).0;
                let c = rgb565(p[0], p[1], p[2]);
                let i = (y * WIDTH + x) * 2;
                pixels[i] = (c & 0xff) as u8;
                pixels[i + 1] = (c >> 8) as u8;
            }
        }
        Self {
            pixels,
            delay: None,
        }
    }

    pub fn to_rgba_preview(&self) -> RgbaImage {
        let mut img = RgbaImage::new(WIDTH as u32, HEIGHT as u32);
        for y in 0..HEIGHT {
            for x in 0..WIDTH {
                let i = (y * WIDTH + x) * 2;
                let c = self.pixels[i] as u16 | ((self.pixels[i + 1] as u16) << 8);
                let r = (((c >> 11) & 0x1f) * 255 / 31) as u8;
                let g = (((c >> 5) & 0x3f) * 255 / 63) as u8;
                let b = ((c & 0x1f) * 255 / 31) as u8;
                img.put_pixel(x as u32, y as u32, image::Rgba([r, g, b, 255]));
            }
        }
        img
    }
}

#[inline]
fn rgb565(r: u8, g: u8, b: u8) -> u16 {
    (((r as u16) >> 3) << 11) | (((g as u16) >> 2) << 5) | ((b as u16) >> 3)
}

fn fit_cover(img: DynamicImage) -> RgbaImage {
    let img = img.to_rgba8();
    let (w, h) = img.dimensions();
    let scale = (WIDTH as f32 / w as f32).max(HEIGHT as f32 / h as f32);
    let nw = ((w as f32) * scale).round().max(1.0) as u32;
    let nh = ((h as f32) * scale).round().max(1.0) as u32;
    let resized = image::imageops::resize(&img, nw, nh, FilterType::Triangle);
    let x0 = nw.saturating_sub(WIDTH as u32) / 2;
    let y0 = nh.saturating_sub(HEIGHT as u32) / 2;
    image::imageops::crop_imm(&resized, x0, y0, WIDTH as u32, HEIGHT as u32).to_image()
}

/// 加载静态图（png/jpg/bmp/webp）为单帧。
pub fn load_still(path: &Path) -> Result<Rgb565Frame, String> {
    let img = image::open(path).map_err(|e| e.to_string())?;
    Ok(Rgb565Frame::from_rgba(&fit_cover(img)))
}

fn gif_delay_ms(frame: &image::Frame) -> u64 {
    let delay = frame.delay().numer_denom_ms();
    if delay.1 == 0 {
        100
    } else {
        (delay.0 / delay.1).max(20) as u64
    }
}

/// 只解第一帧，供缩略图；避免为 72×72 预览整段 GIF。
pub fn load_gif_first(path: &Path) -> Result<Rgb565Frame, String> {
    let file = File::open(path).map_err(|e| e.to_string())?;
    let decoder = image::codecs::gif::GifDecoder::new(BufReader::new(file))
        .map_err(|e| e.to_string())?;
    let mut frames = decoder.into_frames();
    let frame = frames
        .next()
        .ok_or_else(|| "GIF 无有效帧".to_string())?
        .map_err(|e| e.to_string())?;
    Ok(decode_gif_frame(frame))
}

pub enum GifEvent {
    Frame(Rgb565Frame),
    Finished,
    Failed(String),
}

/// 后台逐帧解码 GIF：第一帧到了就能播，其余帧边解边进缓存。
pub struct GifStream {
    rx: Receiver<GifEvent>,
    stop: Arc<AtomicBool>,
}

impl GifStream {
    pub fn open(path: &Path) -> Result<Self, String> {
        if !path.is_file() {
            return Err("GIF 文件不存在".into());
        }
        let (tx, rx) = mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        let stop_t = Arc::clone(&stop);
        let path_t = path.to_path_buf();
        thread::Builder::new()
            .name("gif-decode".into())
            .spawn(move || decode_gif_stream(&path_t, tx, stop_t))
            .map_err(|e| format!("GIF 解码线程启动失败: {e}"))?;
        Ok(Self { rx, stop })
    }

    pub fn try_next(&self) -> Option<GifEvent> {
        match self.rx.try_recv() {
            Ok(ev) => Some(ev),
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => Some(GifEvent::Finished),
        }
    }
}

impl Drop for GifStream {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
    }
}

fn decode_gif_frame(frame: image::Frame) -> Rgb565Frame {
    let ms = gif_delay_ms(&frame);
    let rgba = fit_cover(DynamicImage::ImageRgba8(frame.into_buffer()));
    let mut out = Rgb565Frame::from_rgba(&rgba);
    out.delay = Some(Duration::from_millis(ms));
    out
}

fn decode_gif_stream(path: &Path, tx: mpsc::Sender<GifEvent>, stop: Arc<AtomicBool>) {
    let file = match File::open(path) {
        Ok(f) => f,
        Err(e) => {
            let _ = tx.send(GifEvent::Failed(e.to_string()));
            return;
        }
    };
    let decoder = match image::codecs::gif::GifDecoder::new(BufReader::new(file)) {
        Ok(d) => d,
        Err(e) => {
            let _ = tx.send(GifEvent::Failed(e.to_string()));
            return;
        }
    };
    let mut any = false;
    for frame in decoder.into_frames() {
        if stop.load(Ordering::Relaxed) {
            return;
        }
        match frame {
            Ok(frame) => {
                any = true;
                if tx.send(GifEvent::Frame(decode_gif_frame(frame))).is_err() {
                    return;
                }
            }
            Err(e) => {
                let _ = tx.send(GifEvent::Failed(e.to_string()));
                return;
            }
        }
    }
    if !any {
        let _ = tx.send(GifEvent::Failed("GIF 无有效帧".into()));
        return;
    }
    let _ = tx.send(GifEvent::Finished);
}

pub fn gif_frame_index_at(starts: &[Duration], loop_total: Duration, elapsed: Duration) -> usize {
    frame_index_at(starts, loop_total, elapsed)
}

pub fn gif_next_boundary(starts: &[Duration], loop_total: Duration, index: usize) -> Duration {
    if index + 1 < starts.len() {
        starts[index + 1]
    } else {
        loop_total
    }
}

pub fn push_gif_cache(
    frames: &mut Vec<Rgb565Frame>,
    starts: &mut Vec<Duration>,
    decoded: &mut Duration,
    frame: Rgb565Frame,
) {
    starts.push(*decoded);
    *decoded += frame.delay.unwrap_or(Duration::from_millis(100));
    frames.push(frame);
}

pub fn spawn_gif_thumb_rgba(
    path: PathBuf,
) -> std::sync::mpsc::Receiver<Result<(u32, u32, Vec<u8>), String>> {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::Builder::new()
        .name("gif-thumb".into())
        .spawn(move || {
            let result = load_gif_first(&path).map(|frame| {
                let img = frame.to_rgba_preview();
                (img.width(), img.height(), img.into_raw())
            });
            let _ = tx.send(result);
        })
        .ok();
    rx
}

pub fn media_dir() -> PathBuf {
    crate::paths::config_dir().join("media")
}

pub fn ensure_media_dir() -> PathBuf {
    let dir = media_dir();
    let _ = std::fs::create_dir_all(&dir);
    dir
}

pub fn is_gif(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .map(|e| e.eq_ignore_ascii_case("gif"))
        .unwrap_or(false)
}

pub fn is_video(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .map(|e| {
            matches!(
                e.to_ascii_lowercase().as_str(),
                "mp4" | "avi" | "mkv" | "mov" | "webm" | "wmv"
            )
        })
        .unwrap_or(false)
}

/// 播放列表项。
#[derive(Clone)]
pub enum PlaylistEntry {
    Ram(Rgb565Frame),
    /// 旧版预转码 `.dcvid` 的一帧
    DcVid {
        path: PathBuf,
        index: u32,
        delay: Duration,
    },
    /// 原始视频文件：daemon 内 FFmpeg 边播边解
    VideoFile {
        path: PathBuf,
    },
    /// GIF 只登记路径，解码放到后台，避免切过去时卡住推帧线程
    GifFile {
        path: PathBuf,
    },
}

impl PlaylistEntry {
    fn delay(&self) -> Option<Duration> {
        match self {
            Self::Ram(f) => f.delay,
            Self::DcVid { delay, .. } => Some(*delay),
            Self::VideoFile { .. } => Some(super::video::VideoStream::default_frame_time()),
            Self::GifFile { .. } => Some(Duration::from_millis(100)),
        }
    }

    fn is_animated(&self) -> bool {
        !matches!(self, Self::Ram(f) if f.delay.is_none())
    }

    fn is_video_file(&self) -> bool {
        matches!(self, Self::VideoFile { .. })
    }

    fn is_gif_file(&self) -> bool {
        matches!(self, Self::GifFile { .. })
    }
}

fn append_image(list: &mut Vec<PlaylistEntry>, p: &str) {
    if let Ok(f) = load_still(Path::new(p)) {
        list.push(PlaylistEntry::Ram(f));
    }
}

fn append_gif(list: &mut Vec<PlaylistEntry>, p: &str) {
    let path = PathBuf::from(p);
    if path.is_file() {
        list.push(PlaylistEntry::GifFile { path });
    }
}

fn append_video(list: &mut Vec<PlaylistEntry>, p: &str) {
    let path = PathBuf::from(p);
    if super::video::is_dcvid(&path) {
        if let Ok(clip) = super::video::DcVidClip::open(&path) {
            let delay = clip.delay();
            for i in 0..clip.frame_count {
                list.push(PlaylistEntry::DcVid {
                    path: clip.path.clone(),
                    index: i,
                    delay,
                });
            }
        }
    } else if path.is_file() {
        list.push(PlaylistEntry::VideoFile { path });
    }
}

/// 从状态构建播放列表。
/// - GIF / 视频：有 focus 时只播该项（与预览同步）
/// - 静图：`Single` 且有 focus 时只播该图；`Slide`/`Fade` 只在静图之间切换
/// - 没有静图时，才把未选中的 GIF / 视频排进列表
pub fn build_playlist(
    image_paths: &[String],
    gif_paths: &[String],
    video_paths: &[String],
    focus: Option<&str>,
    transition: ImageTransition,
) -> Vec<PlaylistEntry> {
    let mut list = Vec::new();

    if let Some(focus) = focus {
        if gif_paths.iter().any(|p| p == focus) {
            append_gif(&mut list, focus);
            return list;
        }
        if video_paths.iter().any(|p| p == focus) {
            append_video(&mut list, focus);
            return list;
        }
        if transition == ImageTransition::Single && image_paths.iter().any(|p| p == focus) {
            append_image(&mut list, focus);
            return list;
        }
    }

    // 图片切换只走静图，避免平移/淡入切到 GIF 或视频。
    if !image_paths.is_empty() {
        return collect_still_playlist(image_paths).0;
    }

    for p in gif_paths {
        append_gif(&mut list, p);
    }
    for p in video_paths {
        append_video(&mut list, p);
    }
    list
}

/// 只加载能打开的静图，并保留对应路径，供轮播高亮对齐。
pub fn collect_still_playlist(image_paths: &[String]) -> (Vec<PlaylistEntry>, Vec<String>) {
    let mut list = Vec::new();
    let mut kept = Vec::new();
    for p in image_paths {
        if let Ok(f) = load_still(Path::new(p)) {
            list.push(PlaylistEntry::Ram(f));
            kept.push(p.clone());
        }
    }
    (list, kept)
}

/// 静图轮播的一拍：停留或切到下一张。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SlideshowSlot {
    pub from: usize,
    pub to: usize,
    /// `None` 表示停在 `from`；`Some(t)` 表示切向 `to`，t 在 0..=1。
    pub transition_t: Option<f32>,
}

pub const SLIDESHOW_TRANSITION_MS: u64 = 450;

pub fn unix_ms() -> u64 {
    crate::device::LmDeviceState::unix_ms()
}

/// 按墙钟计算当前静图轮播位置，预览和 daemon 共用。
pub fn slideshow_slot(
    epoch_ms: u64,
    now_ms: u64,
    start: usize,
    count: usize,
    interval: TransitionInterval,
) -> SlideshowSlot {
    if count == 0 {
        return SlideshowSlot {
            from: 0,
            to: 0,
            transition_t: None,
        };
    }
    let start = start % count;
    if count == 1 || epoch_ms == 0 {
        return SlideshowSlot {
            from: start,
            to: start,
            transition_t: None,
        };
    }
    let hold_ms = (interval.seconds() as u64).max(1) * 1000;
    let period = hold_ms + SLIDESHOW_TRANSITION_MS;
    let elapsed = now_ms.saturating_sub(epoch_ms);
    let cycle = period.saturating_mul(count as u64).max(1);
    let t = elapsed % cycle;
    let slot = (t / period) as usize;
    let within = t % period;
    let from = (start + slot) % count;
    if within < hold_ms {
        SlideshowSlot {
            from,
            to: from,
            transition_t: None,
        }
    } else {
        let to = (from + 1) % count;
        let prog = (within - hold_ms) as f32 / SLIDESHOW_TRANSITION_MS as f32;
        SlideshowSlot {
            from,
            to,
            transition_t: Some(prog.clamp(0.0, 1.0)),
        }
    }
}

/// 多媒体播放器状态机（daemon worker 用）。
pub struct MediaPlayer {
    playlist: Vec<PlaylistEntry>,
    index: usize,
    phase: PlayPhase,
    phase_started: Instant,
    /// 动画时间轴起点（墙钟，落后直接跳帧）
    anim_epoch: Instant,
    /// 每帧在循环内的起始偏移
    frame_starts: Vec<Duration>,
    loop_total: Duration,
    /// 整表是否为带 delay 的逐帧动画（GIF / .dcvid）
    timed_anim: bool,
    signature: u64,
    scratch_a: Vec<u8>,
    scratch_b: Vec<u8>,
    stream: Option<super::video::VideoStream>,
    /// 已从流中取到的帧序号（相对 anim_epoch）
    stream_shown: u64,
    last_video: Vec<u8>,
    video_error: Option<String>,
    dcvid_file: Option<(PathBuf, File)>,
    gif_path: Option<PathBuf>,
    gif_stream: Option<GifStream>,
    gif_frames: Vec<Rgb565Frame>,
    gif_starts: Vec<Duration>,
    gif_decoded: Duration,
    gif_done: bool,
    gif_epoch: Instant,
    /// 静图轮播墙钟起点；0 表示沿用进程内 Instant
    slideshow_epoch_ms: u64,
    slideshow_start: usize,
}

enum PlayPhase {
    Hold,
    Transition { from: usize, to: usize },
}

impl MediaPlayer {
    pub fn new() -> Self {
        Self {
            playlist: Vec::new(),
            index: 0,
            phase: PlayPhase::Hold,
            phase_started: Instant::now(),
            anim_epoch: Instant::now(),
            frame_starts: Vec::new(),
            loop_total: Duration::ZERO,
            timed_anim: false,
            signature: 0,
            scratch_a: vec![0u8; FRAME_BYTES],
            scratch_b: vec![0u8; FRAME_BYTES],
            stream: None,
            stream_shown: 0,
            last_video: vec![0u8; FRAME_BYTES],
            video_error: None,
            dcvid_file: None,
            gif_path: None,
            gif_stream: None,
            gif_frames: Vec::new(),
            gif_starts: Vec::new(),
            gif_decoded: Duration::ZERO,
            gif_done: false,
            gif_epoch: Instant::now(),
            slideshow_epoch_ms: 0,
            slideshow_start: 0,
        }
    }

    /// 轮播时选中框跟到正在切入的那张图。
    pub fn highlight_index(&self) -> usize {
        match self.phase {
            PlayPhase::Transition { to, .. } => to,
            PlayPhase::Hold => self.index,
        }
    }

    pub fn signature(&self) -> u64 {
        self.signature
    }

    pub fn take_video_error(&mut self) -> Option<String> {
        self.video_error.take()
    }

    fn rebuild_timeline(&mut self, interval: TransitionInterval) {
        self.frame_starts.clear();
        let mut acc = Duration::ZERO;
        let mut timed = !self.playlist.is_empty();
        for e in &self.playlist {
            self.frame_starts.push(acc);
            match e.delay() {
                Some(d) => acc += d,
                None => {
                    timed = false;
                    acc += Duration::from_secs(interval.seconds().max(1) as u64);
                }
            }
        }
        // 仅当每项都有帧延迟（GIF/.dcvid）时走墙钟跳帧
        self.timed_anim = timed
            && self
                .playlist
                .iter()
                .all(|e| e.delay().is_some() && !e.is_video_file());
        self.loop_total = acc;
        self.anim_epoch = Instant::now();
    }

    /// 距下一帧边界还剩多久（推完 USB 后再算）。
    pub fn suggested_sleep_ms(&self, interval: TransitionInterval) -> u64 {
        let _ = interval;
        if self.playlist.is_empty() {
            return 500;
        }
        // GIF / .dcvid：跟帧间隔走
        if self.timed_anim && !self.loop_total.is_zero() {
            let elapsed = self.anim_epoch.elapsed();
            let t = Duration::from_nanos((elapsed.as_nanos() % self.loop_total.as_nanos()) as u64);
            let i = self.index.min(self.frame_starts.len().saturating_sub(1));
            let next = if i + 1 < self.frame_starts.len() {
                self.frame_starts[i + 1]
            } else {
                self.loop_total
            };
            return next
                .saturating_sub(t)
                .as_millis()
                .clamp(1, 100) as u64;
        }
        // GIF：有首帧后按当前帧 delay 睡；未解完时继续短询
        if self.playlist[self.index.min(self.playlist.len() - 1)].is_gif_file() {
            if self.gif_frames.is_empty() || self.gif_decoded.is_zero() {
                return 16;
            }
            let elapsed = self.gif_epoch.elapsed();
            let loop_total = if self.gif_done {
                self.gif_decoded
            } else {
                // 未解完时不按整圈取模，避免跳回已缓存的开头
                elapsed.max(self.gif_decoded)
            };
            let t = if self.gif_done && !self.gif_decoded.is_zero() {
                Duration::from_nanos((elapsed.as_nanos() % self.gif_decoded.as_nanos()) as u64)
            } else {
                elapsed.min(self.gif_decoded)
            };
            let i = gif_frame_index_at(&self.gif_starts, loop_total.max(Duration::from_millis(1)), elapsed);
            return gif_next_boundary(&self.gif_starts, self.gif_decoded, i)
                .saturating_sub(t)
                .as_millis()
                .clamp(1, 100) as u64;
        }
        // 原始视频流
        if self.playlist[self.index.min(self.playlist.len() - 1)].is_video_file() {
            return self
                .stream
                .as_ref()
                .map(|s| s.frame_time())
                .unwrap_or_else(super::video::VideoStream::default_frame_time)
                .as_millis()
                .clamp(1, 50) as u64;
        }
        // 静图：短睡以便定期刷屏，切换间隔由 compose 状态机控制
        match self.phase {
            PlayPhase::Transition { .. } => 16,
            PlayPhase::Hold => 500,
        }
    }

    pub fn sync_playlist(
        &mut self,
        frames: Vec<PlaylistEntry>,
        signature: u64,
        start: usize,
        interval: TransitionInterval,
        epoch_ms: u64,
    ) {
        if signature != self.signature {
            let n = frames.len();
            self.playlist = frames;
            self.index = if n == 0 { 0 } else { start.min(n - 1) };
            self.phase = PlayPhase::Hold;
            self.phase_started = Instant::now();
            self.signature = signature;
            self.slideshow_epoch_ms = epoch_ms;
            self.slideshow_start = if n == 0 { 0 } else { start.min(n - 1) };
            self.stream = None;
            self.stream_shown = 0;
            self.video_error = None;
            self.dcvid_file = None;
            self.reset_gif();
            self.gif_epoch = Instant::now();
            self.rebuild_timeline(interval);
        }
    }

    fn still_slideshow_ready(&self, transition: ImageTransition) -> bool {
        self.slideshow_epoch_ms != 0
            && self.playlist.len() > 1
            && transition != ImageTransition::Single
            && self
                .playlist
                .iter()
                .all(|e| matches!(e, PlaylistEntry::Ram(f) if f.delay.is_none()))
    }

    fn apply_slideshow_clock(&mut self, interval: TransitionInterval) -> Option<f32> {
        let slot = slideshow_slot(
            self.slideshow_epoch_ms,
            unix_ms(),
            self.slideshow_start,
            self.playlist.len(),
            interval,
        );
        self.index = slot.from;
        match slot.transition_t {
            Some(t) => {
                self.phase = PlayPhase::Transition {
                    from: slot.from,
                    to: slot.to,
                };
                Some(t)
            }
            None => {
                self.phase = PlayPhase::Hold;
                None
            }
        }
    }

    fn ensure_dcvid_file(&mut self, path: &Path) -> Option<&mut File> {
        let need = match &self.dcvid_file {
            Some((p, _)) => p != path,
            None => true,
        };
        if need {
            match File::open(path) {
                Ok(f) => self.dcvid_file = Some((path.to_path_buf(), f)),
                Err(_) => {
                    self.dcvid_file = None;
                    return None;
                }
            }
        }
        self.dcvid_file.as_mut().map(|(_, f)| f)
    }

    fn fill_entry(&mut self, idx: usize, out: &mut [u8]) -> bool {
        match self.playlist.get(idx) {
            Some(PlaylistEntry::Ram(f)) => {
                if out.len() != f.pixels.len() {
                    return false;
                }
                out.copy_from_slice(&f.pixels);
                true
            }
            Some(PlaylistEntry::DcVid { path, index, .. }) => {
                let path = path.clone();
                let frame_i = *index;
                let file = match self.ensure_dcvid_file(&path) {
                    Some(f) => f,
                    None => return false,
                };
                super::video::read_dcvid_frame_at(file, frame_i, out).is_ok()
            }
            Some(PlaylistEntry::VideoFile { .. })
            | Some(PlaylistEntry::GifFile { .. })
            | None => false,
        }
    }

    fn reset_gif(&mut self) {
        self.gif_path = None;
        self.gif_stream = None;
        self.gif_frames.clear();
        self.gif_starts.clear();
        self.gif_decoded = Duration::ZERO;
        self.gif_done = false;
    }

    fn drain_gif_stream(&mut self, path: &Path) {
        let same = self.gif_path.as_deref() == Some(path);
        if !same {
            self.reset_gif();
            self.gif_path = Some(path.to_path_buf());
            match GifStream::open(path) {
                Ok(s) => {
                    self.gif_stream = Some(s);
                    self.gif_epoch = Instant::now();
                    self.video_error = None;
                }
                Err(e) => {
                    self.video_error = Some(e);
                    return;
                }
            }
        }
        let mut finished = false;
        let mut failed = None;
        if let Some(stream) = self.gif_stream.as_ref() {
            while let Some(ev) = stream.try_next() {
                match ev {
                    GifEvent::Frame(frame) => {
                        push_gif_cache(
                            &mut self.gif_frames,
                            &mut self.gif_starts,
                            &mut self.gif_decoded,
                            frame,
                        );
                    }
                    GifEvent::Finished => {
                        finished = true;
                        break;
                    }
                    GifEvent::Failed(e) => {
                        failed = Some(e);
                        break;
                    }
                }
            }
        }
        if let Some(e) = failed {
            self.video_error = Some(e);
            self.gif_stream = None;
        } else if finished {
            self.gif_done = true;
            self.gif_stream = None;
        }
    }

    fn ensure_stream(&mut self, path: &Path) {
        let need_new = match &self.stream {
            Some(s) => s.path() != path,
            None => true,
        };
        if need_new {
            self.stream = None;
            match super::video::VideoStream::open(path) {
                Ok(s) => {
                    if let Some(f) = s.recv_timeout(Duration::from_secs(3)) {
                        self.last_video = f;
                    }
                    self.stream = Some(s);
                    self.video_error = None;
                    self.anim_epoch = Instant::now();
                    self.stream_shown = 0;
                    self.phase_started = Instant::now();
                }
                Err(e) => {
                    self.video_error = Some(e);
                    self.stream = None;
                }
            }
        }
    }

    fn advance(&mut self) {
        let n = self.playlist.len();
        if n == 0 {
            return;
        }
        self.index = (self.index + 1) % n;
        self.phase = PlayPhase::Hold;
        self.phase_started = Instant::now();
        self.stream = None;
        self.stream_shown = 0;
        self.gif_epoch = Instant::now();
    }

    pub fn compose_into(
        &mut self,
        out: &mut [u8],
        transition: ImageTransition,
        interval: TransitionInterval,
    ) -> bool {
        if self.playlist.is_empty() || out.len() != FRAME_BYTES {
            return false;
        }
        let n = self.playlist.len();
        if self.index >= n {
            self.index = 0;
        }

        // GIF：边解边播，首帧到达即可推屏
        if self.playlist[self.index].is_gif_file() {
            let path = match &self.playlist[self.index] {
                PlaylistEntry::GifFile { path } => path.clone(),
                _ => unreachable!(),
            };
            self.drain_gif_stream(&path);
            if self.gif_frames.is_empty() {
                return false;
            }
            let n = self.playlist.len();
            if n > 1 && self.gif_done && !self.gif_decoded.is_zero()
                && self.gif_epoch.elapsed() >= self.gif_decoded
            {
                self.advance();
                return self.compose_into(out, transition, interval);
            }
            let elapsed = self.gif_epoch.elapsed();
            let idx = if self.gif_done && !self.gif_decoded.is_zero() {
                gif_frame_index_at(&self.gif_starts, self.gif_decoded, elapsed)
            } else if elapsed >= self.gif_decoded {
                self.gif_frames.len() - 1
            } else {
                gif_frame_index_at(
                    &self.gif_starts,
                    self.gif_decoded.max(Duration::from_millis(1)),
                    elapsed,
                )
            };
            let pixels = &self.gif_frames[idx.min(self.gif_frames.len() - 1)].pixels;
            if out.len() != pixels.len() {
                return false;
            }
            out.copy_from_slice(pixels);
            return true;
        }

        // 原始视频：边播边解（墙钟驱动，追不上就丢帧）
        if self.playlist[self.index].is_video_file() {
            let path = match &self.playlist[self.index] {
                PlaylistEntry::VideoFile { path } => path.clone(),
                _ => unreachable!(),
            };
            self.ensure_stream(&path);
            if self.stream.is_none() {
                if n > 1 {
                    self.advance();
                    return self.compose_into(out, transition, interval);
                }
                out.fill(0);
                return true;
            }

            let ft = self
                .stream
                .as_ref()
                .map(|s| s.frame_time())
                .unwrap_or_else(super::video::VideoStream::default_frame_time);
            let target =
                (self.anim_epoch.elapsed().as_nanos() / ft.as_nanos().max(1)) as u64;
            let mut steps = 0u32;
            while self.stream_shown < target && steps < 8 {
                steps += 1;
                if let Some(s) = &self.stream {
                    if let Some(f) = s.try_next() {
                        self.last_video = f;
                        self.stream_shown += 1;
                    } else if s.ended() {
                        if n > 1 {
                            self.advance();
                            return self.compose_into(out, transition, interval);
                        }
                        self.stream = None;
                        self.ensure_stream(&path);
                        break;
                    } else {
                        break;
                    }
                } else {
                    break;
                }
            }
            out.copy_from_slice(&self.last_video);
            return true;
        }

        // GIF / .dcvid：完全按墙钟选帧，USB 慢就跳帧，时长与原片一致
        if self.timed_anim && n > 1 && !self.loop_total.is_zero() {
            self.index = frame_index_at(
                &self.frame_starts,
                self.loop_total,
                self.anim_epoch.elapsed(),
            );
            return self.fill_entry(self.index, out);
        }

        let clock_t = if self.still_slideshow_ready(transition) {
            self.apply_slideshow_clock(interval)
        } else {
            let has_delay = self.playlist[self.index].is_animated();
            let may_advance = n > 1 && (has_delay || transition != ImageTransition::Single);

            match self.phase {
                PlayPhase::Hold => {
                    if may_advance {
                        let hold = self.playlist[self.index]
                            .delay()
                            .unwrap_or_else(|| Duration::from_secs(interval.seconds() as u64));
                        if self.phase_started.elapsed() >= hold {
                            let to = (self.index + 1) % n;
                            if !has_delay && transition != ImageTransition::Single {
                                self.phase = PlayPhase::Transition {
                                    from: self.index,
                                    to,
                                };
                                self.phase_started = Instant::now();
                            } else {
                                self.index = to;
                                self.phase_started = Instant::now();
                                self.stream = None;
                            }
                        }
                    }
                }
                PlayPhase::Transition { to, .. } => {
                    if self.phase_started.elapsed() >= Duration::from_millis(SLIDESHOW_TRANSITION_MS)
                    {
                        self.index = to;
                        self.phase = PlayPhase::Hold;
                        self.phase_started = Instant::now();
                    }
                }
            }
            None
        };

        match self.phase {
            PlayPhase::Hold => self.fill_entry(self.index, out),
            PlayPhase::Transition { from, to } => {
                let t = clock_t.unwrap_or_else(|| {
                    (self.phase_started.elapsed().as_secs_f32() / 0.45).clamp(0.0, 1.0)
                });
                let mut a = std::mem::take(&mut self.scratch_a);
                let mut b = std::mem::take(&mut self.scratch_b);
                let ok = self.fill_entry(from, &mut a) && self.fill_entry(to, &mut b);
                if !ok {
                    self.scratch_a = a;
                    self.scratch_b = b;
                    return self.fill_entry(self.index, out);
                }
                match transition {
                    ImageTransition::Fade => blend_fade(&a, &b, t, out),
                    ImageTransition::Slide => blend_slide(&a, &b, t, out),
                    ImageTransition::Single => {
                        self.scratch_a = a;
                        self.scratch_b = b;
                        return self.fill_entry(self.index, out);
                    }
                }
                self.scratch_a = a;
                self.scratch_b = b;
                true
            }
        }
    }
}

fn blend_fade(a: &[u8], b: &[u8], t: f32, out: &mut [u8]) {
    for i in (0..FRAME_BYTES).step_by(2) {
        let ca = a[i] as u16 | ((a[i + 1] as u16) << 8);
        let cb = b[i] as u16 | ((b[i + 1] as u16) << 8);
        let ra = ((ca >> 11) & 0x1f) as f32;
        let ga = ((ca >> 5) & 0x3f) as f32;
        let ba = (ca & 0x1f) as f32;
        let rb = ((cb >> 11) & 0x1f) as f32;
        let gb = ((cb >> 5) & 0x3f) as f32;
        let bb = (cb & 0x1f) as f32;
        let r = (ra * (1.0 - t) + rb * t) as u16;
        let g = (ga * (1.0 - t) + gb * t) as u16;
        let bl = (ba * (1.0 - t) + bb * t) as u16;
        let c = (r << 11) | (g << 5) | bl;
        out[i] = (c & 0xff) as u8;
        out[i + 1] = (c >> 8) as u8;
    }
}

fn blend_slide(a: &[u8], b: &[u8], t: f32, out: &mut [u8]) {
    let shift = ((WIDTH as f32) * t).round() as i32;
    for y in 0..HEIGHT as i32 {
        for x in 0..WIDTH as i32 {
            let src_x = x + shift;
            let (px, use_b) = if src_x < WIDTH as i32 {
                (src_x, false)
            } else {
                (src_x - WIDTH as i32, true)
            };
            let src = if use_b { b } else { a };
            let si = ((y * WIDTH as i32 + px) as usize) * 2;
            let di = ((y * WIDTH as i32 + x) as usize) * 2;
            out[di] = src[si];
            out[di + 1] = src[si + 1];
        }
    }
}

/// 简单签名：路径列表 + 焦点 + 切换模式（影响是否锁单张静图）
pub fn playlist_signature(
    images: &[String],
    gifs: &[String],
    videos: &[String],
    focus: Option<&str>,
    transition: ImageTransition,
    interval: TransitionInterval,
    epoch_ms: u64,
) -> u64 {
    use std::collections::hash_map::DefaultHasher;
    use std::hash::{Hash, Hasher};
    let mut h = DefaultHasher::new();
    images.hash(&mut h);
    gifs.hash(&mut h);
    videos.hash(&mut h);
    focus.hash(&mut h);
    transition.hash(&mut h);
    interval.hash(&mut h);
    epoch_ms.hash(&mut h);
    h.finish()
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{ImageBuffer, Rgba};
    use std::fs;

    fn temp_media(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join("coolrs-playlist-test");
        let _ = fs::create_dir_all(&dir);
        dir.join(name)
    }

    fn write_png(path: &Path) {
        let img: ImageBuffer<Rgba<u8>, Vec<u8>> =
            ImageBuffer::from_pixel(4, 4, Rgba([255, 0, 0, 255]));
        img.save(path).unwrap();
    }

    fn write_empty(path: &Path) {
        fs::write(path, b"x").unwrap();
    }

    fn kinds(list: &[PlaylistEntry]) -> Vec<&'static str> {
        list.iter()
            .map(|e| match e {
                PlaylistEntry::Ram(_) => "image",
                PlaylistEntry::GifFile { .. } => "gif",
                PlaylistEntry::VideoFile { .. } | PlaylistEntry::DcVid { .. } => "video",
            })
            .collect()
    }

    #[test]
    fn image_focus_slideshow_stays_on_stills() {
        let a = temp_media("a.png");
        let b = temp_media("b.png");
        let gif = temp_media("c.gif");
        let video = temp_media("d.mp4");
        write_png(&a);
        write_png(&b);
        write_empty(&gif);
        write_empty(&video);

        let images = vec![a.to_string_lossy().into_owned(), b.to_string_lossy().into_owned()];
        let gifs = vec![gif.to_string_lossy().into_owned()];
        let videos = vec![video.to_string_lossy().into_owned()];

        let list = build_playlist(
            &images,
            &gifs,
            &videos,
            Some(&images[0]),
            ImageTransition::Slide,
        );
        assert_eq!(kinds(&list), vec!["image", "image"]);

        let gif_only = build_playlist(
            &images,
            &gifs,
            &videos,
            Some(&gifs[0]),
            ImageTransition::Slide,
        );
        assert_eq!(kinds(&gif_only), vec!["gif"]);
    }

    #[test]
    fn slideshow_slot_advances_and_highlights_next() {
        let epoch = 1_000_000;
        let hold = slideshow_slot(epoch, epoch + 100, 1, 3, TransitionInterval::Sec3);
        assert_eq!(hold.from, 1);
        assert!(hold.transition_t.is_none());

        let fading = slideshow_slot(epoch, epoch + 3_000 + 10, 1, 3, TransitionInterval::Sec3);
        assert_eq!(fading.from, 1);
        assert_eq!(fading.to, 2);
        assert!(fading.transition_t.is_some());

        let next = slideshow_slot(
            epoch,
            epoch + 3_000 + SLIDESHOW_TRANSITION_MS + 10,
            1,
            3,
            TransitionInterval::Sec3,
        );
        assert_eq!(next.from, 2);
    }
}
