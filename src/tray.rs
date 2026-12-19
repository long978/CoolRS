//! 系统托盘（不依赖 egui，供轻量 daemon 使用）。
//! Windows 下必须配合消息泵，右键菜单才会弹出。

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use tray_icon::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, MouseButton, TrayIcon, TrayIconBuilder, TrayIconEvent};

pub struct AppTray {
    _tray: TrayIcon,
    show_flag: Arc<AtomicBool>,
    quit_flag: Arc<AtomicBool>,
}

impl AppTray {
    pub fn new() -> Option<Self> {
        let show_flag = Arc::new(AtomicBool::new(false));
        let quit_flag = Arc::new(AtomicBool::new(false));

        let show_item = MenuItem::new("显示界面", true, None);
        let quit_item = MenuItem::new("退出", true, None);
        let show_id = show_item.id().clone();
        let quit_id = quit_item.id().clone();

        let menu = Menu::new();
        menu.append(&show_item).ok()?;
        menu.append(&PredefinedMenuItem::separator()).ok()?;
        menu.append(&quit_item).ok()?;

        let icon = make_tray_icon()?;
        let tray = TrayIconBuilder::new()
            .with_menu(Box::new(menu))
            .with_tooltip("CoolRS")
            .with_icon(icon)
            .with_menu_on_left_click(false)
            .build()
            .ok()?;

        let show_m = Arc::clone(&show_flag);
        let quit_m = Arc::clone(&quit_flag);
        MenuEvent::set_event_handler(Some(move |event: MenuEvent| {
            if event.id == show_id {
                show_m.store(true, Ordering::SeqCst);
            } else if event.id == quit_id {
                quit_m.store(true, Ordering::SeqCst);
            }
        }));

        // 双击托盘打开 UI（右键留给系统菜单）
        let show_t = Arc::clone(&show_flag);
        TrayIconEvent::set_event_handler(Some(move |event: TrayIconEvent| {
            if matches!(
                event,
                TrayIconEvent::DoubleClick {
                    button: MouseButton::Left,
                    ..
                }
            ) {
                show_t.store(true, Ordering::SeqCst);
            }
        }));

        Some(Self {
            _tray: tray,
            show_flag,
            quit_flag,
        })
    }

    pub fn take_show(&self) -> bool {
        self.show_flag.swap(false, Ordering::SeqCst)
    }

    pub fn take_quit(&self) -> bool {
        self.quit_flag.swap(false, Ordering::SeqCst)
    }

    /// 退出前立刻隐藏，避免进程卡住时托盘残留「幽灵图标」。
    pub fn hide(&self) {
        let _ = self._tray.set_visible(false);
    }
}

/// Windows：排空本线程消息队列，否则 tray-icon 右键菜单不会出现。
pub fn pump_native_messages() {
    #[cfg(windows)]
    {
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            DispatchMessageW, PeekMessageW, TranslateMessage, MSG, PM_REMOVE,
        };
        unsafe {
            let mut msg = std::mem::zeroed::<MSG>();
            while PeekMessageW(&mut msg, std::ptr::null_mut(), 0, 0, PM_REMOVE) != 0 {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
    }
}

fn make_tray_icon() -> Option<Icon> {
    // Windows 托盘常用 32；略大一点在高 DPI 下更清晰
    let (rgba, w, h) = crate::icon::rgba_square(64)?;
    Icon::from_rgba(rgba, w, h).ok()
}
