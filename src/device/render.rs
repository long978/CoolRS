//! 主机侧绘制 320×240 数字监控画面 → RGB565 LE。
//! 无第三方字体依赖，用内置 5×7 点阵，降低内存。

use super::protocol::{FRAME_BYTES, HEIGHT, WIDTH};
use crate::device::{DigitalSlot, LmDeviceState};
use crate::monitor::SystemSnapshot;
use crate::settings::TempUnit;

const BG: u16 = rgb565(8, 10, 14);
const ACCENT: u16 = rgb565(0, 200, 190);
const TEXT: u16 = rgb565(230, 234, 238);
const MUTED: u16 = rgb565(120, 128, 140);
const GRID: u16 = rgb565(24, 28, 34);

#[inline]
const fn rgb565(r: u8, g: u8, b: u8) -> u16 {
    (((r as u16) >> 3) << 11) | (((g as u16) >> 2) << 5) | ((b as u16) >> 3)
}

pub struct Framebuffer {
    pub pixels: Vec<u8>,
}

impl Framebuffer {
    pub fn new() -> Self {
        Self {
            pixels: vec![0; FRAME_BYTES],
        }
    }

    pub fn clear(&mut self, color: u16) {
        // color: RGB565
        for chunk in self.pixels.chunks_exact_mut(2) {
            chunk[0] = (color & 0xff) as u8;
            chunk[1] = (color >> 8) as u8;
        }
    }

    #[inline]
    fn put(&mut self, x: i32, y: i32, color: u16) {
        if x < 0 || y < 0 || x >= WIDTH as i32 || y >= HEIGHT as i32 {
            return;
        }
        let i = ((y as usize) * WIDTH + x as usize) * 2;
        self.pixels[i] = (color & 0xff) as u8;
        self.pixels[i + 1] = (color >> 8) as u8;
    }

    fn fill_rect(&mut self, x: i32, y: i32, w: i32, h: i32, color: u16) {
        for yy in y..y + h {
            for xx in x..x + w {
                self.put(xx, yy, color);
            }
        }
    }

    fn hline(&mut self, x0: i32, x1: i32, y: i32, color: u16) {
        for x in x0..=x1 {
            self.put(x, y, color);
        }
    }

    /// 5×7 点阵，scale 放大。
    fn draw_char(&mut self, x: i32, y: i32, ch: char, color: u16, scale: i32) {
        let glyph = glyph5x7(ch);
        for row in 0..7 {
            let bits = glyph[row];
            for col in 0..5 {
                if bits & (0x10 >> col) != 0 {
                    self.fill_rect(
                        x + col * scale,
                        y + row as i32 * scale,
                        scale,
                        scale,
                        color,
                    );
                }
            }
        }
    }

    fn draw_text(&mut self, mut x: i32, y: i32, text: &str, color: u16, scale: i32) {
        let advance = 6 * scale;
        for ch in text.chars() {
            self.draw_char(x, y, ch, color, scale);
            x += advance;
        }
    }

    fn text_width(text: &str, scale: i32) -> i32 {
        text.chars().count() as i32 * 6 * scale
    }
}

pub fn render_digital(
    fb: &mut Framebuffer,
    state: &LmDeviceState,
    snap: &SystemSnapshot,
    temp_unit: TempUnit,
) {
    fb.clear(BG);

    // 网格背景（Argus/监控风）
    for y in (0..HEIGHT as i32).step_by(16) {
        fb.hline(0, WIDTH as i32 - 1, y, GRID);
    }
    for x in (0..WIDTH as i32).step_by(16) {
        for y in 0..HEIGHT as i32 {
            fb.put(x, y, GRID);
        }
    }

    let main = slot_text(state.main_data, snap, temp_unit);
    let aux1 = slot_text(state.aux1, snap, temp_unit);
    let aux2 = slot_text(state.aux2, snap, temp_unit);
    let main_label = slot_label_en(state.main_data);

    // 顶栏
    fb.draw_text(12, 10, "COOLRS", ACCENT, 2);
    fb.draw_text(12, 32, main_label, MUTED, 2);

    // 主数值居中
    let scale = 5;
    let tw = Framebuffer::text_width(&main, scale);
    let mx = ((WIDTH as i32) - tw) / 2;
    fb.draw_text(mx, 90, &main, ACCENT, scale);

    // 辅助
    fb.draw_text(16, 190, &format!("{}  {}", aux1, aux2), TEXT, 2);
    fb.draw_text(16, 214, "LM-SERIES", MUTED, 1);
}

fn lcd_temp(celsius: Option<f32>, temp_unit: TempUnit) -> String {
    match celsius {
        Some(value) => match temp_unit {
            TempUnit::Celsius => format!("{value:.0}C"),
            TempUnit::Fahrenheit => format!("{:.0}F", value * 1.8 + 32.0),
        },
        None => "--".into(),
    }
}

fn lcd_watts(watts: Option<f32>) -> String {
    watts
        .map(|value| format!("{value:.0}W"))
        .unwrap_or_else(|| "--".into())
}

fn slot_label_en(slot: DigitalSlot) -> &'static str {
    match slot {
        DigitalSlot::CpuTemp => "CPU TEMP",
        DigitalSlot::CpuFreq => "CPU FREQ",
        DigitalSlot::CpuPower => "CPU POWER",
        DigitalSlot::GpuTemp => "GPU TEMP",
        DigitalSlot::GpuPower => "GPU POWER",
        DigitalSlot::GpuLoad => "GPU LOAD",
        DigitalSlot::MemUsage => "MEMORY",
    }
}

fn slot_text(slot: DigitalSlot, snap: &SystemSnapshot, temp_unit: TempUnit) -> String {
    match slot {
        DigitalSlot::CpuTemp => lcd_temp(snap.cpu_temp_c, temp_unit),
        DigitalSlot::CpuFreq => format!("{}M", snap.cpu_freq_mhz),
        DigitalSlot::CpuPower => lcd_watts(snap.cpu_power_w),
        DigitalSlot::GpuTemp => lcd_temp(snap.gpu.temperature_c, temp_unit),
        DigitalSlot::GpuPower => lcd_watts(snap.gpu.power_w),
        DigitalSlot::GpuLoad => snap
            .gpu
            .load
            .map(|value| format!("{value:.0}%"))
            .unwrap_or_else(|| "--".into()),
        DigitalSlot::MemUsage => format!("{:.0}G", snap.mem_used_gb),
    }
}

/// 精简 5×7：数字、大写、部分符号。
fn glyph5x7(ch: char) -> [u8; 7] {
    match ch.to_ascii_uppercase() {
        '0' => [0x1E, 0x21, 0x23, 0x25, 0x29, 0x21, 0x1E],
        '1' => [0x08, 0x18, 0x08, 0x08, 0x08, 0x08, 0x1C],
        '2' => [0x1E, 0x21, 0x01, 0x0E, 0x10, 0x20, 0x3F],
        '3' => [0x1E, 0x21, 0x01, 0x0E, 0x01, 0x21, 0x1E],
        '4' => [0x04, 0x0C, 0x14, 0x24, 0x3F, 0x04, 0x04],
        '5' => [0x3F, 0x20, 0x3E, 0x01, 0x01, 0x21, 0x1E],
        '6' => [0x0E, 0x10, 0x20, 0x3E, 0x21, 0x21, 0x1E],
        '7' => [0x3F, 0x01, 0x02, 0x04, 0x08, 0x08, 0x08],
        '8' => [0x1E, 0x21, 0x21, 0x1E, 0x21, 0x21, 0x1E],
        '9' => [0x1E, 0x21, 0x21, 0x1F, 0x01, 0x02, 0x1C],
        'A' => [0x0E, 0x11, 0x11, 0x1F, 0x11, 0x11, 0x11],
        'B' => [0x1E, 0x11, 0x11, 0x1E, 0x11, 0x11, 0x1E],
        'C' => [0x0E, 0x11, 0x10, 0x10, 0x10, 0x11, 0x0E],
        'D' => [0x1E, 0x11, 0x11, 0x11, 0x11, 0x11, 0x1E],
        'E' => [0x1F, 0x10, 0x10, 0x1E, 0x10, 0x10, 0x1F],
        'F' => [0x1F, 0x10, 0x10, 0x1E, 0x10, 0x10, 0x10],
        'G' => [0x0E, 0x11, 0x10, 0x17, 0x11, 0x11, 0x0F],
        'H' => [0x11, 0x11, 0x11, 0x1F, 0x11, 0x11, 0x11],
        'I' => [0x0E, 0x04, 0x04, 0x04, 0x04, 0x04, 0x0E],
        'L' => [0x10, 0x10, 0x10, 0x10, 0x10, 0x10, 0x1F],
        'M' => [0x11, 0x1B, 0x15, 0x11, 0x11, 0x11, 0x11],
        'N' => [0x11, 0x19, 0x15, 0x13, 0x11, 0x11, 0x11],
        'O' => [0x0E, 0x11, 0x11, 0x11, 0x11, 0x11, 0x0E],
        'P' => [0x1E, 0x11, 0x11, 0x1E, 0x10, 0x10, 0x10],
        'R' => [0x1E, 0x11, 0x11, 0x1E, 0x14, 0x12, 0x11],
        'S' => [0x0F, 0x10, 0x10, 0x0E, 0x01, 0x01, 0x1E],
        'T' => [0x1F, 0x04, 0x04, 0x04, 0x04, 0x04, 0x04],
        'U' => [0x11, 0x11, 0x11, 0x11, 0x11, 0x11, 0x0E],
        'W' => [0x11, 0x11, 0x11, 0x15, 0x15, 0x1B, 0x11],
        'X' => [0x11, 0x11, 0x0A, 0x04, 0x0A, 0x11, 0x11],
        'Y' => [0x11, 0x11, 0x0A, 0x04, 0x04, 0x04, 0x04],
        '%' => [0x19, 0x1A, 0x02, 0x04, 0x08, 0x13, 0x23],
        '-' => [0x00, 0x00, 0x00, 0x1F, 0x00, 0x00, 0x00],
        '.' => [0x00, 0x00, 0x00, 0x00, 0x00, 0x0C, 0x0C],
        ' ' => [0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00],
        _ => [0x1F, 0x11, 0x11, 0x11, 0x11, 0x11, 0x1F],
    }
}
