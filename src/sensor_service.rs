//! 只读 CPU 温度的特权服务。
//! 服务以 LocalSystem 运行，只通过 PawnIO 读取处理器温度，并把结果交给普通权限进程。

#[cfg(windows)]
mod windows {
    use std::ffi::c_void;
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicBool, AtomicPtr, Ordering};
    use std::sync::{Arc, Mutex};
    use std::thread;
    use std::time::Duration;

    use windows_sys::Win32::Foundation::{
        CloseHandle, LocalFree, GENERIC_READ, GENERIC_WRITE, HANDLE, INVALID_HANDLE_VALUE,
    };
    use windows_sys::Win32::Security::Authorization::{
        ConvertStringSecurityDescriptorToSecurityDescriptorW, SetNamedSecurityInfoW,
        SDDL_REVISION_1, SE_FILE_OBJECT,
    };
    use windows_sys::Win32::Security::{
        GetSecurityDescriptorDacl, DACL_SECURITY_INFORMATION, PROTECTED_DACL_SECURITY_INFORMATION,
        PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES,
    };
    use windows_sys::Win32::Storage::FileSystem::{
        CreateFileW, FlushFileBuffers, ReadFile, WriteFile, FILE_ATTRIBUTE_NORMAL, OPEN_EXISTING,
        PIPE_ACCESS_DUPLEX, READ_CONTROL, WRITE_DAC,
    };
    use windows_sys::Win32::System::Pipes::{
        ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, GetNamedPipeServerProcessId,
        WaitNamedPipeW, PIPE_TYPE_BYTE, PIPE_UNLIMITED_INSTANCES, PIPE_WAIT,
    };
    use windows_sys::Win32::System::Services::{
        ChangeServiceConfigW, CloseServiceHandle, ControlService, CreateServiceW,
        OpenSCManagerW, OpenServiceW, QueryServiceConfigW, QueryServiceStatus, QueryServiceStatusEx,
        RegisterServiceCtrlHandlerW, SetServiceObjectSecurity, SetServiceStatus,
        StartServiceCtrlDispatcherW, StartServiceW, QUERY_SERVICE_CONFIGW, SC_HANDLE,
        SC_MANAGER_CONNECT, SC_MANAGER_CREATE_SERVICE, SC_STATUS_PROCESS_INFO, SERVICE_ACCEPT_STOP,
        SERVICE_ALL_ACCESS, SERVICE_AUTO_START, SERVICE_CHANGE_CONFIG, SERVICE_CONTROL_STOP,
        SERVICE_DEMAND_START, SERVICE_ERROR_NORMAL, SERVICE_NO_CHANGE, SERVICE_QUERY_CONFIG,
        SERVICE_QUERY_STATUS, SERVICE_RUNNING, SERVICE_START, SERVICE_START_PENDING, SERVICE_STATUS,
        SERVICE_STATUS_HANDLE, SERVICE_STATUS_PROCESS, SERVICE_STOP, SERVICE_STOPPED,
        SERVICE_STOP_PENDING, SERVICE_TABLE_ENTRYW, SERVICE_WIN32_OWN_PROCESS,
    };
    use windows_sys::Win32::UI::Shell::{IsUserAnAdmin, ShellExecuteW};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        MessageBoxW, MB_ICONERROR, MB_ICONINFORMATION, MB_OK, SW_SHOWNORMAL,
    };

    const SERVICE_NAME: &str = "CoolRSSensor";
    const PIPE_NAME: &str = r"\\.\pipe\CoolRS.CpuTemp";
    const PAWNIO_SETUP_NAME: &str = "PawnIO_setup.exe";
    // 官方 2.2.0 安装包 SHA-256，与随包文件核对。
    const PAWNIO_SHA256: &str = "1F519A22E47187F70A1379A48CA604981C4FCF694F4E65B734AAA74A9FBA3032";
    // 不用 GENERIC_WRITE，避免映射到创建管道实例的权限。
    const PIPE_CLIENT_ACCESS: u32 = 0x0012_019B;

    static STOP: AtomicBool = AtomicBool::new(false);
    static STATUS_HANDLE: AtomicPtr<c_void> = AtomicPtr::new(std::ptr::null_mut());
    static SEEN_CLIENT: AtomicBool = AtomicBool::new(false);
    static LAST_CLIENT_MS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    // 托盘还在时大约每秒会查一次温度；留一点余量，避免偶发采样间隔把服务停掉。
    const IDLE_STOP_MS: u64 = 10_000;

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum ServiceState {
        Missing,
        Stopped,
        Running,
    }

    pub fn status() -> ServiceState {
        let Some(service) = open_service(SERVICE_QUERY_STATUS) else {
            return ServiceState::Missing;
        };
        let mut info = empty_status();
        let ok = unsafe { QueryServiceStatus(service, &mut info) } != 0;
        unsafe { CloseServiceHandle(service) };
        if !ok {
            return ServiceState::Stopped;
        }
        if info.dwCurrentState == SERVICE_RUNNING {
            ServiceState::Running
        } else {
            ServiceState::Stopped
        }
    }

    pub fn pawnio_ready() -> bool {
        pawnio_lib().is_file() && service_exists("PawnIO") && pawnio_version_ok()
    }

    pub fn request_install() -> bool {
        elevate("--install-sensor-service")
    }

    pub fn request_stop() -> bool {
        elevate("--stop-sensor-service")
    }

    /// 开关仍开着时，随 CoolRS 启动把服务拉起来。普通权限依赖安装时授予的启动权限。
    pub fn follow_app_start() {
        if start_type() != Some(SERVICE_AUTO_START) {
            return;
        }
        if status() == ServiceState::Running {
            return;
        }
        let _ = start_named_service(SERVICE_NAME);
        let _ = start_named_service("PawnIO");
    }

    /// 托盘退出时停掉特权服务，保留安装和开机开关状态。
    pub fn follow_app_stop() {
        if status() != ServiceState::Running {
            return;
        }
        stop_service(SERVICE_NAME);
    }

    pub fn read_cpu_temp() -> Option<f32> {
        if status() != ServiceState::Running {
            return None;
        }
        let pipe = wide(PIPE_NAME);
        if unsafe { WaitNamedPipeW(pipe.as_ptr(), 400) } == 0 {
            return None;
        }
        let handle = unsafe {
            CreateFileW(
                pipe.as_ptr(),
                PIPE_CLIENT_ACCESS,
                0,
                std::ptr::null(),
                OPEN_EXISTING,
                FILE_ATTRIBUTE_NORMAL,
                std::ptr::null_mut(),
            )
        };
        if handle.is_null() || handle == INVALID_HANDLE_VALUE {
            return None;
        }
        let temp = read_verified_temp(handle);
        unsafe { CloseHandle(handle) };
        temp
    }

    pub fn run_service() {
        let mut name = wide(SERVICE_NAME);
        let table = [
            SERVICE_TABLE_ENTRYW {
                lpServiceName: name.as_mut_ptr(),
                lpServiceProc: Some(service_main),
            },
            SERVICE_TABLE_ENTRYW {
                lpServiceName: std::ptr::null_mut(),
                lpServiceProc: None,
            },
        ];
        unsafe {
            StartServiceCtrlDispatcherW(table.as_ptr());
        }
    }

    pub fn install() {
        if unsafe { IsUserAnAdmin() } == 0 {
            message("安装特权服务需要管理员确认。", true);
            return;
        }
        match install_inner() {
            Ok(note) => message(&note, false),
            Err(err) => message(&err, true),
        }
    }

    pub fn stop() {
        if unsafe { IsUserAnAdmin() } == 0 {
            message("停止特权服务需要管理员确认。", true);
            return;
        }
        match stop_inner() {
            Ok(()) => message("特权服务已停止。服务和程序都还保留着。", false),
            Err(err) => message(&err, true),
        }
    }

    fn install_inner() -> Result<String, String> {
        let dir = service_dir();
        let dest = service_exe();
        fs::create_dir_all(&dir).map_err(|e| format!("无法创建服务目录：{e}"))?;
        stop_service(SERVICE_NAME);
        let source = std::env::current_exe().map_err(|e| format!("找不到当前程序：{e}"))?;
        if !same_path(&source, &dest) {
            fs::copy(&source, &dest).map_err(|e| format!("无法复制服务程序：{e}"))?;
        }
        protect_path(&dir)?;
        protect_path(&dest)?;
        register_service(&dest)?;
        grant_interactive_control()?;
        start_named_service(SERVICE_NAME)?;
        match ensure_pawnio() {
            Ok(()) => Ok("特权服务已启动。普通权限下的 CoolRS 现在可以读取 CPU 温度。".into()),
            Err(err) => Ok(format!("特权服务已启动，但 PawnIO 还没准备好：{err}")),
        }
    }

    fn stop_inner() -> Result<(), String> {
        if status() == ServiceState::Missing {
            return Ok(());
        }
        stop_service(SERVICE_NAME);
        set_start_type(SERVICE_DEMAND_START)?;
        if status() == ServiceState::Running {
            Err("无法停止特权服务。".into())
        } else {
            Ok(())
        }
    }

    fn set_start_type(start_type: u32) -> Result<(), String> {
        let service = open_service(SERVICE_CHANGE_CONFIG).ok_or("无法打开特权服务。")?;
        let ok = unsafe {
            ChangeServiceConfigW(
                service,
                SERVICE_NO_CHANGE,
                start_type,
                SERVICE_NO_CHANGE,
                std::ptr::null(),
                std::ptr::null(),
                std::ptr::null_mut(),
                std::ptr::null(),
                std::ptr::null(),
                std::ptr::null(),
                std::ptr::null(),
            )
        } != 0;
        unsafe { CloseServiceHandle(service) };
        if ok {
            Ok(())
        } else {
            Err("无法更新特权服务的启动方式。".into())
        }
    }

    fn ensure_pawnio() -> Result<(), String> {
        if pawnio_ready() {
            start_named_service("PawnIO").ok();
            return Ok(());
        }
        let setup = bundled_pawnio_setup()
            .ok_or_else(|| "安装目录里没有随包的 PawnIO 安装程序。".to_string())?;
        let hash = sha256_file(&setup)?;
        if !hash.eq_ignore_ascii_case(PAWNIO_SHA256) {
            return Err("PawnIO 安装包校验失败，已取消安装。".into());
        }
        if !authenticode_ok(&setup) {
            return Err("PawnIO 安装包签名校验失败，已取消安装。".into());
        }
        let mut command = std::process::Command::new(&setup);
        command.args(["-install", "-silent"]);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            command.creation_flags(0x0800_0000);
        }
        let status = command
            .status()
            .map_err(|e| format!("无法启动 PawnIO 安装程序：{e}"))?;
        let code = status.code().unwrap_or(-1);
        // 3010 = ERROR_SUCCESS_REBOOT_REQUIRED
        if code == 3010 {
            return Err("PawnIO 已安装，需要重启 Windows 后才能读取温度。".into());
        }
        if code != 0 {
            return Err(format!("PawnIO 安装失败，返回码 {code}。"));
        }
        start_named_service("PawnIO").ok();
        if pawnio_ready() {
            Ok(())
        } else {
            Err("PawnIO 安装后仍未就绪。".into())
        }
    }

    fn register_service(exe: &Path) -> Result<(), String> {
        let manager = unsafe {
            OpenSCManagerW(
                std::ptr::null(),
                std::ptr::null(),
                SC_MANAGER_CONNECT | SC_MANAGER_CREATE_SERVICE,
            )
        };
        if manager.is_null() {
            return Err("无法打开服务管理器。".into());
        }
        let name = wide(SERVICE_NAME);
        let display = wide("CoolRS CPU 温度服务");
        let path = wide(&format!("\"{}\" --sensor-service", exe.display()));
        let existing = unsafe {
            OpenServiceW(
                manager,
                name.as_ptr(),
                SERVICE_CHANGE_CONFIG | SERVICE_START | SERVICE_QUERY_STATUS,
            )
        };
        if !existing.is_null() {
            let updated = unsafe {
                ChangeServiceConfigW(
                    existing,
                    SERVICE_NO_CHANGE,
                    SERVICE_AUTO_START,
                    SERVICE_NO_CHANGE,
                    path.as_ptr(),
                    std::ptr::null(),
                    std::ptr::null_mut(),
                    std::ptr::null(),
                    std::ptr::null(),
                    std::ptr::null(),
                    display.as_ptr(),
                )
            } != 0;
            unsafe {
                CloseServiceHandle(existing);
                CloseServiceHandle(manager);
            }
            if !updated {
                return Err("无法更新特权服务。".into());
            }
            return grant_interactive_control();
        }
        let created = unsafe {
            CreateServiceW(
                manager,
                name.as_ptr(),
                display.as_ptr(),
                SERVICE_ALL_ACCESS,
                SERVICE_WIN32_OWN_PROCESS,
                SERVICE_AUTO_START,
                SERVICE_ERROR_NORMAL,
                path.as_ptr(),
                std::ptr::null(),
                std::ptr::null_mut(),
                std::ptr::null(),
                std::ptr::null(),
                std::ptr::null(),
            )
        };
        unsafe { CloseServiceHandle(manager) };
        if created.is_null() {
            return Err("无法注册特权服务。".into());
        }
        unsafe { CloseServiceHandle(created) };
        grant_interactive_control()
    }

    unsafe extern "system" fn service_main(_argc: u32, _argv: *mut windows_sys::core::PWSTR) {
        let name = wide(SERVICE_NAME);
        let handle = RegisterServiceCtrlHandlerW(name.as_ptr(), Some(service_handler));
        if handle.is_null() {
            return;
        }
        STATUS_HANDLE.store(handle, Ordering::SeqCst);
        set_status(SERVICE_START_PENDING, 0);
        STOP.store(false, Ordering::SeqCst);
        SEEN_CLIENT.store(false, Ordering::SeqCst);
        LAST_CLIENT_MS.store(0, Ordering::SeqCst);
        let cache = Arc::new(Mutex::new(None));
        let sampler_cache = Arc::clone(&cache);
        thread::spawn(move || sample_loop(sampler_cache));
        thread::spawn(idle_watch);
        set_status(SERVICE_RUNNING, SERVICE_ACCEPT_STOP);
        pipe_loop(cache);
        set_status(SERVICE_STOPPED, 0);
    }

    unsafe extern "system" fn service_handler(control: u32) {
        if control == SERVICE_CONTROL_STOP {
            STOP.store(true, Ordering::SeqCst);
            set_status(SERVICE_STOP_PENDING, 0);
            wake_pipe();
        }
    }

    fn sample_loop(cache: Arc<Mutex<Option<f32>>>) {
        let mut sensor = crate::monitor::cpu_temp::ProcessorTemp::new();
        while !STOP.load(Ordering::SeqCst) {
            let temp = sensor.sample();
            if let Ok(mut slot) = cache.lock() {
                *slot = temp;
            }
            thread::sleep(Duration::from_secs(1));
        }
    }

    fn pipe_loop(cache: Arc<Mutex<Option<f32>>>) {
        let sa = pipe_security();
        while !STOP.load(Ordering::SeqCst) {
            let pipe = unsafe {
                CreateNamedPipeW(
                    wide(PIPE_NAME).as_ptr(),
                    PIPE_ACCESS_DUPLEX,
                    PIPE_TYPE_BYTE | PIPE_WAIT,
                    PIPE_UNLIMITED_INSTANCES,
                    256,
                    256,
                    0,
                    sa.as_ref()
                        .map(|item| &item.attributes as *const SECURITY_ATTRIBUTES)
                        .unwrap_or(std::ptr::null()),
                )
            };
            if pipe.is_null() || pipe == INVALID_HANDLE_VALUE {
                thread::sleep(Duration::from_millis(200));
                continue;
            }
            let connected = unsafe { ConnectNamedPipe(pipe, std::ptr::null_mut()) } != 0
                || std::io::Error::last_os_error().raw_os_error() == Some(535);
            if connected && !STOP.load(Ordering::SeqCst) {
                note_client();
                let reply = match cache.lock().ok().and_then(|slot| *slot) {
                    Some(temp) => format!("OK {temp:.1}\n"),
                    None => "NA\n".into(),
                };
                let _ = read_line(pipe);
                write_all(pipe, reply.as_bytes());
                unsafe {
                    FlushFileBuffers(pipe);
                }
            }
            unsafe {
                DisconnectNamedPipe(pipe);
                CloseHandle(pipe);
            }
        }
    }

    fn wake_pipe() {
        for _ in 0..10 {
            let handle = unsafe {
                CreateFileW(
                    wide(PIPE_NAME).as_ptr(),
                    GENERIC_READ | GENERIC_WRITE,
                    0,
                    std::ptr::null(),
                    OPEN_EXISTING,
                    FILE_ATTRIBUTE_NORMAL,
                    std::ptr::null_mut(),
                )
            };
            if !handle.is_null() && handle != INVALID_HANDLE_VALUE {
                unsafe { CloseHandle(handle) };
                return;
            }
            thread::sleep(Duration::from_millis(20));
        }
    }

    fn read_verified_temp(handle: HANDLE) -> Option<f32> {
        if !server_is_trusted(handle) {
            return None;
        }
        write_all(handle, b"TEMP\n")?;
        let line = read_line(handle)?;
        let value = line.strip_prefix("OK ")?;
        let temp = value.trim().parse::<f32>().ok()?;
        crate::monitor::cpu_temp::plausible_temp(temp).then_some(temp)
    }

    fn server_is_trusted(pipe: HANDLE) -> bool {
        let mut pid = 0u32;
        if unsafe { GetNamedPipeServerProcessId(pipe, &mut pid) } == 0 || pid == 0 {
            return false;
        }
        // 普通权限打不开 SYSTEM 服务进程，所以用服务管理器给出的进程号核对管道另一端。
        service_pid() == Some(pid)
    }

    fn service_pid() -> Option<u32> {
        let service = open_service(SERVICE_QUERY_STATUS)?;
        let mut info = unsafe { std::mem::zeroed::<SERVICE_STATUS_PROCESS>() };
        let mut needed = 0u32;
        let ok = unsafe {
            QueryServiceStatusEx(
                service,
                SC_STATUS_PROCESS_INFO,
                (&mut info as *mut SERVICE_STATUS_PROCESS).cast(),
                std::mem::size_of::<SERVICE_STATUS_PROCESS>() as u32,
                &mut needed,
            )
        } != 0;
        unsafe { CloseServiceHandle(service) };
        (ok && info.dwCurrentState == SERVICE_RUNNING && info.dwProcessId != 0)
            .then_some(info.dwProcessId)
    }

    struct PipeSecurity {
        attributes: SECURITY_ATTRIBUTES,
        descriptor: PSECURITY_DESCRIPTOR,
    }

    impl Drop for PipeSecurity {
        fn drop(&mut self) {
            if !self.descriptor.is_null() {
                unsafe { LocalFree(self.descriptor) };
            }
        }
    }

    fn pipe_security() -> Option<PipeSecurity> {
        // AU 只有读写数据，没有创建管道实例的权限，避免其他进程冒充这个管道。
        let descriptor = security_descriptor("D:(A;;GA;;;SY)(A;;GA;;;BA)(A;;0x12019b;;;AU)")?;
        Some(PipeSecurity {
            attributes: SECURITY_ATTRIBUTES {
                nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
                lpSecurityDescriptor: descriptor,
                bInheritHandle: 0,
            },
            descriptor,
        })
    }

    fn protect_path(path: &Path) -> Result<(), String> {
        let descriptor =
            security_descriptor("D:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)").ok_or("无法生成目录权限。")?;
        let mut present = 0;
        let mut defaulted = 0;
        let mut dacl = std::ptr::null_mut();
        let ok =
            unsafe { GetSecurityDescriptorDacl(descriptor, &mut present, &mut dacl, &mut defaulted) };
        let wide_path = wide(&path.to_string_lossy());
        let result = if ok != 0 && present != 0 {
            unsafe {
                SetNamedSecurityInfoW(
                    wide_path.as_ptr(),
                    SE_FILE_OBJECT,
                    DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    dacl,
                    std::ptr::null(),
                )
            }
        } else {
            1
        };
        unsafe { LocalFree(descriptor) };
        if result == 0 {
            Ok(())
        } else {
            Err(format!("无法保护 {}。", path.display()))
        }
    }

    fn security_descriptor(sddl: &str) -> Option<PSECURITY_DESCRIPTOR> {
        let mut descriptor = std::ptr::null_mut();
        let ok = unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                wide(sddl).as_ptr(),
                SDDL_REVISION_1,
                &mut descriptor,
                std::ptr::null_mut(),
            )
        };
        (ok != 0 && !descriptor.is_null()).then_some(descriptor)
    }

    fn bundled_pawnio_setup() -> Option<PathBuf> {
        let mut candidates = Vec::new();
        if let Ok(exe) = std::env::current_exe() {
            if let Some(dir) = exe.parent() {
                candidates.push(dir.join(PAWNIO_SETUP_NAME));
            }
        }
        if let Ok(cwd) = std::env::current_dir() {
            candidates.push(cwd.join(PAWNIO_SETUP_NAME));
            candidates.push(cwd.join("vendor").join("pawnio").join(PAWNIO_SETUP_NAME));
        }
        candidates.into_iter().find(|path| path.is_file())
    }

    fn authenticode_ok(path: &Path) -> bool {
        use windows_sys::Win32::Security::WinTrust::{
            WinVerifyTrust, WINTRUST_ACTION_GENERIC_VERIFY_V2, WINTRUST_DATA, WINTRUST_FILE_INFO,
            WTD_CHOICE_FILE, WTD_REVOKE_NONE, WTD_STATEACTION_CLOSE, WTD_STATEACTION_VERIFY,
            WTD_UI_NONE,
        };
        let wide_path = wide(&path.to_string_lossy());
        let mut file = WINTRUST_FILE_INFO {
            cbStruct: std::mem::size_of::<WINTRUST_FILE_INFO>() as u32,
            pcwszFilePath: wide_path.as_ptr(),
            hFile: std::ptr::null_mut(),
            pgKnownSubject: std::ptr::null_mut(),
        };
        let mut data = unsafe { std::mem::zeroed::<WINTRUST_DATA>() };
        data.cbStruct = std::mem::size_of::<WINTRUST_DATA>() as u32;
        data.dwUIChoice = WTD_UI_NONE;
        data.fdwRevocationChecks = WTD_REVOKE_NONE;
        data.dwUnionChoice = WTD_CHOICE_FILE;
        data.Anonymous.pFile = &mut file;
        data.dwStateAction = WTD_STATEACTION_VERIFY;
        let mut action = WINTRUST_ACTION_GENERIC_VERIFY_V2;
        let trust = unsafe {
            WinVerifyTrust(
                INVALID_HANDLE_VALUE,
                &mut action,
                (&mut data as *mut WINTRUST_DATA).cast::<c_void>(),
            )
        };
        data.dwStateAction = WTD_STATEACTION_CLOSE;
        unsafe {
            WinVerifyTrust(
                INVALID_HANDLE_VALUE,
                &mut action,
                (&mut data as *mut WINTRUST_DATA).cast::<c_void>(),
            );
        }
        trust == 0
    }

    fn pawnio_version_ok() -> bool {
        file_version(&pawnio_lib())
            .map(|(major, minor, _)| major > 2 || (major == 2 && minor >= 2))
            .unwrap_or(false)
    }

    fn file_version(path: &Path) -> Option<(u16, u16, u16)> {
        use windows_sys::Win32::Storage::FileSystem::{
            GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW, VS_FIXEDFILEINFO,
        };
        let wide_path = wide(&path.to_string_lossy());
        let size = unsafe { GetFileVersionInfoSizeW(wide_path.as_ptr(), std::ptr::null_mut()) };
        if size == 0 {
            return None;
        }
        let mut data = vec![0u8; size as usize];
        if unsafe { GetFileVersionInfoW(wide_path.as_ptr(), 0, size, data.as_mut_ptr().cast()) } == 0
        {
            return None;
        }
        let mut value = std::ptr::null_mut();
        let mut len = 0u32;
        let root = wide("\\");
        if unsafe { VerQueryValueW(data.as_ptr().cast(), root.as_ptr(), &mut value, &mut len) } == 0
            || value.is_null()
        {
            return None;
        }
        let info = unsafe { &*(value.cast::<VS_FIXEDFILEINFO>()) };
        Some((
            (info.dwFileVersionMS >> 16) as u16,
            info.dwFileVersionMS as u16,
            (info.dwFileVersionLS >> 16) as u16,
        ))
    }

    fn start_type() -> Option<u32> {
        let service = open_service(SERVICE_QUERY_CONFIG)?;
        let mut needed = 0u32;
        unsafe { QueryServiceConfigW(service, std::ptr::null_mut(), 0, &mut needed) };
        if needed == 0 {
            unsafe { CloseServiceHandle(service) };
            return None;
        }
        let mut buf = vec![0u64; (needed as usize).div_ceil(8)];
        let ok = unsafe {
            QueryServiceConfigW(
                service,
                buf.as_mut_ptr().cast(),
                (buf.len() * 8) as u32,
                &mut needed,
            )
        } != 0;
        let start = ok.then(|| unsafe {
            (*(buf.as_ptr().cast::<QUERY_SERVICE_CONFIGW>())).dwStartType
        });
        unsafe { CloseServiceHandle(service) };
        start
    }

    fn grant_interactive_control() -> Result<(), String> {
        let service = open_service(READ_CONTROL | WRITE_DAC).ok_or("无法更新特权服务权限。")?;
        // 保留系统默认 ACE，并允许当前登录用户启动/停止，这样托盘进出不必再弹管理员确认。
        let descriptor = security_descriptor(
            "D:(A;;CCLCSWRPWPDTLOCRRC;;;SY)(A;;CCDCLCSWRPWPDTLOCRSDRCWDWO;;;BA)(A;;CCLCSWRPWPLOCRRC;;;IU)(A;;CCLCSWLOCRRC;;;SU)",
        )
        .ok_or("无法生成特权服务权限。")?;
        let ok = unsafe {
            SetServiceObjectSecurity(service, DACL_SECURITY_INFORMATION, descriptor)
        } != 0;
        unsafe {
            LocalFree(descriptor);
            CloseServiceHandle(service);
        }
        if ok {
            Ok(())
        } else {
            Err("无法更新特权服务权限。".into())
        }
    }

    fn now_ms() -> u64 {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0)
    }

    fn note_client() {
        SEEN_CLIENT.store(true, Ordering::SeqCst);
        LAST_CLIENT_MS.store(now_ms(), Ordering::SeqCst);
    }

    fn idle_watch() {
        while !STOP.load(Ordering::SeqCst) {
            if SEEN_CLIENT.load(Ordering::SeqCst) {
                let last = LAST_CLIENT_MS.load(Ordering::SeqCst);
                if now_ms().saturating_sub(last) >= IDLE_STOP_MS {
                    STOP.store(true, Ordering::SeqCst);
                    set_status(SERVICE_STOP_PENDING, 0);
                    wake_pipe();
                    break;
                }
            }
            thread::sleep(Duration::from_millis(500));
        }
    }

    fn start_named_service(name: &str) -> Result<(), String> {
        let service = open_service_named(name, SERVICE_START | SERVICE_QUERY_STATUS)
            .ok_or_else(|| format!("找不到服务 {name}。"))?;
        let mut info = empty_status();
        unsafe { QueryServiceStatus(service, &mut info) };
        let started = if info.dwCurrentState == SERVICE_RUNNING {
            true
        } else {
            unsafe { StartServiceW(service, 0, std::ptr::null()) != 0 }
        };
        unsafe { CloseServiceHandle(service) };
        if started {
            Ok(())
        } else {
            Err(format!("无法启动服务 {name}。"))
        }
    }

    fn stop_service(name: &str) {
        let Some(service) = open_service_named(name, SERVICE_STOP | SERVICE_QUERY_STATUS) else {
            return;
        };
        let mut info = empty_status();
        unsafe {
            ControlService(service, SERVICE_CONTROL_STOP, &mut info);
            CloseServiceHandle(service);
        }
        for _ in 0..30 {
            if !service_running(name) {
                break;
            }
            thread::sleep(Duration::from_millis(100));
        }
    }

    fn service_running(name: &str) -> bool {
        let Some(service) = open_service_named(name, SERVICE_QUERY_STATUS) else {
            return false;
        };
        let mut info = empty_status();
        let ok = unsafe { QueryServiceStatus(service, &mut info) } != 0;
        unsafe { CloseServiceHandle(service) };
        ok && info.dwCurrentState == SERVICE_RUNNING
    }

    fn service_exists(name: &str) -> bool {
        open_service_named(name, SERVICE_QUERY_STATUS)
            .map(|service| {
                unsafe { CloseServiceHandle(service) };
                true
            })
            .unwrap_or(false)
    }

    fn open_service(access: u32) -> Option<SC_HANDLE> {
        open_service_named(SERVICE_NAME, access)
    }

    fn open_service_named(name: &str, access: u32) -> Option<SC_HANDLE> {
        let manager =
            unsafe { OpenSCManagerW(std::ptr::null(), std::ptr::null(), SC_MANAGER_CONNECT) };
        if manager.is_null() {
            return None;
        }
        let service = unsafe { OpenServiceW(manager, wide(name).as_ptr(), access) };
        unsafe { CloseServiceHandle(manager) };
        (!service.is_null()).then_some(service)
    }

    fn elevate(arg: &str) -> bool {
        let Ok(exe) = std::env::current_exe() else {
            return false;
        };
        let result = unsafe {
            ShellExecuteW(
                std::ptr::null_mut(),
                wide("runas").as_ptr(),
                wide(&exe.to_string_lossy()).as_ptr(),
                wide(arg).as_ptr(),
                std::ptr::null(),
                SW_SHOWNORMAL,
            )
        };
        result as usize > 32
    }

    fn set_status(state: u32, accepted: u32) {
        let status = SERVICE_STATUS {
            dwServiceType: SERVICE_WIN32_OWN_PROCESS,
            dwCurrentState: state,
            dwControlsAccepted: accepted,
            dwWin32ExitCode: 0,
            dwServiceSpecificExitCode: 0,
            dwCheckPoint: 0,
            dwWaitHint: 3000,
        };
        let handle = STATUS_HANDLE.load(Ordering::SeqCst) as SERVICE_STATUS_HANDLE;
        unsafe {
            if !handle.is_null() {
                SetServiceStatus(handle, &status);
            }
        }
    }

    fn empty_status() -> SERVICE_STATUS {
        SERVICE_STATUS {
            dwServiceType: 0,
            dwCurrentState: 0,
            dwControlsAccepted: 0,
            dwWin32ExitCode: 0,
            dwServiceSpecificExitCode: 0,
            dwCheckPoint: 0,
            dwWaitHint: 0,
        }
    }

    fn read_line(handle: HANDLE) -> Option<String> {
        let mut out = Vec::new();
        let mut byte = [0u8; 1];
        for _ in 0..64 {
            let mut read = 0u32;
            let ok = unsafe { ReadFile(handle, byte.as_mut_ptr(), 1, &mut read, std::ptr::null_mut()) };
            if ok == 0 || read == 0 {
                break;
            }
            if byte[0] == b'\n' {
                break;
            }
            out.push(byte[0]);
        }
        String::from_utf8(out).ok()
    }

    fn write_all(handle: HANDLE, bytes: &[u8]) -> Option<()> {
        let mut written = 0u32;
        let ok = unsafe {
            WriteFile(
                handle,
                bytes.as_ptr(),
                bytes.len() as u32,
                &mut written,
                std::ptr::null_mut(),
            )
        };
        (ok != 0 && written as usize == bytes.len()).then_some(())
    }

    fn service_dir() -> PathBuf {
        PathBuf::from(std::env::var_os("ProgramFiles").unwrap_or_else(|| r"C:\Program Files".into()))
            .join("CoolRS Sensor")
    }

    fn service_exe() -> PathBuf {
        service_dir().join("coolrs.exe")
    }

    fn pawnio_lib() -> PathBuf {
        PathBuf::from(std::env::var_os("ProgramFiles").unwrap_or_else(|| r"C:\Program Files".into()))
            .join(r"PawnIO\PawnIOLib.dll")
    }

    fn same_path(left: &Path, right: &Path) -> bool {
        left.to_string_lossy()
            .eq_ignore_ascii_case(&right.to_string_lossy())
    }

    fn message(text: &str, error: bool) {
        unsafe {
            MessageBoxW(
                std::ptr::null_mut(),
                wide(text).as_ptr(),
                wide("CoolRS").as_ptr(),
                MB_OK | if error { MB_ICONERROR } else { MB_ICONINFORMATION },
            );
        }
    }

    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn sha256_file(path: &Path) -> Result<String, String> {
        let bytes = fs::read(path).map_err(|e| format!("无法读取安装包：{e}"))?;
        Ok(sha256_hex(&bytes))
    }

    fn sha256_hex(data: &[u8]) -> String {
        sha256(data).iter().map(|b| format!("{b:02X}")).collect()
    }

    fn sha256(data: &[u8]) -> [u8; 32] {
        let mut state: [u32; 8] = [
            0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
            0x5be0cd19,
        ];
        let bit_len = (data.len() as u64) * 8;
        let mut buf = data.to_vec();
        buf.push(0x80);
        while buf.len() % 64 != 56 {
            buf.push(0);
        }
        buf.extend_from_slice(&bit_len.to_be_bytes());
        for chunk in buf.chunks_exact(64) {
            let mut w = [0u32; 64];
            for i in 0..16 {
                w[i] = u32::from_be_bytes(chunk[i * 4..i * 4 + 4].try_into().unwrap());
            }
            for i in 16..64 {
                let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
                let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
                w[i] = w[i - 16]
                    .wrapping_add(s0)
                    .wrapping_add(w[i - 7])
                    .wrapping_add(s1);
            }
            let mut a = state[0];
            let mut b = state[1];
            let mut c = state[2];
            let mut d = state[3];
            let mut e = state[4];
            let mut f = state[5];
            let mut g = state[6];
            let mut h = state[7];
            const K: [u32; 64] = [
                0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4,
                0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe,
                0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f,
                0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7,
                0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc,
                0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b,
                0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116,
                0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
                0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
                0xc67178f2,
            ];
            for i in 0..64 {
                let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
                let ch = (e & f) ^ ((!e) & g);
                let t1 = h
                    .wrapping_add(s1)
                    .wrapping_add(ch)
                    .wrapping_add(K[i])
                    .wrapping_add(w[i]);
                let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
                let maj = (a & b) ^ (a & c) ^ (b & c);
                let t2 = s0.wrapping_add(maj);
                h = g;
                g = f;
                f = e;
                e = d.wrapping_add(t1);
                d = c;
                c = b;
                b = a;
                a = t1.wrapping_add(t2);
            }
            state[0] = state[0].wrapping_add(a);
            state[1] = state[1].wrapping_add(b);
            state[2] = state[2].wrapping_add(c);
            state[3] = state[3].wrapping_add(d);
            state[4] = state[4].wrapping_add(e);
            state[5] = state[5].wrapping_add(f);
            state[6] = state[6].wrapping_add(g);
            state[7] = state[7].wrapping_add(h);
        }
        let mut out = [0u8; 32];
        for (i, word) in state.iter().enumerate() {
            out[i * 4..i * 4 + 4].copy_from_slice(&word.to_be_bytes());
        }
        out
    }

    #[cfg(test)]
    mod tests {
        use super::sha256_hex;

        #[test]
        fn sha256_matches_known_vector() {
            assert_eq!(
                sha256_hex(b""),
                "E3B0C44298FC1C149AFBF4C8996FB92427AE41E4649B934CA495991B7852B855"
            );
            assert_eq!(
                sha256_hex(b"abc"),
                "BA7816BF8F01CFEA414140DE5DAE2223B00361A396177A9CB410FF61F20015AD"
            );
        }
    }
}

#[cfg(windows)]
pub use windows::{
    follow_app_start, follow_app_stop, install, pawnio_ready, read_cpu_temp, request_install,
    request_stop, run_service, status, stop, ServiceState,
};

#[cfg(not(windows))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ServiceState {
    Missing,
    Stopped,
    Running,
}

#[cfg(not(windows))]
pub fn read_cpu_temp() -> Option<f32> {
    None
}

#[cfg(not(windows))]
pub fn status() -> ServiceState {
    ServiceState::Missing
}

#[cfg(not(windows))]
pub fn pawnio_ready() -> bool {
    false
}

#[cfg(not(windows))]
pub fn request_install() -> bool {
    false
}

#[cfg(not(windows))]
pub fn request_stop() -> bool {
    false
}

#[cfg(not(windows))]
pub fn follow_app_start() {}

#[cfg(not(windows))]
pub fn follow_app_stop() {}

#[cfg(not(windows))]
pub fn run_service() {}

#[cfg(not(windows))]
pub fn install() {}

#[cfg(not(windows))]
pub fn stop() {}

/// 温度读不到，而且特权服务没在运行时，界面应引导用户去设置里打开。
pub fn needs_enable_hint(cpu_temp_c: Option<f32>) -> bool {
    cpu_temp_missing_without_service(cpu_temp_c, status())
}

pub fn cpu_temp_missing_without_service(cpu_temp_c: Option<f32>, state: ServiceState) -> bool {
    cpu_temp_c.is_none() && state != ServiceState::Running
}

#[cfg(test)]
mod hint_tests {
    use super::{cpu_temp_missing_without_service, ServiceState};

    #[test]
    fn hint_only_when_temp_missing_and_service_off() {
        assert!(cpu_temp_missing_without_service(None, ServiceState::Missing));
        assert!(cpu_temp_missing_without_service(None, ServiceState::Stopped));
        assert!(!cpu_temp_missing_without_service(None, ServiceState::Running));
        assert!(!cpu_temp_missing_without_service(
            Some(46.0),
            ServiceState::Stopped
        ));
    }
}
