use crate::sensor_service::{self, ServiceState};
use crate::settings::{AppSettings, Language, TempUnit};
use crate::theme::{self, TEXT, TEXT_DIM};
use crate::ui::widgets::{page_title, radio_row, toggle};
use egui::{ComboBox, RichText, Ui};

pub fn show_settings(ui: &mut Ui, settings: &mut AppSettings) {
    page_title(ui, "设置");

    let before = serde_json::to_string(settings).unwrap_or_default();

    theme::section_frame().show(ui, |ui| {
        ui.set_min_width(ui.available_width());

        section(ui, "启动设置");
        ui.horizontal(|ui| {
            ui.label(RichText::new("开机 CoolRS 自启动").color(TEXT).size(13.0));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                toggle(ui, &mut settings.autostart);
            });
        });

        ui.add_space(16.0);
        section(ui, "特权服务");
        ui.label(
            RichText::new("CPU 温度要读取处理器寄存器。PawnIO 只对管理员开放，所以由本机特权服务代读。")
                .color(TEXT_DIM)
                .size(12.0),
        );
        ui.add_space(8.0);
        let service = sensor_service::status();
        let pawn = sensor_service::pawnio_ready();
        ui.horizontal(|ui| {
            ui.label(RichText::new("启用 CPU 温度特权服务").color(TEXT).size(13.0));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let mut on = service == ServiceState::Running;
                if toggle(ui, &mut on) {
                    if on {
                        sensor_service::request_install();
                    } else {
                        sensor_service::request_stop();
                    }
                }
            });
        });
        ui.add_space(6.0);
        ui.label(
            RichText::new(format!("服务状态：{}", service_label(service)))
                .color(TEXT_DIM)
                .size(12.0),
        );
        ui.label(
            RichText::new(if pawn {
                "PawnIO：已就绪"
            } else {
                "PawnIO：未安装或版本过低"
            })
            .color(TEXT_DIM)
            .size(12.0),
        );
        ui.add_space(6.0);
        ui.label(
            RichText::new("打开时会弹出管理员确认。PawnIO 已随安装包提供，启用时不用再下载。关闭只停止服务，不会删除服务，也不会卸掉系统里的 PawnIO。退出 CoolRS 时特权服务也会一起停，下次启动再拉起。")
                .color(TEXT_DIM)
                .size(12.0),
        );

        ui.add_space(16.0);
        section(ui, "温度显示");
        radio_row(ui, &mut settings.temp_unit, TempUnit::Celsius, "摄氏度 ℃");
        radio_row(
            ui,
            &mut settings.temp_unit,
            TempUnit::Fahrenheit,
            "华氏度 ℉",
        );

        ui.add_space(16.0);
        section(ui, "语言");
        ui.horizontal(|ui| {
            ui.label(RichText::new("界面语言").color(TEXT_DIM).size(13.0));
            ComboBox::from_id_salt("lang")
                .selected_text(settings.language.label())
                .width(180.0)
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut settings.language, Language::ZhCn, "中文 (简体)");
                    ui.selectable_value(&mut settings.language, Language::EnUs, "English");
                });
        });

        ui.add_space(16.0);
        section(ui, "更新设置");
        ui.label(
            RichText::new(format!("版本: {}", settings.version))
                .color(TEXT_DIM)
                .size(13.0),
        );
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            let _ = ui.button("检查更新");
            if ui.button("项目地址").clicked() {
                ui.ctx()
                    .open_url(egui::OpenUrl::new_tab("https://github.com/long978/CoolRS"));
            }
        });
        ui.add_space(10.0);
        ui.horizontal(|ui| {
            ui.label(RichText::new("自动 CoolRS 更新").color(TEXT).size(13.0));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                toggle(ui, &mut settings.auto_update);
            });
        });
    });

    let after = serde_json::to_string(settings).unwrap_or_default();
    if after != before {
        settings.save();
    }
}

fn section(ui: &mut Ui, title: &str) {
    ui.label(RichText::new(title).color(TEXT).size(14.0).strong());
    ui.add_space(8.0);
}

fn service_label(state: ServiceState) -> &'static str {
    match state {
        ServiceState::Missing => "未安装",
        ServiceState::Stopped => "已安装，未运行",
        ServiceState::Running => "运行中",
    }
}
