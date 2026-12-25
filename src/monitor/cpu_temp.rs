//! CPU 封装温度。优先读处理器自己的寄存器，读不到时保持空。

pub fn plausible_temp(v: f32) -> bool {
    v.is_finite() && (1.0..=115.0).contains(&v)
}

/// Intel DTS：温度 = TjMax - 距离。bit 31 表示读数有效，距离在 bit 22:16。
pub fn decode_intel_temp(status: u64, tjmax: u8) -> Option<f32> {
    if status & 0x8000_0000 == 0 || !(60..=120).contains(&tjmax) {
        return None;
    }
    let delta = ((status >> 16) & 0x7F) as f32;
    let temp = f32::from(tjmax) - delta;
    plausible_temp(temp).then_some(temp)
}

pub fn intel_tjmax(raw: u64) -> Option<u8> {
    let tjmax = ((raw >> 16) & 0xFF) as u8;
    (60..=120).contains(&tjmax).then_some(tjmax)
}

/// AMD SMN 0x59800：bit 31:21 是当前温度，单位 0.125 °C。
/// RANGE_SEL 或 TJ_SEL 置位时再减 49 °C。部分初代 Ryzen 的 Tctl 高于 Tdie。
pub fn decode_amd_tdie(raw: u32, cpu_name: &str) -> Option<f32> {
    if raw == 0 || raw == u32::MAX {
        return None;
    }
    let mut temp = ((raw >> 21) & 0x7FF) as f32 * 0.125;
    let range_sel = raw & 0x0008_0000 != 0;
    let tj_sel = raw & 0x0003_0000 == 0x0003_0000;
    if range_sel || tj_sel {
        temp -= 49.0;
    }
    temp -= amd_tctl_offset(cpu_name);
    plausible_temp(temp).then_some(temp)
}

fn amd_tctl_offset(cpu_name: &str) -> f32 {
    let name = cpu_name.to_ascii_uppercase();
    if name.contains("THREADRIPPER")
        && ["1900X", "1920X", "1950X", "2920X", "2950X", "2970WX", "2990WX"]
            .iter()
            .any(|sku| name.contains(sku))
    {
        return 27.0;
    }
    if name.contains("RYZEN") {
        if ["1600X", "1700X", "1800X"].iter().any(|sku| name.contains(sku)) {
            return 20.0;
        }
        if name.contains("2700X") {
            return 10.0;
        }
    }
    0.0
}

pub fn kelvin_counter_to_c(value: f64, tenths: bool) -> Option<f32> {
    if !value.is_finite() || value <= 0.0 {
        return None;
    }
    let kelvin = if tenths { value / 10.0 } else { value };
    let celsius = (kelvin - 273.15) as f32;
    plausible_temp(celsius).then_some(celsius)
}

pub fn cpu_thermal_zone(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    name.contains("cpu")
        || name.contains("tctl")
        || name.contains("tdie")
        || name.contains("package")
}

#[cfg(windows)]
mod windows {
    use super::{
        cpu_thermal_zone, decode_amd_tdie, decode_intel_temp, intel_tjmax, kelvin_counter_to_c,
        plausible_temp,
    };
    use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

    use libloading::Library;
    use winreg::enums::HKEY_LOCAL_MACHINE;
    use winreg::RegKey;
    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, WAIT_ABANDONED, WAIT_OBJECT_0};
    use windows_sys::Win32::System::Memory::{
        MapViewOfFile, OpenFileMappingW, UnmapViewOfFile, FILE_MAP_READ, MEMORY_MAPPED_VIEW_ADDRESS,
    };
    use windows_sys::Win32::System::Threading::{
        GetCurrentThread, OpenMutexW, ReleaseMutex, SetThreadAffinityMask, WaitForSingleObject,
        MUTEX_MODIFY_STATE, SYNCHRONIZATION_SYNCHRONIZE,
    };

    const INTEL_MSR: &[u8] = include_bytes!("../../vendor/pawnio/IntelMSR.bin");
    const AMD_SMN: &[u8] = include_bytes!("../../vendor/pawnio/AMDFamily17.bin");
    const MSR_THERM_STATUS: u64 = 0x19C;
    const MSR_TEMPERATURE_TARGET: u64 = 0x1A2;
    const MSR_PACKAGE_THERM_STATUS: u64 = 0x1B1;
    const SMN_CUR_TEMP: u64 = 0x0005_9800;

    type OpenFn = unsafe extern "system" fn(*mut HANDLE) -> i32;
    type LoadFn = unsafe extern "system" fn(HANDLE, *const u8, usize) -> i32;
    type ExecuteFn = unsafe extern "system" fn(
        HANDLE,
        *const i8,
        *const u64,
        usize,
        *mut u64,
        usize,
        *mut usize,
    ) -> i32;
    type CloseFn = unsafe extern "system" fn(HANDLE) -> i32;

    pub struct CpuTemp {
        pawn: PawnIo,
    }

    impl CpuTemp {
        pub fn new() -> Self {
            Self {
                pawn: PawnIo::new(),
            }
        }

        pub fn sample(&mut self) -> Option<f32> {
            crate::sensor_service::read_cpu_temp()
                .or_else(|| self.pawn.sample())
                .or_else(afterburner_cpu_temp)
        }
    }

    /// 特权服务专用：只读处理器寄存器，不走其他软件的共享内存。
    pub struct ProcessorTemp {
        pawn: PawnIo,
    }

    impl ProcessorTemp {
        pub fn new() -> Self {
            Self {
                pawn: PawnIo::new(),
            }
        }

        pub fn sample(&mut self) -> Option<f32> {
            self.pawn.sample()
        }
    }

    struct PawnIo {
        lib: Option<Library>,
        open: Option<OpenFn>,
        load: Option<LoadFn>,
        execute: Option<ExecuteFn>,
        close: Option<CloseFn>,
        session: Option<Session>,
        next_try: Instant,
    }

    struct Session {
        handle: HANDLE,
        kind: Kind,
    }

    enum Kind {
        Intel { tjmax: u8 },
        Amd { cpu_name: String },
    }

    impl PawnIo {
        fn new() -> Self {
            Self {
                lib: None,
                open: None,
                load: None,
                execute: None,
                close: None,
                session: None,
                next_try: Instant::now(),
            }
        }

        fn sample(&mut self) -> Option<f32> {
            if self.session.is_none() {
                if Instant::now() < self.next_try {
                    return None;
                }
                self.next_try = Instant::now() + Duration::from_secs(15);
                self.try_open();
            }
            self.read()
        }

        fn read(&self) -> Option<f32> {
            let session = self.session.as_ref()?;
            match session.kind {
                Kind::Intel { tjmax } => self.read_intel(session.handle, tjmax),
                Kind::Amd { ref cpu_name } => self.read_amd(session.handle, cpu_name),
            }
        }

        fn read_intel(&self, handle: HANDLE, tjmax: u8) -> Option<f32> {
            if let Some(raw) = self.execute_read(handle, "ioctl_read_msr", MSR_PACKAGE_THERM_STATUS) {
                if let Some(temp) = decode_intel_temp(raw, tjmax) {
                    return Some(temp);
                }
            }
            self.hottest_intel_core(handle, tjmax)
        }

        fn hottest_intel_core(&self, handle: HANDLE, tjmax: u8) -> Option<f32> {
            let cores = std::thread::available_parallelism()
                .map(|n| n.get())
                .unwrap_or(1)
                .min(64);
            let thread = unsafe { GetCurrentThread() };
            let mut best = None;
            for index in 0..cores {
                let previous = unsafe { SetThreadAffinityMask(thread, 1usize << index) };
                if previous == 0 {
                    continue;
                }
                let raw = self.execute_read(handle, "ioctl_read_msr", MSR_THERM_STATUS);
                unsafe {
                    SetThreadAffinityMask(thread, previous);
                }
                if let Some(temp) = raw.and_then(|value| decode_intel_temp(value, tjmax)) {
                    best = Some(best.map_or(temp, |current: f32| current.max(temp)));
                }
            }
            best
        }

        fn read_amd(&self, handle: HANDLE, cpu_name: &str) -> Option<f32> {
            let lock = PciLock::acquire()?;
            let raw = self.execute_read(handle, "ioctl_read_smn", SMN_CUR_TEMP)? as u32;
            drop(lock);
            decode_amd_tdie(raw, cpu_name)
        }

        fn try_open(&mut self) {
            if !self.load_library() {
                return;
            }
            let vendor = cpu_vendor();
            if vendor != Vendor::Amd {
                if let Some(session) = self.open_intel() {
                    self.session = Some(session);
                    return;
                }
            }
            if vendor != Vendor::Intel {
                if let Some(session) = self.open_amd() {
                    self.session = Some(session);
                }
            }
        }

        fn open_intel(&self) -> Option<Session> {
            let handle = self.open_executor(INTEL_MSR)?;
            let tjmax = self
                .execute_read(handle, "ioctl_read_msr", MSR_TEMPERATURE_TARGET)
                .and_then(intel_tjmax);
            let Some(tjmax) = tjmax else {
                self.close_handle(handle);
                return None;
            };
            let session = Session {
                handle,
                kind: Kind::Intel { tjmax },
            };
            if self
                .execute_read(handle, "ioctl_read_msr", MSR_PACKAGE_THERM_STATUS)
                .and_then(|raw| decode_intel_temp(raw, tjmax))
                .is_some()
                || self.hottest_intel_core(handle, tjmax).is_some()
            {
                Some(session)
            } else {
                self.close_handle(handle);
                None
            }
        }

        fn open_amd(&self) -> Option<Session> {
            let handle = self.open_executor(AMD_SMN)?;
            let cpu_name = cpu_name();
            let session = Session {
                handle,
                kind: Kind::Amd {
                    cpu_name: cpu_name.clone(),
                },
            };
            if self.read_amd(handle, &cpu_name).is_some() {
                Some(session)
            } else {
                self.close_handle(handle);
                None
            }
        }

        fn load_library(&mut self) -> bool {
            if self.open.is_some() {
                return true;
            }
            for path in pawnio_candidates() {
                let Ok(lib) = (unsafe { Library::new(&path) }) else {
                    continue;
                };
                let open = unsafe { lib.get::<OpenFn>(b"pawnio_open\0") }.ok().map(|s| *s);
                let load = unsafe { lib.get::<LoadFn>(b"pawnio_load\0") }.ok().map(|s| *s);
                let execute = unsafe { lib.get::<ExecuteFn>(b"pawnio_execute\0") }
                    .ok()
                    .map(|s| *s);
                let close = unsafe { lib.get::<CloseFn>(b"pawnio_close\0") }
                    .ok()
                    .map(|s| *s);
                if open.is_some() && load.is_some() && execute.is_some() && close.is_some() {
                    self.open = open;
                    self.load = load;
                    self.execute = execute;
                    self.close = close;
                    self.lib = Some(lib);
                    return true;
                }
            }
            false
        }

        fn open_executor(&self, blob: &[u8]) -> Option<HANDLE> {
            let open = self.open?;
            let load = self.load?;
            let mut handle = std::ptr::null_mut();
            if unsafe { open(&mut handle) } < 0 || handle.is_null() {
                return None;
            }
            if unsafe { load(handle, blob.as_ptr(), blob.len()) } < 0 {
                self.close_handle(handle);
                return None;
            }
            Some(handle)
        }

        fn execute_read(&self, handle: HANDLE, name: &str, arg: u64) -> Option<u64> {
            let execute = self.execute?;
            let mut ioctl = name.as_bytes().to_vec();
            ioctl.push(0);
            let input = [arg];
            let mut output = [0u64; 1];
            let mut written = 0usize;
            let hr = unsafe {
                execute(
                    handle,
                    ioctl.as_ptr().cast(),
                    input.as_ptr(),
                    input.len(),
                    output.as_mut_ptr(),
                    output.len(),
                    &mut written,
                )
            };
            (hr >= 0 && written >= 1).then_some(output[0])
        }

        fn close_session(&mut self) {
            if let Some(session) = self.session.take() {
                self.close_handle(session.handle);
            }
        }

        fn close_handle(&self, handle: HANDLE) {
            if let Some(close) = self.close {
                unsafe {
                    close(handle);
                }
            }
        }
    }

    impl Drop for PawnIo {
        fn drop(&mut self) {
            self.close_session();
        }
    }

    struct PciLock {
        handle: HANDLE,
    }

    impl PciLock {
        fn acquire() -> Option<Self> {
            let name = wide(r"Global\Access_PCI");
            let handle = unsafe {
                OpenMutexW(
                    MUTEX_MODIFY_STATE | SYNCHRONIZATION_SYNCHRONIZE,
                    0,
                    name.as_ptr(),
                )
            };
            // 别的监控软件还没创建这把锁时，仍然读取。锁在但 50 ms 内拿不到就跳过这一拍。
            if handle.is_null() {
                return Some(Self { handle });
            }
            let wait = unsafe { WaitForSingleObject(handle, 50) };
            if wait == WAIT_OBJECT_0 || wait == WAIT_ABANDONED {
                Some(Self { handle })
            } else {
                unsafe {
                    CloseHandle(handle);
                }
                None
            }
        }
    }

    impl Drop for PciLock {
        fn drop(&mut self) {
            if !self.handle.is_null() {
                unsafe {
                    ReleaseMutex(self.handle);
                    CloseHandle(self.handle);
                }
            }
        }
    }

    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Vendor {
        Intel,
        Amd,
        Other,
    }

    fn cpu_vendor() -> Vendor {
        #[cfg(target_arch = "x86_64")]
        {
            let leaf = std::arch::x86_64::__cpuid(0);
            let mut vendor = [0u8; 12];
            vendor[0..4].copy_from_slice(&leaf.ebx.to_le_bytes());
            vendor[4..8].copy_from_slice(&leaf.edx.to_le_bytes());
            vendor[8..12].copy_from_slice(&leaf.ecx.to_le_bytes());
            match &vendor {
                b"GenuineIntel" => Vendor::Intel,
                b"AuthenticAMD" => Vendor::Amd,
                _ => Vendor::Other,
            }
        }
        #[cfg(not(target_arch = "x86_64"))]
        {
            Vendor::Other
        }
    }

    fn cpu_name() -> String {
        RegKey::predef(HKEY_LOCAL_MACHINE)
            .open_subkey(r"HARDWARE\DESCRIPTION\System\CentralProcessor\0")
            .and_then(|key| key.get_value::<String, _>("ProcessorNameString"))
            .unwrap_or_default()
    }

    fn pawnio_candidates() -> Vec<std::path::PathBuf> {
        let mut paths = Vec::new();
        if let Ok(exe) = std::env::current_exe() {
            if let Some(dir) = exe.parent() {
                paths.push(dir.join("PawnIOLib.dll"));
            }
        }
        if let Some(program_files) = std::env::var_os("ProgramFiles") {
            paths.push(std::path::PathBuf::from(program_files).join(r"PawnIO\PawnIOLib.dll"));
        }
        if let Some(program_files) = std::env::var_os("ProgramFiles(x86)") {
            paths.push(std::path::PathBuf::from(program_files).join(r"PawnIO\PawnIOLib.dll"));
        }
        paths
    }

    fn afterburner_cpu_temp() -> Option<f32> {
        let blob = read_mapping("MAHMSharedMemory", 32)?;
        if blob.len() < 32 || u32_at(&blob, 0)? != 0x4D41_484D {
            return None;
        }
        let version = u32_at(&blob, 4)?;
        if version < 0x0002_0000 {
            return None;
        }
        let header = u32_at(&blob, 8)? as usize;
        let count = u32_at(&blob, 12)? as usize;
        let entry = u32_at(&blob, 16)? as usize;
        let stamp = u32_at(&blob, 20)? as u64;
        if header < 32 || entry < 1324 || count == 0 || count > 4096 {
            return None;
        }
        let now = SystemTime::now().duration_since(UNIX_EPOCH).ok()?.as_secs();
        if now.abs_diff(stamp) > 15 {
            return None;
        }
        let need = header.checked_add(count.checked_mul(entry)?)?;
        if need > 8 * 1024 * 1024 {
            return None;
        }
        let blob = read_mapping("MAHMSharedMemory", need)?;
        let mut aggregate = None;
        let mut named = None;
        for index in 0..count {
            let base = header + index * entry;
            let name = cstr_at(&blob, base, 260);
            let value = f32_at(&blob, base + 1300)?;
            if !plausible_temp(value) {
                continue;
            }
            let gpu = u32_at(&blob, base + 1316)?;
            let source = u32_at(&blob, base + 1320)?;
            if source == 0x80 && gpu == u32::MAX {
                aggregate = Some(value);
                break;
            }
            if name.eq_ignore_ascii_case("CPU temperature") {
                named = Some(value);
            }
        }
        aggregate.or(named)
    }

    fn read_mapping(name: &str, size: usize) -> Option<Vec<u8>> {
        let wide = wide(name);
        let handle = unsafe { OpenFileMappingW(FILE_MAP_READ, 0, wide.as_ptr()) };
        if handle.is_null() {
            return None;
        }
        let view = unsafe { MapViewOfFile(handle, FILE_MAP_READ, 0, 0, size) };
        if view.Value.is_null() {
            unsafe {
                CloseHandle(handle);
            }
            return None;
        }
        let mut out = vec![0u8; size];
        unsafe {
            std::ptr::copy_nonoverlapping(view.Value.cast::<u8>(), out.as_mut_ptr(), size);
            UnmapViewOfFile(MEMORY_MAPPED_VIEW_ADDRESS { Value: view.Value });
            CloseHandle(handle);
        }
        Some(out)
    }

    fn u32_at(buf: &[u8], off: usize) -> Option<u32> {
        let bytes = buf.get(off..off + 4)?;
        Some(u32::from_le_bytes(bytes.try_into().ok()?))
    }

    fn f32_at(buf: &[u8], off: usize) -> Option<f32> {
        let bytes = buf.get(off..off + 4)?;
        Some(f32::from_le_bytes(bytes.try_into().ok()?))
    }

    fn cstr_at(buf: &[u8], off: usize, max: usize) -> String {
        let Some(slice) = buf.get(off..off + max) else {
            return String::new();
        };
        let end = slice.iter().position(|b| *b == 0).unwrap_or(slice.len());
        String::from_utf8_lossy(&slice[..end]).trim().to_string()
    }

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    pub fn thermal_zone_temp(samples: &[(String, f64)], tenths: bool) -> Option<f32> {
        let mut best = None;
        for (name, value) in samples {
            if !cpu_thermal_zone(name) {
                continue;
            }
            if let Some(temp) = kelvin_counter_to_c(*value, tenths) {
                best = Some(best.map_or(temp, |current: f32| current.max(temp)));
            }
        }
        best
    }
}

#[cfg(windows)]
pub use windows::{thermal_zone_temp, CpuTemp, ProcessorTemp};

#[cfg(not(windows))]
pub struct CpuTemp;

#[cfg(not(windows))]
impl CpuTemp {
    pub fn new() -> Self {
        Self
    }

    pub fn sample(&mut self) -> Option<f32> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::{decode_amd_tdie, decode_intel_temp, intel_tjmax, kelvin_counter_to_c};

    #[test]
    fn decodes_intel_package_temperature() {
        assert_eq!(intel_tjmax(100 << 16), Some(100));
        let status = 0x8000_0000 | (27 << 16);
        assert_eq!(decode_intel_temp(status, 100), Some(73.0));
        assert_eq!(decode_intel_temp(27 << 16, 100), None);
    }

    #[test]
    fn decodes_amd_tdie_temperature() {
        assert_eq!(
            decode_amd_tdie(320 << 21, "AMD Ryzen 7 7800X3D"),
            Some(40.0)
        );
        let ranged = (640u32 << 21) | 0x0008_0000;
        assert_eq!(decode_amd_tdie(ranged, "AMD Ryzen 7 7800X3D"), Some(31.0));
        assert_eq!(decode_amd_tdie(560 << 21, "AMD Ryzen 7 1800X"), Some(50.0));
    }

    #[test]
    fn converts_thermal_zone_kelvin() {
        assert_eq!(kelvin_counter_to_c(313.15, false), Some(40.0));
        assert_eq!(kelvin_counter_to_c(3131.5, true), Some(40.0));
    }
}
