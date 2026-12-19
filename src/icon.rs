//! 应用图标（托盘 / 窗口共用）。

use image::imageops::FilterType;

const APP_ICON_BYTES: &[u8] = include_bytes!("../assets/app-icon.jpg");

/// 解码并缩放到指定边长，返回 RGBA8。
pub fn rgba_square(size: u32) -> Option<(Vec<u8>, u32, u32)> {
    let img = image::load_from_memory(APP_ICON_BYTES).ok()?;
    let rgba = img
        .resize_exact(size, size, FilterType::Lanczos3)
        .into_rgba8();
    Some((rgba.into_raw(), size, size))
}
