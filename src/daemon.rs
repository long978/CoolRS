//! 轻量常驻进程：托盘 + 监控 + USB，不加载 egui/OpenGL。
//! 「显示界面」/双击托盘拉起 `--ui`；关掉 UI 后只剩本进程。

use crate::device::{DeviceWorker, LmDeviceState};
use crate::monitor::Monitor;
use crate::settings::AppSettings;
use crate::tray::{self, AppTray};
use parking_lot::RwLock;
use std::net::TcpListener;
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

/// 用本机端口占坑实现单例（无需 Win32 API）。
const SINGLETON_ADDR: &str = "127.0.0.1:39271";

pub fn run() -> ! {
    tray::set_notification_id();

    let _listener = match TcpListener::bind(SINGLETON_ADDR) {
        Ok(l) => l,
        Err(_) => {
            let _ = spawn_ui();
            std::process::exit(0);
        }
    };

    crate::sensor_service::follow_app_start();

    let settings = AppSettings::load();
    let mut monitor = Monitor::new();
    let shared_snap = Arc::new(RwLock::new(monitor.snapshot().clone()));
    let device_state = Arc::new(RwLock::new(LmDeviceState::load()));
    let temp_unit = Arc::new(RwLock::new(settings.temp_unit));

    let mut worker = DeviceWorker::start(
        Arc::clone(&device_state),
        Arc::clone(&shared_snap),
        Arc::clone(&temp_unit),
    );

    let tray = match AppTray::new() {
        Some(t) => t,
        None => {
            eprintln!("创建系统托盘失败");
            crate::sensor_service::follow_app_stop();
            std::process::exit(1);
        }
    };

    // 开机/默认启动只留托盘；双击托盘或再次运行 exe 再拉 UI
    let mut ui_child: Option<Child> = None;
    let mut last_tick = Instant::now();
    let mut announced = started_from_autostart();

    loop {
        // 必须泵消息，右键菜单才出得来
        tray::pump_native_messages();

        if !announced {
            tray.notify_started();
            announced = true;
        }

        if last_tick.elapsed() >= Duration::from_millis(250) {
            last_tick = Instant::now();
            monitor.tick();
            *shared_snap.write() = monitor.snapshot().clone();
            *temp_unit.write() = settings.temp_unit;
            device_state.write().connected = worker.status.read().connected;

            if let Some(child) = ui_child.as_mut() {
                if let Ok(Some(_)) = child.try_wait() {
                    ui_child = None;
                }
            }
        }

        if tray.take_show() && ui_child.is_none() {
            ui_child = spawn_ui().ok();
        }

        if tray.take_quit() {
            // 先卸托盘，再杀 UI / 停 worker，避免「已退出但图标还在、右键失灵」
            tray.hide();
            if let Some(mut child) = ui_child.take() {
                let _ = child.kill();
                let _ = child.wait();
            }
            worker.request_stop();
            // 短等清理；不要无限 join
            worker.shutdown();
            crate::sensor_service::follow_app_stop();
            std::process::exit(0);
        }

        thread::sleep(Duration::from_millis(16));
    }
}

fn started_from_autostart() -> bool {
    std::env::args().any(|arg| arg == "--autostart")
}

fn spawn_ui() -> std::io::Result<Child> {
    let exe = std::env::current_exe()?;
    let mut cmd = Command::new(exe);
    cmd.arg("--ui")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());

    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // 脱离控制台；黑闪主要靠 UI 侧 with_visible(false) 消除
        const DETACHED_PROCESS: u32 = 0x0000_0008;
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
        cmd.creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP);
    }

    cmd.spawn()
}
