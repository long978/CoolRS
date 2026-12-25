//! 设备列表页：对齐官方 DeepCool「设备」——标题 + 可点击产品卡片。

use crate::device::{DeviceStatus, DigitalSlot, LmDeviceState, LmMode};
use crate::monitor::SystemSnapshot;
use crate::settings::{format_watts, TempUnit};
use crate::theme::{ACCENT, BG_CARD, BORDER, TEXT, TEXT_DIM, TEXT_MUTED};
use crate::ui::widgets::cpu_temp_service_hint;
use egui::{
    Align2, Color32, FontId, Pos2, Rect, RichText, Sense, Stroke, Ui, Vec2,
};

const CARD_H: f32 = 156.0;
const CARD_RADIUS: f32 = 6.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeviceListAction {
    None,
    OpenDevice,
    OpenSettings,
}

pub fn show_device_list(
    ui: &mut Ui,
    device: &LmDeviceState,
    snap: &SystemSnapshot,
    temp_unit: TempUnit,
    usb_status: &DeviceStatus,
) -> DeviceListAction {
    ui.label(
        RichText::new("设备")
            .font(FontId::proportional(22.0))
            .color(TEXT)
            .strong(),
    );
    ui.add_space(8.0);
    let mut action = DeviceListAction::None;
    if cpu_temp_service_hint(ui, snap.cpu_temp_c) {
        action = DeviceListAction::OpenSettings;
    } else {
        ui.add_space(14.0);
    }

    egui::ScrollArea::vertical()
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            if lm_series_card(ui, device, snap, temp_unit, usb_status)
                && action == DeviceListAction::None
            {
                action = DeviceListAction::OpenDevice;
            }
            action
        })
        .inner
}

fn lm_series_card(
    ui: &mut Ui,
    device: &LmDeviceState,
    snap: &SystemSnapshot,
    temp_unit: TempUnit,
    usb_status: &DeviceStatus,
) -> bool {
    let width = ui.available_width().max(520.0);
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(width, CARD_H), Sense::click());
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }

    let fill = if resp.hovered() {
        Color32::from_rgb(40, 45, 50)
    } else {
        BG_CARD
    };
    let stroke = if resp.hovered() {
        Stroke::new(1.0_f32, ACCENT)
    } else {
        Stroke::new(1.0_f32, BORDER)
    };
    ui.painter().rect_filled(rect, CARD_RADIUS, fill);
    ui.painter()
        .rect_stroke(rect, CARD_RADIUS, stroke, egui::StrokeKind::Inside);

    let pad = 20.0;
    paint_device_badge(
        ui,
        Rect::from_min_size(
            Pos2::new(rect.min.x + pad, rect.center().y - 22.0),
            Vec2::splat(44.0),
        ),
    );

    let name_x = rect.min.x + pad + 56.0;
    ui.painter().text(
        Pos2::new(name_x, rect.center().y - 12.0),
        Align2::LEFT_CENTER,
        &device.model,
        FontId::proportional(26.0),
        TEXT,
    );
    ui.painter().text(
        Pos2::new(name_x, rect.center().y + 16.0),
        Align2::LEFT_CENTER,
        "LCD Liquid Cooler",
        FontId::proportional(13.0),
        TEXT_DIM,
    );
    if !usb_status.connected {
        ui.painter().text(
            Pos2::new(name_x, rect.center().y + 36.0),
            Align2::LEFT_CENTER,
            "未连接 · 预览模式",
            FontId::proportional(11.0),
            TEXT_MUTED,
        );
    }

    // 中间产品示意：冷头 + LCD 读数
    let art_w = 96.0;
    let art_h = 118.0;
    let metrics_w = 118.0;
    let chevron_w = 28.0;
    let art_right = rect.max.x - pad - chevron_w - metrics_w - 18.0;
    let art_rect = Rect::from_center_size(
        Pos2::new(art_right - art_w * 0.5, rect.center().y),
        Vec2::new(art_w, art_h),
    );
    paint_lm_cooler(ui, art_rect, device, snap, temp_unit);

    let metrics_x = rect.max.x - pad - chevron_w - metrics_w;
    paint_metrics(
        ui,
        Pos2::new(metrics_x, rect.min.y + 22.0),
        snap,
        temp_unit,
    );

    paint_chevron(
        ui,
        Pos2::new(rect.max.x - pad - 6.0, rect.center().y),
        if resp.hovered() { ACCENT } else { TEXT_DIM },
    );

    resp.clicked()
}

fn paint_device_badge(ui: &Ui, rect: Rect) {
    ui.painter()
        .rect_filled(rect, 8.0, Color32::from_rgb(24, 27, 30));
    ui.painter().rect_stroke(
        rect,
        8.0,
        Stroke::new(1.0_f32, BORDER),
        egui::StrokeKind::Inside,
    );
    let inner = rect.shrink(8.0);
    let pump = Rect::from_center_size(inner.center(), Vec2::new(22.0, 22.0));
    ui.painter()
        .rect_filled(pump, 3.0, Color32::from_rgb(52, 56, 62));
    ui.painter().rect_filled(
        pump.shrink(3.5),
        2.0,
        Color32::from_rgb(8, 12, 14),
    );
    ui.painter().text(
        pump.center(),
        Align2::CENTER_CENTER,
        "LM",
        FontId::proportional(8.0),
        ACCENT,
    );
}

fn paint_lm_cooler(
    ui: &Ui,
    rect: Rect,
    device: &LmDeviceState,
    snap: &SystemSnapshot,
    temp_unit: TempUnit,
) {
    let pump_size = 88.0;
    let pump = Rect::from_center_size(rect.center(), Vec2::splat(pump_size));

    // 冷头外壳
    ui.painter()
        .rect_filled(pump, 10.0, Color32::from_rgb(48, 52, 58));
    ui.painter().rect_stroke(
        pump,
        10.0,
        Stroke::new(1.2_f32, Color32::from_rgb(72, 78, 86)),
        egui::StrokeKind::Outside,
    );
    let lip = pump.shrink(5.0);
    ui.painter()
        .rect_filled(lip, 6.0, Color32::from_rgb(22, 24, 28));

    let screen = pump.shrink(11.0);
    ui.painter()
        .rect_filled(screen, 3.0, Color32::from_rgb(6, 8, 10));

    paint_lcd_readout(ui, screen, device, snap, temp_unit);
}

fn paint_lcd_readout(
    ui: &Ui,
    screen: Rect,
    device: &LmDeviceState,
    snap: &SystemSnapshot,
    temp_unit: TempUnit,
) {
    if device.mode == LmMode::Multimedia {
        ui.painter().text(
            screen.center() - Vec2::new(0.0, 6.0),
            Align2::CENTER_CENTER,
            "MEDIA",
            FontId::proportional(11.0),
            ACCENT,
        );
        ui.painter().text(
            screen.center() + Vec2::new(0.0, 10.0),
            Align2::CENTER_CENTER,
            "LCD",
            FontId::proportional(9.0),
            TEXT_MUTED,
        );
        return;
    }

    let main = compact_slot(device.main_data, snap, temp_unit);
    let a1 = compact_slot(device.aux1, snap, temp_unit);
    let a2 = compact_slot(device.aux2, snap, temp_unit);

    ui.painter().text(
        screen.center() - Vec2::new(0.0, 14.0),
        Align2::CENTER_CENTER,
        &main,
        FontId::proportional(18.0),
        Color32::from_rgb(236, 240, 244),
    );
    ui.painter().text(
        screen.center() + Vec2::new(0.0, 4.0),
        Align2::CENTER_CENTER,
        device.main_data.label(),
        FontId::proportional(8.0),
        TEXT_MUTED,
    );
    ui.painter().text(
        screen.center() + Vec2::new(0.0, 16.0),
        Align2::CENTER_CENTER,
        format!("{a1}   {a2}"),
        FontId::proportional(9.0),
        TEXT_DIM,
    );
}

fn compact_slot(slot: DigitalSlot, snap: &SystemSnapshot, temp_unit: TempUnit) -> String {
    match slot {
        DigitalSlot::CpuTemp => temp_unit.format_opt(snap.cpu_temp_c).replace(' ', ""),
        DigitalSlot::CpuFreq => format!("{:.1}", snap.cpu_freq_mhz as f32 / 1000.0),
        DigitalSlot::CpuPower => snap
            .cpu_power_w
            .map(|value| format!("{value:.0}W"))
            .unwrap_or_else(|| "—".into()),
        DigitalSlot::GpuTemp => temp_unit.format_opt(snap.gpu.temperature_c).replace(' ', ""),
        DigitalSlot::GpuPower => snap
            .gpu
            .power_w
            .map(|value| format!("{value:.0}W"))
            .unwrap_or_else(|| "—".into()),
        DigitalSlot::GpuLoad => snap
            .gpu
            .load
            .map(|value| format!("{value:.0}%"))
            .unwrap_or_else(|| "—".into()),
        DigitalSlot::MemUsage => format!("{:.0}%", {
            if snap.mem_total_gb > 0.0 {
                snap.mem_used_gb / snap.mem_total_gb * 100.0
            } else {
                0.0
            }
        }),
    }
}

fn paint_metrics(ui: &Ui, origin: Pos2, snap: &SystemSnapshot, temp_unit: TempUnit) {
    let rows = [
        (temp_unit.format_opt(snap.cpu_temp_c), "CPU 温度"),
        (format!("{:.0} %", snap.cpu_load), "CPU 使用率"),
        (format_watts(snap.cpu_power_w), "CPU 功耗"),
    ];
    let mut y = origin.y;
    for (value, label) in rows {
        ui.painter().text(
            Pos2::new(origin.x, y),
            Align2::LEFT_TOP,
            value,
            FontId::proportional(18.0),
            TEXT,
        );
        ui.painter().text(
            Pos2::new(origin.x, y + 20.0),
            Align2::LEFT_TOP,
            label,
            FontId::proportional(11.0),
            TEXT_MUTED,
        );
        y += 38.0;
    }
}

fn paint_chevron(ui: &Ui, center: Pos2, color: Color32) {
    let stroke = Stroke::new(1.8_f32, color);
    ui.painter().line_segment(
        [
            Pos2::new(center.x - 4.0, center.y - 7.0),
            Pos2::new(center.x + 4.0, center.y),
        ],
        stroke,
    );
    ui.painter().line_segment(
        [
            Pos2::new(center.x + 4.0, center.y),
            Pos2::new(center.x - 4.0, center.y + 7.0),
        ],
        stroke,
    );
}
