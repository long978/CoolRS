use crate::theme::{self, ACCENT, ACCENT_DIM, BORDER, TEXT, TEXT_DIM, TEXT_MUTED};
use egui::{Color32, FontId, Pos2, Rect, RichText, Sense, Stroke, Ui, Vec2};

/// 读不到 CPU 温度且特权服务未开启时，给出可点进设置的提示。返回 true 表示用户要去设置。
pub fn cpu_temp_service_hint(ui: &mut Ui, cpu_temp_c: Option<f32>) -> bool {
    if !crate::sensor_service::needs_enable_hint(cpu_temp_c) {
        return false;
    }
    let mut open_settings = false;
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        ui.label(
            RichText::new("读不到 CPU 温度。特权服务未开启，")
                .color(TEXT_DIM)
                .size(12.0),
        );
        let link = ui.add(
            egui::Label::new(RichText::new("去设置开启").color(ACCENT).size(12.0))
                .sense(Sense::click()),
        );
        if link.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        if link.clicked() {
            open_settings = true;
        }
    });
    ui.add_space(8.0);
    open_settings
}

pub fn page_title(ui: &mut Ui, title: &str) {
    ui.label(
        RichText::new(title)
            .font(FontId::proportional(20.0))
            .color(TEXT)
            .strong(),
    );
    ui.add_space(4.0);
    ui.separator();
    ui.add_space(10.0);
}

pub fn metric_line(ui: &mut Ui, label: &str, value: &str) {
    ui.horizontal(|ui| {
        ui.label(RichText::new(label).color(TEXT_MUTED).size(12.0));
        ui.add_space(6.0);
        ui.label(RichText::new(value).color(ACCENT).size(13.0).strong());
    });
}

pub const METRIC_ROW_H: f32 = 28.0;

/// 多行指标贴右缘（纯布局）；固定行高保证间距一致。
pub fn metric_lines_end(ui: &mut Ui, rows: &[(&str, String)]) {
    let w = ui.available_width().max(1.0);
    let old_y = ui.spacing().item_spacing.y;
    ui.spacing_mut().item_spacing.y = 0.0;
    for (label, value) in rows {
        ui.allocate_ui_with_layout(
            Vec2::new(w, METRIC_ROW_H),
            egui::Layout::right_to_left(egui::Align::Center),
            |ui| {
                ui.set_min_width(w);
                ui.set_max_width(w);
                ui.label(RichText::new(value).color(ACCENT).size(13.0).strong());
                ui.add_space(8.0);
                ui.label(RichText::new(*label).color(TEXT_MUTED).size(12.0));
            },
        );
    }
    ui.spacing_mut().item_spacing.y = old_y;
}

pub fn circular_gauge(ui: &mut Ui, load: Option<f32>, diameter: f32, caption: &str) {
    let (rect, _resp) = ui.allocate_exact_size(Vec2::splat(diameter), Sense::hover());
    let painter = ui.painter_at(rect);
    let center = rect.center();
    let radius = diameter * 0.42;
    let stroke_bg = Stroke::new(8.0_f32, Color32::from_rgb(48, 52, 58));
    let stroke_fg = Stroke::new(8.0_f32, ACCENT);

    painter.circle_stroke(center, radius, stroke_bg);

    let pct = load.map(|value| (value / 100.0).clamp(0.0, 1.0)).unwrap_or(0.0);
    let start = -std::f32::consts::FRAC_PI_2;
    let end = start + std::f32::consts::TAU * pct;
    paint_arc(&painter, center, radius, start, end, stroke_fg);

    painter.text(
        center - Vec2::new(0.0, 8.0),
        egui::Align2::CENTER_CENTER,
        load.map(|value| format!("{value:.0}%"))
            .unwrap_or_else(|| "—".into()),
        FontId::proportional(22.0),
        TEXT,
    );
    painter.text(
        center + Vec2::new(0.0, 14.0),
        egui::Align2::CENTER_CENTER,
        caption,
        FontId::proportional(12.0),
        TEXT_DIM,
    );
}

fn paint_arc(
    painter: &egui::Painter,
    center: Pos2,
    radius: f32,
    start: f32,
    end: f32,
    stroke: Stroke,
) {
    if end <= start {
        return;
    }
    let steps = ((end - start).abs() * 40.0).ceil().max(2.0) as i32;
    let mut points = Vec::with_capacity(steps as usize + 1);
    for i in 0..=steps {
        let t = i as f32 / steps as f32;
        let a = start + (end - start) * t;
        points.push(Pos2::new(
            center.x + radius * a.cos(),
            center.y + radius * a.sin(),
        ));
    }
    painter.add(egui::Shape::line(points, stroke));
}

pub fn striped_bar(ui: &mut Ui, fraction: f32, height: f32) {
    let width = ui.available_width().max(40.0);
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, height), Sense::hover());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 2.0, Color32::from_rgb(42, 46, 52));
    painter.rect_stroke(rect, 2.0, Stroke::new(1.0_f32, BORDER), egui::StrokeKind::Outside);

    let fill_w = (rect.width() * fraction.clamp(0.0, 1.0)).max(0.0);
    if fill_w > 0.0 {
        let fill = Rect::from_min_size(rect.min, Vec2::new(fill_w, rect.height()));
        painter.rect_filled(fill, 2.0, ACCENT_DIM);
        // 斜纹
        let mut x = fill.min.x - fill.height();
        while x < fill.max.x {
            let a = Pos2::new(x, fill.max.y);
            let b = Pos2::new(x + fill.height(), fill.min.y);
            painter.line_segment(
                [a, b],
                Stroke::new(3.0_f32, Color32::from_rgba_unmultiplied(0, 220, 210, 55)),
            );
            x += 8.0;
        }
        painter.rect_filled(
            Rect::from_min_max(
                Pos2::new(fill.max.x - 1.0, fill.min.y),
                Pos2::new(fill.max.x.min(rect.max.x), fill.max.y),
            ),
            0.0,
            ACCENT,
        );
    }
}

pub fn card_header(ui: &mut Ui, title: &str, subtitle: &str) {
    ui.horizontal(|ui| {
        ui.label(RichText::new(title).color(ACCENT).size(14.0).strong());
        if !subtitle.is_empty() {
            // 型号靠右
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(RichText::new(subtitle).color(TEXT_MUTED).size(12.0));
            });
        }
    });
    ui.add_space(6.0);
}

pub fn dashed_add_tile(ui: &mut Ui, size: Vec2, label: &str) -> bool {
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    let stroke = Stroke::new(
        1.0_f32,
        if resp.hovered() {
            ACCENT
        } else {
            theme::BORDER
        },
    );
    ui.painter()
        .rect_stroke(rect, 3.0, stroke, egui::StrokeKind::Outside);
    ui.painter().text(
        rect.center() - Vec2::new(0.0, 8.0),
        egui::Align2::CENTER_CENTER,
        "+",
        FontId::proportional(22.0),
        ACCENT,
    );
    ui.painter().text(
        rect.center() + Vec2::new(0.0, 12.0),
        egui::Align2::CENTER_CENTER,
        label,
        FontId::proportional(11.0),
        TEXT_MUTED,
    );
    resp.clicked()
}

pub fn radio_row<T: Copy + PartialEq>(
    ui: &mut Ui,
    current: &mut T,
    value: T,
    label: &str,
) -> bool {
    let selected = *current == value;
    let resp = ui.horizontal(|ui| {
        let (rect, r) = ui.allocate_exact_size(Vec2::splat(14.0), Sense::click());
        ui.painter()
            .circle_stroke(rect.center(), 6.0, Stroke::new(1.2_f32, if selected { ACCENT } else { BORDER }));
        if selected {
            ui.painter()
                .circle_filled(rect.center(), 3.5, ACCENT);
        }
        ui.label(RichText::new(label).color(if selected { TEXT } else { TEXT_DIM }).size(13.0));
        r
    });
    if resp.inner.clicked() {
        *current = value;
        true
    } else {
        false
    }
}

pub fn toggle(ui: &mut Ui, on: &mut bool) -> bool {
    let desired = Vec2::new(42.0, 22.0);
    let (rect, resp) = ui.allocate_exact_size(desired, Sense::click());
    let mut changed = false;
    if resp.clicked() {
        *on = !*on;
        changed = true;
    }
    let bg = if *on { ACCENT } else { Color32::from_rgb(60, 64, 70) };
    ui.painter().rect_filled(rect, 11.0, bg);
    let knob_x = if *on {
        rect.max.x - 11.0
    } else {
        rect.min.x + 11.0
    };
    ui.painter()
        .circle_filled(Pos2::new(knob_x, rect.center().y), 8.0, TEXT);
    changed
}
