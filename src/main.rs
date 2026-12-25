// 始终无控制台，避免托盘拉起 UI 时闪黑窗（调试可临时注释）
#![windows_subsystem = "windows"]

mod app;
mod daemon;
mod device;
mod icon;
mod monitor;
mod paths;
mod sensor_service;
mod settings;
mod theme;
mod tray;
mod ui;

fn main() {
    // --ui：重界面进程（egui/OpenGL，关窗即退）
    // 默认：轻量 daemon（托盘+USB，常驻）
    if std::env::args().any(|a| a == "--sensor-service") {
        sensor_service::run_service();
        return;
    }
    if std::env::args().any(|a| a == "--install-sensor-service") {
        sensor_service::install();
        return;
    }
    if std::env::args().any(|a| a == "--stop-sensor-service") {
        sensor_service::stop();
        return;
    }
    if std::env::args().any(|a| a == "--ui") {
        if let Err(e) = app::run_ui() {
            eprintln!("UI 启动失败: {e}");
            std::process::exit(1);
        }
    } else {
        daemon::run();
    }
}
