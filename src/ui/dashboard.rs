use crate::monitor::SystemSnapshot;
use crate::settings::{format_mhz, format_vram, format_watts, TempUnit};
use crate::theme;
use crate::ui::widgets::{
    card_header, circular_gauge, cpu_temp_service_hint, metric_line, metric_lines_end, striped_bar,
    METRIC_ROW_H,
};
use egui::{RichText, Ui, Vec2};

const GAP: f32 = 12.0;
const TOP_CARD_H: f32 = 210.0;
const BOTTOM_CARD_H: f32 = 168.0;

/// 返回 true 表示用户点了去设置开启特权服务。
pub fn show_dashboard(ui: &mut Ui, snap: &SystemSnapshot, temp_unit: TempUnit) -> bool {
    let mut open_settings = false;
    egui::ScrollArea::vertical()
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            if cpu_temp_service_hint(ui, snap.cpu_temp_c) {
                open_settings = true;
            }

            // —— 顶行：两卡等分，末卡吃满剩余宽度（右缘对齐） ——
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 0.0;
                let row_w = ui.available_width();
                let card_w = ((row_w - GAP) / 2.0).max(200.0);

                equal_card(ui, Vec2::new(card_w, TOP_CARD_H), |ui| {
                    card_header(ui, "CPU", &snap.cpu_brand);
                    gauge_row(
                        ui,
                        Some(snap.cpu_load),
                        &[
                            ("频率", format!("{} MHz", snap.cpu_freq_mhz)),
                            ("温度", temp_unit.format_opt(snap.cpu_temp_c)),
                            ("功耗", format_watts(snap.cpu_power_w)),
                        ],
                    );
                });

                ui.add_space(GAP);

                let rem = ui.available_width();
                equal_card(ui, Vec2::new(rem, TOP_CARD_H), |ui| {
                    card_header(ui, "GPU", &snap.gpu.name);
                    gauge_row(
                        ui,
                        snap.gpu.load,
                        &[
                            ("频率", format_mhz(snap.gpu.frequency_mhz)),
                            ("温度", temp_unit.format_opt(snap.gpu.temperature_c)),
                            (
                                "显存",
                                format_vram(snap.gpu.vram_used_gb, snap.gpu.vram_total_gb),
                            ),
                        ],
                    );
                });
            });

            ui.add_space(GAP);

            // —— 底行：三卡等分，末卡（网络）吃满剩余，右缘与 GPU 对齐 ——
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 0.0;
                let row_w = ui.available_width();
                let card_w = ((row_w - GAP * 2.0) / 3.0).max(160.0);

                equal_card(ui, Vec2::new(card_w, BOTTOM_CARD_H), |ui| {
                    card_header(ui, "内存", "");
                    let frac = if snap.mem_total_gb > 0.0 {
                        snap.mem_used_gb / snap.mem_total_gb
                    } else {
                        0.0
                    };
                    ui.label(
                        RichText::new(format!(
                            "{:.0} / {:.0} GB    {:.0}%",
                            snap.mem_used_gb,
                            snap.mem_total_gb,
                            frac * 100.0
                        ))
                        .color(theme::TEXT)
                        .size(13.0),
                    );
                    ui.add_space(10.0);
                    striped_bar(ui, frac, 20.0);
                    ui.add_space(14.0);
                    metric_line(ui, "速度", &format!("{} MHz", snap.mem_speed_mhz));
                    ui.add_space(4.0);
                    metric_line(
                        ui,
                        "占用",
                        &format!("{:.0}/{:.0} GB", snap.mem_used_gb, snap.mem_total_gb),
                    );
                });

                ui.add_space(GAP);

                equal_card(ui, Vec2::new(card_w, BOTTOM_CARD_H), |ui| {
                    card_header(ui, "存储", "");
                    let rw = snap.disks.first();
                    ui.horizontal(|ui| {
                        let (up, down) = rw
                            .map(|d| (d.write_mb_s, d.read_mb_s))
                            .unwrap_or((0.0, 0.0));
                        ui.label(
                            RichText::new(format!("↑ {:.1} MB/s", up))
                                .color(theme::TEXT_DIM)
                                .size(12.0),
                        );
                        ui.add_space(12.0);
                        ui.label(
                            RichText::new(format!("↓ {:.1} MB/s", down))
                                .color(theme::TEXT_DIM)
                                .size(12.0),
                        );
                    });
                    ui.add_space(8.0);
                    let name = if snap.storage_label.is_empty() || snap.storage_label == "—" {
                        "Disk 1"
                    } else {
                        snap.storage_label.as_str()
                    };
                    ui.label(
                        RichText::new(name)
                            .color(theme::TEXT)
                            .size(13.0)
                            .strong(),
                    );
                    let total = snap.storage_total_gb;
                    let used = snap.storage_used_gb;
                    let frac = if total > 0.0 { used / total } else { 0.0 };
                    ui.add_space(8.0);
                    striped_bar(ui, frac, 18.0);
                    ui.add_space(8.0);
                    ui.label(
                        RichText::new(format!(
                            "{:.0} / {:.0} GB    {:.0}%",
                            used,
                            total,
                            frac * 100.0
                        ))
                        .color(theme::TEXT_MUTED)
                        .size(12.0),
                    );
                });

                ui.add_space(GAP);

                let rem = ui.available_width();
                equal_card(ui, Vec2::new(rem, BOTTOM_CARD_H), |ui| {
                    card_header(ui, "网络", "");
                    ui.add_space(18.0);
                    metric_line(ui, "上传", &format_speed(snap.net.upload_kb_s));
                    ui.add_space(14.0);
                    metric_line(ui, "下载", &format_speed(snap.net.download_kb_s));
                });
            });
        });
    open_settings
}

/// 圆环靠左；右侧整列贴右缘，三行等高间距。
fn gauge_row(ui: &mut Ui, load: Option<f32>, rows: &[(&str, String)]) {
    const GAUGE: f32 = 128.0;
    let row_w = ui.available_width();
    ui.allocate_ui_with_layout(
        Vec2::new(row_w, GAUGE),
        egui::Layout::left_to_right(egui::Align::Center),
        |ui| {
            ui.set_min_width(row_w);
            circular_gauge(ui, load, GAUGE, "Load");
            let rem = ui.available_width().max(0.0);
            let block_h = METRIC_ROW_H * rows.len() as f32;
            ui.allocate_ui_with_layout(
                Vec2::new(rem, GAUGE),
                egui::Layout::top_down(egui::Align::Max),
                |ui| {
                    ui.set_min_width(rem);
                    ui.set_max_width(rem);
                    ui.add_space(((GAUGE - block_h) * 0.5).max(0.0));
                    metric_lines_end(ui, rows);
                },
            );
        },
    );
}

fn equal_card(ui: &mut Ui, size: Vec2, add_contents: impl FnOnce(&mut Ui)) {
    let size = Vec2::new(size.x.max(0.0), size.y);
    ui.allocate_ui_with_layout(size, egui::Layout::top_down(egui::Align::Min), |ui| {
        ui.set_min_size(size);
        ui.set_max_size(size);
        theme::card_frame().show(ui, |ui| {
            ui.set_min_size(ui.available_size());
            add_contents(ui);
        });
    });
}

fn format_speed(kb_s: f32) -> String {
    if kb_s >= 1024.0 {
        format!("{:.1} MB/s", kb_s / 1024.0)
    } else {
        format!("{:.0} KB/s", kb_s)
    }
}
