use crate::device::{DeviceStatus, LmDeviceState, RuntimeStatus};
use crate::monitor::Monitor;
use crate::settings::AppSettings;
use crate::theme::{self, BG_APP, SIDEBAR_WIDTH};
use crate::ui::{self, DeviceUiExtras};
use eframe::egui;
use egui::TextureHandle;
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Page {
    Dashboard,
    System,
    Device,
    DeviceDetail,
    Settings,
}

/// 仅 `--ui` 进程：关窗即退。USB/LCD 由 daemon 常驻进程负责。
pub struct CoolRsApp {
    page: Page,
    monitor: Monitor,
    device: LmDeviceState,
    device_status: DeviceStatus,
    device_ui: DeviceUiExtras,
    settings: AppSettings,
    title_icon: Option<TextureHandle>,
    /// 首帧画完后再显示，避免 OpenGL 黑窗闪一下
    revealed: bool,
    last_status_poll: Instant,
}

impl CoolRsApp {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        theme::apply(&cc.egui_ctx);
        configure_fonts(&cc.egui_ctx);

        let title_icon = crate::icon::rgba_square(64).map(|(rgba, w, h)| {
            let image = egui::ColorImage::from_rgba_unmultiplied([w as usize, h as usize], &rgba);
            cc.egui_ctx
                .load_texture("app_title_icon", image, Default::default())
        });

        let runtime = RuntimeStatus::load();
        Self {
            page: Page::Dashboard,
            monitor: Monitor::new(),
            device: LmDeviceState::load(),
            device_status: DeviceStatus {
                connected: runtime.connected,
                last_error: runtime
                    .media_note
                    .or(runtime.last_error)
                    .or_else(|| Some("LCD 由托盘常驻进程驱动".into())),
                frames_sent: runtime.frames_sent,
                push_fps: runtime.push_fps,
            },
            device_ui: DeviceUiExtras::default(),
            settings: AppSettings::load(),
            title_icon,
            revealed: false,
            last_status_poll: Instant::now(),
        }
    }
}

impl eframe::App for CoolRsApp {
    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        // 与主题底色一致，即便露出也不要纯黑
        let c = BG_APP;
        [
            c.r() as f32 / 255.0,
            c.g() as f32 / 255.0,
            c.b() as f32 / 255.0,
            1.0,
        ]
    }

    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.monitor.tick();

        // 从 daemon 写的 status.json 同步连接/帧数/媒体错误
        if self.last_status_poll.elapsed() >= Duration::from_millis(500) {
            self.last_status_poll = Instant::now();
            let runtime = RuntimeStatus::load();
            self.device_status.connected = runtime.connected;
            self.device_status.frames_sent = runtime.frames_sent;
            self.device_status.push_fps = runtime.push_fps;
            self.device_status.last_error = runtime
                .media_note
                .or(runtime.last_error)
                .or_else(|| {
                    if runtime.connected {
                        None
                    } else {
                        Some("等待托盘进程连接设备…".into())
                    }
                });
        }

        let minimized = ctx.input(|i| i.viewport().minimized.unwrap_or(false));
        if minimized {
            ctx.request_repaint_after(Duration::from_secs(5));
        } else {
            ctx.request_repaint_after(Duration::from_millis(500));
        }

        ui::show_title_bar(ctx, self.title_icon.as_ref());

        egui::SidePanel::left("nav_rail")
            .exact_width(SIDEBAR_WIDTH)
            .resizable(false)
            .show_separator_line(false)
            .frame(egui::Frame::NONE.fill(BG_APP))
            .show(ctx, |ui| {
                ui::show_sidebar(ui, &mut self.page);
            });

        egui::CentralPanel::default()
            .frame(egui::Frame::NONE.fill(BG_APP).inner_margin(egui::Margin::same(16)))
            .show(ctx, |ui| {
                let snap = self.monitor.snapshot();
                match self.page {
                    Page::Dashboard => {
                        if ui::show_dashboard(ui, snap, self.settings.temp_unit) {
                            self.page = Page::Settings;
                        }
                    }
                    Page::System => {
                        ui::show_system_info(ui, snap);
                    }
                    Page::Device => {
                        match ui::show_device_list(
                            ui,
                            &self.device,
                            snap,
                            self.settings.temp_unit,
                            &self.device_status,
                        ) {
                            ui::DeviceListAction::OpenDevice => self.page = Page::DeviceDetail,
                            ui::DeviceListAction::OpenSettings => self.page = Page::Settings,
                            ui::DeviceListAction::None => {}
                        }
                    }
                    Page::DeviceDetail => {
                        match ui::show_device(
                            ui,
                            &mut self.device,
                            snap,
                            self.settings.temp_unit,
                            &self.device_status,
                            &mut self.device_ui,
                        ) {
                            ui::DeviceDetailAction::Back => self.page = Page::Device,
                            ui::DeviceDetailAction::OpenSettings => self.page = Page::Settings,
                            ui::DeviceDetailAction::Stay => {}
                        }
                    }
                    Page::Settings => {
                        ui::show_settings(ui, &mut self.settings);
                    }
                }
            });

        // 内容画完再显示窗口，避免启动瞬间黑块
        if !self.revealed {
            self.revealed = true;
            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
            ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
            ctx.request_repaint();
        }
    }
}

pub fn run_ui() -> eframe::Result<()> {
    let mut viewport = egui::ViewportBuilder::default()
        .with_inner_size([1180.0, 760.0])
        .with_min_inner_size([960.0, 640.0])
        .with_title("CoolRS")
        .with_decorations(false)
        .with_visible(false)
        .with_taskbar(true);
    if let Some((rgba, w, h)) = crate::icon::rgba_square(256) {
        viewport = viewport.with_icon(std::sync::Arc::new(egui::IconData {
            rgba,
            width: w,
            height: h,
        }));
    }

    let options = eframe::NativeOptions {
        viewport,
        ..Default::default()
    };

    eframe::run_native(
        "CoolRS",
        options,
        Box::new(|cc| Ok(Box::new(CoolRsApp::new(cc)))),
    )
}

fn configure_fonts(ctx: &egui::Context) {
    let mut fonts = egui::FontDefinitions::default();

    #[cfg(windows)]
    {
        let candidates = [
            r"C:\Windows\Fonts\simhei.ttf",
            r"C:\Windows\Fonts\simsun.ttc",
            r"C:\Windows\Fonts\msyh.ttc",
            r"C:\Windows\Fonts\segoeui.ttf",
        ];
        for path in candidates {
            if let Ok(bytes) = std::fs::read(path) {
                fonts.font_data.insert(
                    "cjk".into(),
                    std::sync::Arc::new(egui::FontData::from_owned(bytes)),
                );
                fonts
                    .families
                    .entry(egui::FontFamily::Proportional)
                    .or_default()
                    .insert(0, "cjk".into());
                fonts
                    .families
                    .entry(egui::FontFamily::Monospace)
                    .or_default()
                    .push("cjk".into());
                break;
            }
        }
    }

    ctx.set_fonts(fonts);
}
