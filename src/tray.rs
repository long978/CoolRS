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

    /// 手动启动时提示程序已在托盘运行。开机自启不要调用。
    pub fn notify_started(&self) {
        #[cfg(windows)]
        show_started_balloon();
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

/// 让托盘气球在通知中心里显示为 CoolRS。
pub fn set_notification_id() {
    #[cfg(windows)]
    {
        use windows_sys::Win32::UI::Shell::SetCurrentProcessExplicitAppUserModelID;
        let id = wide("CoolRS");
        unsafe {
            let _ = SetCurrentProcessExplicitAppUserModelID(id.as_ptr());
        }
    }
}

#[cfg(windows)]
fn show_started_balloon() {
    use windows_sys::Win32::Foundation::{BOOL, HWND, LPARAM, TRUE};
    use windows_sys::Win32::System::Threading::GetCurrentProcessId;
    use windows_sys::Win32::UI::Shell::{
        Shell_NotifyIconW, NIF_INFO, NIIF_LARGE_ICON, NIIF_NOSOUND, NIIF_USER, NIM_MODIFY,
        NOTIFYICONDATAW,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GetClassNameW, GetWindowThreadProcessId,
    };

    struct FindTray {
        pid: u32,
        hwnd: HWND,
    }

    unsafe extern "system" fn find_tray(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let state = &mut *(lparam as *mut FindTray);
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, &mut pid);
        if pid != state.pid {
            return TRUE;
        }
        let mut class = [0u16; 64];
        let len = GetClassNameW(hwnd, class.as_mut_ptr(), class.len() as i32);
        if len > 0 && String::from_utf16_lossy(&class[..len as usize]) == "tray_icon_app" {
            state.hwnd = hwnd;
            return 0;
        }
        TRUE
    }

    let mut found = FindTray {
        pid: unsafe { GetCurrentProcessId() },
        hwnd: std::ptr::null_mut(),
    };
    unsafe {
        EnumWindows(Some(find_tray), &mut found as *mut FindTray as LPARAM);
    }
    if found.hwnd.is_null() {
        return;
    }

    let balloon_icon = load_balloon_icon();
    let mut nid = NOTIFYICONDATAW {
        cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: found.hwnd,
        uFlags: NIF_INFO,
        dwInfoFlags: if balloon_icon.is_null() {
            NIIF_NOSOUND
        } else {
            NIIF_USER | NIIF_LARGE_ICON | NIIF_NOSOUND
        },
        hBalloonIcon: balloon_icon,
        ..unsafe { std::mem::zeroed() }
    };
    copy_wide(&mut nid.szInfoTitle, "CoolRS");
    copy_wide(
        &mut nid.szInfo,
        "已在系统托盘运行。双击图标，或右键选择「显示界面」。",
    );
    // tray-icon 不暴露图标 ID，按本窗口逐个尝试。
    for id in 1..16 {
        nid.uID = id;
        if unsafe { Shell_NotifyIconW(NIM_MODIFY, &nid) } != 0 {
            break;
        }
    }
}

#[cfg(windows)]
fn load_balloon_icon() -> windows_sys::Win32::UI::WindowsAndMessaging::HICON {
    use windows_sys::Win32::UI::Shell::ExtractIconW;

    if let Ok(exe) = std::env::current_exe() {
        let path = wide(&exe.to_string_lossy());
        let icon = unsafe { ExtractIconW(std::ptr::null_mut(), path.as_ptr(), 0) };
        // 返回 1 表示文件里没有图标。
        if !icon.is_null() && icon as usize > 1 {
            return icon;
        }
    }
    icon_from_rgba().unwrap_or(std::ptr::null_mut())
}

#[cfg(windows)]
fn icon_from_rgba() -> Option<windows_sys::Win32::UI::WindowsAndMessaging::HICON> {
    use windows_sys::Win32::UI::WindowsAndMessaging::CreateIcon;

    let (rgba, width, height) = crate::icon::rgba_square(32)?;
    let pixel_count = (width * height) as usize;
    if rgba.len() < pixel_count * 4 {
        return None;
    }
    let mut bgra = Vec::with_capacity(pixel_count * 4);
    let mut and_mask = Vec::with_capacity(pixel_count);
    for pixel in rgba.chunks_exact(4) {
        bgra.extend_from_slice(&[pixel[2], pixel[1], pixel[0], pixel[3]]);
        and_mask.push(pixel[3].wrapping_sub(u8::MAX));
    }
    let icon = unsafe {
        CreateIcon(
            std::ptr::null_mut(),
            width as i32,
            height as i32,
            1,
            32,
            and_mask.as_ptr(),
            bgra.as_ptr(),
        )
    };
    (!icon.is_null()).then_some(icon)
}

#[cfg(windows)]
fn copy_wide(dst: &mut [u16], text: &str) {
    let wide: Vec<u16> = text.encode_utf16().collect();
    let n = wide.len().min(dst.len().saturating_sub(1));
    dst[..n].copy_from_slice(&wide[..n]);
    dst[n] = 0;
}

#[cfg(windows)]
fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}
