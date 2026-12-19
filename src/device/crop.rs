//! 上传框选：归一化裁剪区（固定 4:3）→ 静图/GIF 烘焙、视频旁路参数。

use super::media::ensure_media_dir;
use super::protocol::{HEIGHT, WIDTH};
use image::imageops::FilterType;
use image::{Delay, DynamicImage, Frame, RgbaImage};
use serde::{Deserialize, Serialize};
use std::fs::File;
use std::io::{BufReader, BufWriter};
use std::path::{Path, PathBuf};

/// 相对源图 [0,1] 的裁剪矩形；宽高比恒为 4:3。
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct NormRect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl NormRect {
    /// 归一化坐标下，使像素宽高比为 4:3 时的 `w/h`。
    pub fn norm_wh_ratio(src_w: u32, src_h: u32) -> f32 {
        (WIDTH as f32 / HEIGHT as f32) * (src_h.max(1) as f32 / src_w.max(1) as f32)
    }

    pub fn clamp_in(self, src_w: u32, src_h: u32) -> Self {
        let ratio = Self::norm_wh_ratio(src_w, src_h).max(1e-6);
        let mut w = self.w.clamp(0.02, 1.0);
        let mut h = w / ratio;
        if h > 1.0 {
            h = 1.0;
            w = (h * ratio).min(1.0);
            h = w / ratio;
        }
        let x = self.x.clamp(0.0, (1.0 - w).max(0.0));
        let y = self.y.clamp(0.0, (1.0 - h).max(0.0));
        Self { x, y, w, h }
    }

    /// 源图内最大居中 4:3 区域（与旧 fit_cover 一致）。
    pub fn cover(src_w: u32, src_h: u32) -> Self {
        let sw = src_w.max(1) as f32;
        let sh = src_h.max(1) as f32;
        let screen = WIDTH as f32 / HEIGHT as f32;
        let src = sw / sh;
        let r = if src > screen {
            let w = screen / src;
            Self {
                x: (1.0 - w) * 0.5,
                y: 0.0,
                w,
                h: 1.0,
            }
        } else {
            let h = src / screen;
            Self {
                x: 0.0,
                y: (1.0 - h) * 0.5,
                w: 1.0,
                h,
            }
        };
        r.clamp_in(src_w, src_h)
    }

    pub fn to_pixels(self, src_w: u32, src_h: u32) -> (u32, u32, u32, u32) {
        let r = self.clamp_in(src_w, src_h);
        let x = ((r.x * src_w as f32).round() as u32).min(src_w.saturating_sub(1));
        let y = ((r.y * src_h as f32).round() as u32).min(src_h.saturating_sub(1));
        let w = ((r.w * src_w as f32).round() as u32)
            .max(1)
            .min(src_w.saturating_sub(x));
        let h = ((r.h * src_h as f32).round() as u32)
            .max(1)
            .min(src_h.saturating_sub(y));
        (x, y, w, h)
    }

    /// FFmpeg crop+scale 滤镜（基于源尺寸表达式）。
    pub fn ffmpeg_vf(self) -> String {
        format!(
            "crop=iw*{:.6}:ih*{:.6}:iw*{:.6}:ih*{:.6},scale={WIDTH}:{HEIGHT},setsar=1",
            self.w, self.h, self.x, self.y
        )
    }
}

fn stamp_name(src: &Path, ext: &str) -> PathBuf {
    let dir = ensure_media_dir();
    let stem = src
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("media");
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    dir.join(format!("{stamp}_{stem}.{ext}"))
}

fn crop_resize_rgba(img: &RgbaImage, rect: NormRect) -> RgbaImage {
    let (sw, sh) = img.dimensions();
    let (x, y, w, h) = rect.to_pixels(sw, sh);
    let cropped = image::imageops::crop_imm(img, x, y, w, h).to_image();
    image::imageops::resize(
        &cropped,
        WIDTH as u32,
        HEIGHT as u32,
        FilterType::Triangle,
    )
}

/// 静图：裁剪并导出 320×240 PNG 到媒体库。
pub fn bake_still(src: &Path, rect: NormRect) -> Result<PathBuf, String> {
    let img = image::open(src)
        .map_err(|e| e.to_string())?
        .to_rgba8();
    let out = crop_resize_rgba(&img, rect);
    let dest = stamp_name(src, "png");
    out.save(&dest).map_err(|e| e.to_string())?;
    Ok(dest)
}

/// GIF：同一选区应用到全部帧，导出新 GIF。
pub fn bake_gif(src: &Path, rect: NormRect) -> Result<PathBuf, String> {
    let file = File::open(src).map_err(|e| e.to_string())?;
    let decoder = image::codecs::gif::GifDecoder::new(BufReader::new(file))
        .map_err(|e| e.to_string())?;
    use image::AnimationDecoder;
    let frames = decoder.into_frames();
    let dest = stamp_name(src, "gif");
    let out_file = File::create(&dest).map_err(|e| e.to_string())?;
    let mut encoder = image::codecs::gif::GifEncoder::new(BufWriter::new(out_file));
    encoder
        .set_repeat(image::codecs::gif::Repeat::Infinite)
        .map_err(|e| e.to_string())?;

    let mut count = 0u32;
    for frame in frames {
        let frame = frame.map_err(|e| e.to_string())?;
        let delay = frame.delay().numer_denom_ms();
        let ms = if delay.1 == 0 {
            100
        } else {
            (delay.0 / delay.1).max(20)
        };
        let rgba = crop_resize_rgba(&frame.into_buffer(), rect);
        let delay = Delay::from_numer_denom_ms(ms, 1);
        encoder
            .encode_frame(Frame::from_parts(rgba, 0, 0, delay))
            .map_err(|e| e.to_string())?;
        count += 1;
    }
    if count == 0 {
        let _ = std::fs::remove_file(&dest);
        return Err("GIF 无有效帧".into());
    }
    Ok(dest)
}

fn crop_sidecar_path(video: &Path) -> PathBuf {
    let mut p = video.to_path_buf();
    let ext = p
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| format!("{e}.crop.json"))
        .unwrap_or_else(|| "crop.json".into());
    p.set_extension(ext);
    p
}

/// 视频编辑：画面裁剪 + 时间裁切（相对片长 0..=1）。
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct VideoEdit {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    #[serde(default)]
    pub start: f32,
    #[serde(default = "default_edit_end")]
    pub end: f32,
}

fn default_edit_end() -> f32 {
    1.0
}

impl VideoEdit {
    pub fn from_rect(rect: NormRect) -> Self {
        let r = rect;
        Self {
            x: r.x,
            y: r.y,
            w: r.w,
            h: r.h,
            start: 0.0,
            end: 1.0,
        }
    }

    pub fn rect(self) -> NormRect {
        NormRect {
            x: self.x,
            y: self.y,
            w: self.w,
            h: self.h,
        }
    }

    pub fn clamp_trim(mut self) -> Self {
        self.start = self.start.clamp(0.0, 0.98);
        self.end = self.end.clamp(self.start + 0.02, 1.0);
        self
    }

    pub fn start_secs(self, duration: f64) -> f64 {
        (self.start as f64 * duration).max(0.0)
    }

    pub fn duration_secs(self, duration: f64) -> f64 {
        let s = self.start_secs(duration);
        let e = (self.end as f64 * duration).max(s + 0.05);
        (e - s).max(0.05)
    }
}

pub fn load_video_edit(video: &Path) -> Option<VideoEdit> {
    let path = crop_sidecar_path(video);
    let f = File::open(path).ok()?;
    let v: serde_json::Value = serde_json::from_reader(f).ok()?;
    if let Ok(edit) = serde_json::from_value::<VideoEdit>(v.clone()) {
        return Some(edit.clamp_trim());
    }
    // 兼容旧版仅 NormRect
    let rect: NormRect = serde_json::from_value(v).ok()?;
    Some(VideoEdit::from_rect(rect))
}


/// 编辑器用首帧（保持比例，长边不超过 960）。
pub fn load_editor_rgba(path: &Path) -> Result<(u32, u32, Vec<u8>), String> {
    let img = image::open(path).map_err(|e| e.to_string())?;
    Ok(downscale_editor(img))
}

fn downscale_editor(img: DynamicImage) -> (u32, u32, Vec<u8>) {
    let rgba = img.to_rgba8();
    let (w, h) = rgba.dimensions();
    let long = w.max(h);
    if long <= 960 {
        return (w, h, rgba.into_raw());
    }
    let scale = 960.0 / long as f32;
    let nw = ((w as f32) * scale).round().max(1.0) as u32;
    let nh = ((h as f32) * scale).round().max(1.0) as u32;
    let resized = image::imageops::resize(&rgba, nw, nh, FilterType::Triangle);
    (nw, nh, resized.into_raw())
}

/// 从已烘焙选区生成小预览（320×240）。
pub fn preview_crop_rgba(src: &RgbaImage, rect: NormRect) -> RgbaImage {
    crop_resize_rgba(src, rect)
}
