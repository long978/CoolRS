//! Argus Monitor 风格配色：深色底、高对比数据、青绿强调色。

use egui::{Color32, CornerRadius, Stroke, Style, Visuals};

pub const BG_APP: Color32 = Color32::from_rgb(18, 20, 22);
pub const BG_PANEL: Color32 = Color32::from_rgb(28, 31, 34);
pub const BG_CARD: Color32 = Color32::from_rgb(34, 38, 42);
pub const BG_SIDEBAR: Color32 = Color32::from_rgb(22, 24, 27);
pub const BG_INPUT: Color32 = Color32::from_rgb(40, 44, 48);

pub const BORDER: Color32 = Color32::from_rgb(55, 60, 66);

pub const ACCENT: Color32 = Color32::from_rgb(0, 180, 175);
pub const ACCENT_DIM: Color32 = Color32::from_rgb(0, 120, 118);
pub const ACCENT_SOFT: Color32 = Color32::from_rgba_premultiplied(0, 28, 27, 40);

pub const TEXT: Color32 = Color32::from_rgb(230, 234, 238);
pub const TEXT_DIM: Color32 = Color32::from_rgb(150, 158, 168);
pub const TEXT_MUTED: Color32 = Color32::from_rgb(100, 108, 118);
pub const WARN: Color32 = Color32::from_rgb(220, 160, 60);

pub const SIDEBAR_WIDTH: f32 = 56.0;
pub const CARD_RADIUS: u8 = 4;

pub fn apply(ctx: &egui::Context) {
    let mut style = Style::default();
    style.spacing.item_spacing = egui::vec2(8.0, 6.0);
    style.spacing.button_padding = egui::vec2(10.0, 5.0);
    style.spacing.window_margin = egui::Margin::same(0);
    style.visuals = argus_visuals();
    ctx.set_style(style);
}

fn argus_visuals() -> Visuals {
    let mut v = Visuals::dark();
    v.override_text_color = Some(TEXT);
    v.window_fill = BG_APP;
    v.panel_fill = BG_PANEL;
    v.extreme_bg_color = BG_INPUT;
    v.faint_bg_color = BG_CARD;
    v.widgets.noninteractive.bg_fill = BG_CARD;
    v.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, TEXT_DIM);
    v.widgets.inactive.bg_fill = BG_INPUT;
    v.widgets.inactive.fg_stroke = Stroke::new(1.0_f32, TEXT);
    v.widgets.hovered.bg_fill = Color32::from_rgb(48, 54, 60);
    v.widgets.hovered.fg_stroke = Stroke::new(1.0_f32, ACCENT);
    v.widgets.active.bg_fill = ACCENT_DIM;
    v.widgets.active.fg_stroke = Stroke::new(1.0_f32, TEXT);
    v.selection.bg_fill = ACCENT_SOFT;
    v.selection.stroke = Stroke::new(1.0_f32, ACCENT);
    v.hyperlink_color = ACCENT;
    v.window_stroke = Stroke::new(1.0_f32, BORDER);
    let r = CornerRadius::same(CARD_RADIUS);
    v.widgets.noninteractive.corner_radius = r;
    v.widgets.inactive.corner_radius = r;
    v.widgets.hovered.corner_radius = r;
    v.widgets.active.corner_radius = r;
    v
}

pub fn card_frame() -> egui::Frame {
    egui::Frame::NONE
        .fill(BG_CARD)
        .stroke(Stroke::new(1.0_f32, BORDER))
        .corner_radius(CARD_RADIUS)
        .inner_margin(egui::Margin::same(12))
}

pub fn section_frame() -> egui::Frame {
    egui::Frame::NONE
        .fill(BG_PANEL)
        .stroke(Stroke::new(1.0_f32, BORDER))
        .corner_radius(CARD_RADIUS)
        .inner_margin(egui::Margin::same(14))
}
