use crate::app::Page;
use crate::theme::{ACCENT, BG_SIDEBAR, BORDER, SIDEBAR_WIDTH, TEXT_DIM};
use egui::{Color32, Pos2, Sense, Stroke, Ui, Vec2};

pub fn show_sidebar(ui: &mut Ui, page: &mut Page) {
    ui.with_layout(egui::Layout::top_down(egui::Align::Center), |ui| {
        egui::Frame::NONE
            .fill(BG_SIDEBAR)
            .stroke(Stroke::new(1.0_f32, BORDER))
            .inner_margin(egui::Margin::ZERO)
            .show(ui, |ui| {
                ui.set_width(SIDEBAR_WIDTH);
                ui.set_min_height(ui.available_height());
                ui.set_max_width(SIDEBAR_WIDTH);

                ui.with_layout(egui::Layout::top_down(egui::Align::Center), |ui| {
                    ui.add_space(12.0);
                    nav_icon(ui, page, Page::Dashboard, NavGlyph::Gauge, "仪表盘");
                    nav_icon(ui, page, Page::System, NavGlyph::Monitor, "电脑配置");
                    nav_icon(ui, page, Page::Device, NavGlyph::Device, "设备");

                    ui.with_layout(egui::Layout::bottom_up(egui::Align::Center), |ui| {
                        ui.add_space(12.0);
                        nav_icon(ui, page, Page::Settings, NavGlyph::Gear, "设置");
                        ui.allocate_space(ui.available_size());
                    });
                });
            });
    });
}

#[derive(Clone, Copy)]
enum NavGlyph {
    Gauge,
    Monitor,
    Device,
    Gear,
}

fn nav_icon(ui: &mut Ui, page: &mut Page, target: Page, glyph: NavGlyph, tip: &str) {
    let selected = *page == target
        || (target == Page::Device && *page == Page::DeviceDetail);
    let size = Vec2::new(SIDEBAR_WIDTH, 48.0);
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());

    if selected {
        ui.painter().rect_filled(
            egui::Rect::from_min_size(
                egui::pos2(rect.min.x, rect.min.y + 10.0),
                Vec2::new(3.0, rect.height() - 20.0),
            ),
            0.0,
            ACCENT,
        );
        ui.painter().rect_filled(
            rect.shrink2(Vec2::new(6.0, 6.0)),
            3.0,
            Color32::from_rgba_unmultiplied(0, 180, 175, 28),
        );
    } else if resp.hovered() {
        ui.painter().rect_filled(
            rect.shrink2(Vec2::new(6.0, 6.0)),
            3.0,
            Color32::from_rgb(36, 40, 44),
        );
    }

    let color = if selected { ACCENT } else { TEXT_DIM };
    paint_glyph(ui, rect.center(), glyph, color);

    if resp.clicked() {
        *page = target;
    }
    resp.on_hover_text(tip);
}

fn paint_glyph(ui: &mut Ui, center: Pos2, glyph: NavGlyph, color: Color32) {
    let stroke = Stroke::new(1.6_f32, color);
    let p = ui.painter();

    match glyph {
        // 仪表盘：半圆表盘 + 指针
        NavGlyph::Gauge => {
            let r = 9.0;
            let steps = 16;
            let mut pts = Vec::with_capacity(steps + 1);
            for i in 0..=steps {
                let t = i as f32 / steps as f32;
                let a = std::f32::consts::PI * (1.0 + t); // π → 2π
                pts.push(Pos2::new(
                    center.x + r * a.cos(),
                    center.y + r * a.sin() + 2.0,
                ));
            }
            p.add(egui::Shape::line(pts, stroke));
            // 指针
            p.line_segment(
                [
                    center + Vec2::new(0.0, 2.0),
                    center + Vec2::new(6.0, -4.0),
                ],
                stroke,
            );
            p.circle_filled(center + Vec2::new(0.0, 2.0), 1.8, color);
        }
        // 电脑配置：显示器
        NavGlyph::Monitor => {
            let screen = egui::Rect::from_center_size(center - Vec2::new(0.0, 1.0), Vec2::new(18.0, 12.0));
            p.rect_stroke(screen, 1.5, stroke, egui::StrokeKind::Outside);
            // 底座
            p.line_segment(
                [
                    Pos2::new(center.x, screen.max.y),
                    Pos2::new(center.x, screen.max.y + 3.0),
                ],
                stroke,
            );
            p.line_segment(
                [
                    Pos2::new(center.x - 5.0, screen.max.y + 4.0),
                    Pos2::new(center.x + 5.0, screen.max.y + 4.0),
                ],
                stroke,
            );
        }
        // 设备：两块竖条模块
        NavGlyph::Device => {
            let left = egui::Rect::from_center_size(
                center - Vec2::new(5.0, 0.0),
                Vec2::new(7.0, 16.0),
            );
            let right = egui::Rect::from_center_size(
                center + Vec2::new(5.0, 0.0),
                Vec2::new(7.0, 16.0),
            );
            p.rect_stroke(left, 1.5, stroke, egui::StrokeKind::Outside);
            p.rect_stroke(right, 1.5, stroke, egui::StrokeKind::Outside);
            // 中间小横线装饰
            for dy in [-4.0_f32, 0.0, 4.0] {
                p.line_segment(
                    [
                        Pos2::new(left.min.x + 2.0, center.y + dy),
                        Pos2::new(left.max.x - 2.0, center.y + dy),
                    ],
                    Stroke::new(1.2_f32, color),
                );
            }
        }
        // 设置：齿轮（简化）
        NavGlyph::Gear => {
            let r_outer = 8.0;
            let r_inner = 3.2;
            let teeth = 8;
            for i in 0..teeth {
                let a = (i as f32 / teeth as f32) * std::f32::consts::TAU;
                let a2 = a + std::f32::consts::TAU / (teeth as f32 * 2.0);
                let outer = Pos2::new(center.x + r_outer * a.cos(), center.y + r_outer * a.sin());
                let mid = Pos2::new(
                    center.x + (r_outer - 2.5) * a2.cos(),
                    center.y + (r_outer - 2.5) * a2.sin(),
                );
                p.line_segment([outer, mid], stroke);
            }
            p.circle_stroke(center, r_outer - 2.0, stroke);
            p.circle_stroke(center, r_inner, stroke);
        }
    }
}
