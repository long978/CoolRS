use crate::monitor::SystemSnapshot;
use crate::theme::{TEXT, TEXT_DIM};
use egui::{FontId, RichText, Ui};

/// 对齐官方 DeepCool「电脑配置」：标题 + 纵向条目（标签在上、数值在下），无网格卡片。
pub fn show_system_info(ui: &mut Ui, snap: &SystemSnapshot) {
    ui.label(
        RichText::new("电脑配置")
            .font(FontId::proportional(22.0))
            .color(TEXT)
            .strong(),
    );
    ui.add_space(28.0);

    egui::ScrollArea::vertical()
        .auto_shrink([false, false])
        .show(ui, |ui| {
            info_item(ui, "设备名称", &snap.hostname);
            info_item(ui, "系统", &snap.os_name);
            info_item(ui, "CPU", &snap.cpu_brand);
            info_item(ui, "GPU", &snap.gpu.name);
            info_item(ui, "主板", &snap.motherboard);
            info_item(ui, "内存", &snap.memory_module);
            info_item(ui, "存储驱动器", &snap.storage_label);
        });
}

fn info_item(ui: &mut Ui, label: &str, value: &str) {
    ui.label(
        RichText::new(label)
            .font(FontId::proportional(14.0))
            .color(TEXT)
            .strong(),
    );
    ui.add_space(6.0);
    ui.label(
        RichText::new(value)
            .font(FontId::proportional(13.0))
            .color(TEXT_DIM),
    );
    ui.add_space(22.0);
}
