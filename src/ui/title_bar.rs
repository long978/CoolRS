//! 无系统装饰时的自定义标题栏：图标、标题、最小化/最大化/关闭。

use crate::theme::{BG_PANEL, BORDER, TEXT, TEXT_DIM};
use egui::{
    Color32, CursorIcon, Id, Pos2, Rect, ResizeDirection, RichText, Sense, Stroke, TextureHandle,
    Ui, Vec2, ViewportCommand,
};

pub const TITLE_BAR_HEIGHT: f32 = 36.0;
const BTN_WIDTH: f32 = 46.0;
const RESIZE_GRIP: f32 = 5.0;

pub fn show_title_bar(ctx: &egui::Context, icon: Option<&TextureHandle>) {
    egui::TopBottomPanel::top("title_bar")
        .exact_height(TITLE_BAR_HEIGHT)
        .resizable(false)
        .show_separator_line(false)
        .frame(egui::Frame::NONE.fill(BG_PANEL))
        .show(ctx, |ui| {
            paint_title_bar(ui, icon);
        });

    paint_window_border(ctx);
    handle_resize_edges(ctx);
}

fn paint_title_bar(ui: &mut Ui, icon: Option<&TextureHandle>) {
    let full = ui.max_rect();
    ui.painter().hline(
        full.x_range(),
        full.max.y - 0.5,
        Stroke::new(1.0_f32, BORDER),
    );

    let close_rect = Rect::from_min_size(
        Pos2::new(full.max.x - BTN_WIDTH, full.min.y),
        Vec2::new(BTN_WIDTH, TITLE_BAR_HEIGHT),
    );
    let max_rect = Rect::from_min_size(
        Pos2::new(close_rect.min.x - BTN_WIDTH, full.min.y),
        Vec2::new(BTN_WIDTH, TITLE_BAR_HEIGHT),
    );
    let min_rect = Rect::from_min_size(
        Pos2::new(max_rect.min.x - BTN_WIDTH, full.min.y),
        Vec2::new(BTN_WIDTH, TITLE_BAR_HEIGHT),
    );
    let drag_rect = Rect::from_min_max(full.min, Pos2::new(min_rect.min.x, full.max.y));

    // 图标 + 标题（落在拖拽区）
    ui.scope_builder(egui::UiBuilder::new().max_rect(drag_rect), |ui| {
        ui.horizontal_centered(|ui| {
            ui.add_space(10.0);
            if let Some(tex) = icon {
                ui.add(
                    egui::Image::new(tex)
                        .fit_to_exact_size(Vec2::splat(18.0))
                        .corner_radius(3.0),
                );
                ui.add_space(6.0);
            }
            ui.label(RichText::new("CoolRS").color(TEXT).size(13.0).strong());
        });
    });

    let maximized = ui
        .ctx()
        .input(|i| i.viewport().maximized.unwrap_or(false));

    window_btn(ui, min_rect, WindowBtn::Minimize, false);
    window_btn(ui, max_rect, WindowBtn::Maximize { restored: maximized }, false);
    window_btn(ui, close_rect, WindowBtn::Close, true);

    let drag = ui.interact(drag_rect, Id::new("title_bar_drag"), Sense::click_and_drag());
    if drag.double_clicked() {
        ui.ctx()
            .send_viewport_cmd(ViewportCommand::Maximized(!maximized));
    } else if drag.drag_started_by(egui::PointerButton::Primary) {
        ui.ctx().send_viewport_cmd(ViewportCommand::StartDrag);
    }
}

#[derive(Clone, Copy)]
enum WindowBtn {
    Minimize,
    Maximize { restored: bool },
    Close,
}

fn window_btn(ui: &mut Ui, rect: Rect, kind: WindowBtn, is_close: bool) {
    let resp = ui.interact(rect, ui.id().with(match kind {
        WindowBtn::Minimize => "min",
        WindowBtn::Maximize { .. } => "max",
        WindowBtn::Close => "close",
    }), Sense::click());

    let hovered = resp.hovered();
    if hovered {
        let fill = if is_close {
            Color32::from_rgb(196, 43, 28)
        } else {
            Color32::from_rgb(48, 52, 58)
        };
        ui.painter().rect_filled(rect, 0.0, fill);
    }

    let color = if is_close && hovered {
        Color32::WHITE
    } else if hovered {
        TEXT
    } else {
        TEXT_DIM
    };
    paint_btn_glyph(ui, rect.center(), kind, color);

    if resp.clicked() {
        match kind {
            WindowBtn::Minimize => {
                ui.ctx().send_viewport_cmd(ViewportCommand::Minimized(true));
            }
            WindowBtn::Maximize { restored } => {
                ui.ctx()
                    .send_viewport_cmd(ViewportCommand::Maximized(!restored));
            }
            WindowBtn::Close => {
                ui.ctx().send_viewport_cmd(ViewportCommand::Close);
            }
        }
    }
}

fn paint_btn_glyph(ui: &mut Ui, c: Pos2, kind: WindowBtn, color: Color32) {
    let stroke = Stroke::new(1.2_f32, color);
    let p = ui.painter();
    match kind {
        WindowBtn::Minimize => {
            p.line_segment(
                [Pos2::new(c.x - 5.0, c.y), Pos2::new(c.x + 5.0, c.y)],
                stroke,
            );
        }
        WindowBtn::Maximize { restored: false } => {
            let r = Rect::from_center_size(c, Vec2::splat(10.0));
            p.rect_stroke(r, 0.0, stroke, egui::StrokeKind::Outside);
        }
        WindowBtn::Maximize { restored: true } => {
            // 还原：两层错开方框
            let back = Rect::from_min_size(Pos2::new(c.x - 3.0, c.y - 5.0), Vec2::splat(8.0));
            let front = Rect::from_min_size(Pos2::new(c.x - 5.0, c.y - 3.0), Vec2::splat(8.0));
            p.rect_stroke(back, 0.0, stroke, egui::StrokeKind::Outside);
            p.rect_filled(front, 0.0, BG_PANEL);
            p.rect_stroke(front, 0.0, stroke, egui::StrokeKind::Outside);
        }
        WindowBtn::Close => {
            let s = 5.0;
            p.line_segment(
                [Pos2::new(c.x - s, c.y - s), Pos2::new(c.x + s, c.y + s)],
                stroke,
            );
            p.line_segment(
                [Pos2::new(c.x + s, c.y - s), Pos2::new(c.x - s, c.y + s)],
                stroke,
            );
        }
    }
}

fn paint_window_border(ctx: &egui::Context) {
    let maximized = ctx.input(|i| i.viewport().maximized.unwrap_or(false));
    if maximized {
        return;
    }
    let rect = ctx.screen_rect();
    let painter = ctx.layer_painter(egui::LayerId::new(
        egui::Order::Foreground,
        Id::new("window_border"),
    ));
    painter.rect_stroke(
        rect,
        0.0,
        Stroke::new(1.0_f32, BORDER),
        egui::StrokeKind::Inside,
    );
}

fn handle_resize_edges(ctx: &egui::Context) {
    let maximized = ctx.input(|i| i.viewport().maximized.unwrap_or(false));
    if maximized {
        return;
    }

    let Some(pos) = ctx.input(|i| i.pointer.hover_pos()) else {
        return;
    };
    let rect = ctx.screen_rect();
    let g = RESIZE_GRIP;

    let on_n = pos.y <= rect.min.y + g;
    let on_s = pos.y >= rect.max.y - g;
    let on_w = pos.x <= rect.min.x + g;
    let on_e = pos.x >= rect.max.x - g;

    let hit = match (on_n, on_s, on_w, on_e) {
        (true, _, true, _) => Some((ResizeDirection::NorthWest, CursorIcon::ResizeNwSe)),
        (true, _, _, true) => Some((ResizeDirection::NorthEast, CursorIcon::ResizeNeSw)),
        (_, true, true, _) => Some((ResizeDirection::SouthWest, CursorIcon::ResizeNeSw)),
        (_, true, _, true) => Some((ResizeDirection::SouthEast, CursorIcon::ResizeNwSe)),
        (true, _, _, _) => Some((ResizeDirection::North, CursorIcon::ResizeNorth)),
        (_, true, _, _) => Some((ResizeDirection::South, CursorIcon::ResizeSouth)),
        (_, _, true, _) => Some((ResizeDirection::West, CursorIcon::ResizeWest)),
        (_, _, _, true) => Some((ResizeDirection::East, CursorIcon::ResizeEast)),
        _ => None,
    };

    let Some((dir, cursor)) = hit else {
        return;
    };
    ctx.set_cursor_icon(cursor);

    let pressed = ctx.input(|i| i.pointer.primary_pressed());
    if pressed {
        ctx.send_viewport_cmd(ViewportCommand::BeginResize(dir));
    }
}
