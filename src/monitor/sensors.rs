//! 1 Hz 硬件传感器。读不到的项保持空，不再用占用率估算。

#[derive(Debug, Clone, Default)]
pub struct SensorSample {
    pub cpu_temp_c: Option<f32>,
    pub cpu_power_w: Option<f32>,
    pub gpu_load: Option<f32>,
    pub gpu_freq_mhz: Option<u32>,
    pub gpu_temp_c: Option<f32>,
    pub gpu_power_w: Option<f32>,
    pub gpu_vram_used_gb: Option<f32>,
    pub gpu_vram_total_gb: Option<f32>,
}

pub struct Sensors {
    #[cfg(windows)]
    inner: windows::Sensors,
}

impl Sensors {
    pub fn new() -> Self {
        Self {
            #[cfg(windows)]
            inner: windows::Sensors::new(),
        }
    }

    pub fn sample(&mut self, gpu_name: &str) -> SensorSample {
        #[cfg(windows)]
        {
            self.inner.sample(gpu_name)
        }
        #[cfg(not(windows))]
        {
            let _ = gpu_name;
            SensorSample::default()
        }
    }
}

fn plausible_temp(v: f32) -> bool {
    v.is_finite() && (1.0..=115.0).contains(&v)
}

fn plausible_power(v: f32) -> bool {
    v.is_finite() && (0.0..=800.0).contains(&v)
}

fn plausible_load(v: f32) -> bool {
    v.is_finite() && (0.0..=100.0).contains(&v)
}

#[cfg(windows)]
mod windows {
    use super::{plausible_load, plausible_power, plausible_temp, SensorSample};
    use crate::monitor::cpu_temp::{thermal_zone_temp, CpuTemp};
    use crate::monitor::gpu_vendor::GpuVendor;
    use std::time::{Duration, Instant};

    use libloading::Library;
    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
    use windows_sys::Win32::System::Memory::{
        MapViewOfFile, OpenFileMappingW, UnmapViewOfFile, FILE_MAP_READ, MEMORY_MAPPED_VIEW_ADDRESS,
    };
    use windows_sys::Win32::System::Performance::{
        PdhAddEnglishCounterW, PdhCloseQuery, PdhCollectQueryData, PdhGetFormattedCounterArrayW,
        PdhOpenQueryW, PDH_FMT_COUNTERVALUE_ITEM_W, PDH_FMT_DOUBLE, PDH_MORE_DATA,
    };

    pub struct Sensors {
        pdh: Option<Pdh>,
        gpu: GpuVendor,
        cpu_temp: CpuTemp,
        ryzen: Ryzen,
    }

    impl Sensors {
        pub fn new() -> Self {
            Self {
                pdh: Pdh::open(),
                gpu: GpuVendor::open(),
                cpu_temp: CpuTemp::new(),
                ryzen: Ryzen::new(),
            }
        }

        pub fn sample(&mut self, gpu_name: &str) -> SensorSample {
            let pdh = self.pdh.as_mut().map(Pdh::sample).unwrap_or_default();
            let gpu = self
                .gpu
                .sample(gpu_name, pdh.gpu_load, pdh.gpu_vram_used_gb);

            let cpu_temp_c = self
                .cpu_temp
                .sample()
                .or(gpu.cpu_temp_c)
                .or_else(hwinfo_cpu_temp)
                .or_else(coretemp_cpu_temp)
                .or(pdh.cpu_temp_c)
                .or_else(|| self.ryzen.temperature());

            let cpu_power_w = pdh.cpu_power_w.or(gpu.cpu_power_w);

            SensorSample {
                cpu_temp_c,
                cpu_power_w,
                gpu_load: gpu.load,
                gpu_freq_mhz: gpu.freq_mhz,
                gpu_temp_c: gpu.temp_c,
                gpu_power_w: gpu.power_w,
                gpu_vram_used_gb: gpu.vram_used_gb,
                gpu_vram_total_gb: gpu.vram_total_gb,
            }
        }
    }

    #[derive(Default)]
    struct PdhSample {
        cpu_power_w: Option<f32>,
        cpu_temp_c: Option<f32>,
        gpu_load: Option<f32>,
        gpu_vram_used_gb: Option<f32>,
    }

    struct Pdh {
        query: isize,
        energy: Option<isize>,
        gpu_engine: Option<isize>,
        gpu_mem: Option<isize>,
        thermal_precise: Option<isize>,
        thermal: Option<isize>,
    }

    impl Pdh {
        fn open() -> Option<Self> {
            let mut query = 0isize;
            let rc = unsafe { PdhOpenQueryW(std::ptr::null(), 0, &mut query) };
            if rc != 0 || query == 0 {
                return None;
            }
            let mut pdh = Self {
                query,
                energy: add_counter(query, r"\Energy Meter(*)\Power"),
                gpu_engine: add_counter(query, r"\GPU Engine(*)\Utilization Percentage"),
                gpu_mem: add_counter(query, r"\GPU Adapter Memory(*)\Dedicated Usage"),
                thermal_precise: add_counter(
                    query,
                    r"\Thermal Zone Information(*)\High Precision Temperature",
                ),
                thermal: add_counter(query, r"\Thermal Zone Information(*)\Temperature"),
            };
            // 利用率需要前后两次采样，先打一底。
            let _ = unsafe { PdhCollectQueryData(pdh.query) };
            if pdh.energy.is_none()
                && pdh.gpu_engine.is_none()
                && pdh.gpu_mem.is_none()
                && pdh.thermal_precise.is_none()
                && pdh.thermal.is_none()
            {
                pdh.close();
                return None;
            }
            Some(pdh)
        }

        fn sample(&mut self) -> PdhSample {
            if unsafe { PdhCollectQueryData(self.query) } != 0 {
                return PdhSample::default();
            }
            let energy = self.energy.map(counter_array).unwrap_or_default();
            let engines = self.gpu_engine.map(counter_array).unwrap_or_default();
            let memory = self.gpu_mem.map(counter_array).unwrap_or_default();
            let thermal_precise = self.thermal_precise.map(counter_array).unwrap_or_default();
            let thermal = self.thermal.map(counter_array).unwrap_or_default();
            let cpu_temp_c = thermal_zone_temp(&thermal_precise, true)
                .or_else(|| thermal_zone_temp(&thermal, false));

            let mut pkg_mw = 0.0;
            let mut pkg_n = 0;
            for (name, value) in &energy {
                if name.to_ascii_uppercase().ends_with("_PKG") && value.is_finite() && *value >= 0.0 {
                    pkg_mw += *value;
                    pkg_n += 1;
                }
            }
            let cpu_power_w = if pkg_n > 0 {
                let watts = (pkg_mw / 1000.0) as f32;
                plausible_power(watts).then_some(watts)
            } else {
                None
            };

            let mut best_luid = None;
            let mut best_bytes = 0.0;
            let mut used_bytes = None;
            for (name, value) in &memory {
                if !value.is_finite() || *value < 0.0 {
                    continue;
                }
                if *value >= best_bytes {
                    best_bytes = *value;
                    best_luid = luid_key(name);
                    used_bytes = Some(*value);
                }
            }
            let gpu_vram_used_gb = used_bytes
                .filter(|b| *b > 0.0)
                .map(|b| (b / (1024.0 * 1024.0 * 1024.0)) as f32);

            PdhSample {
                cpu_power_w,
                cpu_temp_c,
                gpu_load: gpu_load_from_engines(&engines, best_luid.as_deref()),
                gpu_vram_used_gb,
            }
        }

        fn close(&mut self) {
            if self.query != 0 {
                unsafe { PdhCloseQuery(self.query) };
                self.query = 0;
            }
        }
    }

    impl Drop for Pdh {
        fn drop(&mut self) {
            self.close();
        }
    }

    fn add_counter(query: isize, path: &str) -> Option<isize> {
        let wide = wide(path);
        let mut counter = 0isize;
        let rc = unsafe { PdhAddEnglishCounterW(query, wide.as_ptr(), 0, &mut counter) };
        (rc == 0 && counter != 0).then_some(counter)
    }

    fn counter_array(counter: isize) -> Vec<(String, f64)> {
        let mut size = 0u32;
        let mut count = 0u32;
        let rc = unsafe {
            PdhGetFormattedCounterArrayW(
                counter,
                PDH_FMT_DOUBLE,
                &mut size,
                &mut count,
                std::ptr::null_mut(),
            )
        };
        if rc != PDH_MORE_DATA || size == 0 {
            return Vec::new();
        }
        let mut buf = vec![0u8; size as usize];
        let rc = unsafe {
            PdhGetFormattedCounterArrayW(
                counter,
                PDH_FMT_DOUBLE,
                &mut size,
                &mut count,
                buf.as_mut_ptr().cast::<PDH_FMT_COUNTERVALUE_ITEM_W>(),
            )
        };
        if rc != 0 || count == 0 {
            return Vec::new();
        }
        let items = unsafe {
            std::slice::from_raw_parts(
                buf.as_ptr().cast::<PDH_FMT_COUNTERVALUE_ITEM_W>(),
                count as usize,
            )
        };
        let mut out = Vec::with_capacity(count as usize);
        for item in items {
            if item.szName.is_null() {
                continue;
            }
            let name = unsafe { wchar_to_string(item.szName) };
            let value = unsafe { item.FmtValue.Anonymous.doubleValue };
            // 0 = VALID_DATA，1 = NEW_DATA，两者都能用。
            if item.FmtValue.CStatus <= 1 {
                out.push((name, value));
            }
        }
        out
    }

    fn luid_key(name: &str) -> Option<String> {
        let lower = name.to_ascii_lowercase();
        let start = lower.find("luid_")?;
        let rest = &lower[start..];
        let phys = rest.find("_phys_")?;
        let after = &rest[phys + 6..];
        let end = after
            .find(|c: char| !c.is_ascii_digit())
            .unwrap_or(after.len());
        Some(rest[..phys + 6 + end].to_string())
    }

    fn gpu_load_from_engines(engines: &[(String, f64)], prefer_luid: Option<&str>) -> Option<f32> {
        use std::collections::HashMap;
        let mut sums: HashMap<(String, String), f64> = HashMap::new();
        for (name, value) in engines {
            if !value.is_finite() || *value < 0.0 {
                continue;
            }
            let Some(luid) = luid_key(name) else {
                continue;
            };
            if let Some(prefer) = prefer_luid {
                if luid != prefer {
                    continue;
                }
            }
            let lower = name.to_ascii_lowercase();
            let eng = lower
                .find("_eng_")
                .map(|i| lower[i..].to_string())
                .unwrap_or(lower);
            *sums.entry((luid, eng)).or_insert(0.0) += *value;
        }
        let mut best: Option<f64> = None;
        for sum in sums.values() {
            let capped = sum.min(100.0);
            best = Some(best.map_or(capped, |b| b.max(capped)));
        }
        best.map(|v| v as f32).filter(|v| plausible_load(*v))
    }


    struct Ryzen {
        _device: Option<Library>,
        _platform: Option<Library>,
        get_params: Option<unsafe extern "C" fn(*mut u8) -> i32>,
        next_try: Instant,
    }

    impl Ryzen {
        fn new() -> Self {
            Self {
                _device: None,
                _platform: None,
                get_params: None,
                next_try: Instant::now(),
            }
        }

        fn temperature(&mut self) -> Option<f32> {
            if self.get_params.is_none() {
                if Instant::now() < self.next_try {
                    return None;
                }
                self.next_try = Instant::now() + Duration::from_secs(15);
                self.try_load();
            }
            let get = self.get_params?;
            let mut buf = [0u8; 256];
            let rc = unsafe { get(buf.as_mut_ptr()) };
            if rc != 0 {
                self.get_params = None;
                self.next_try = Instant::now() + Duration::from_secs(15);
                return None;
            }
            // 本机 7800X3D 与较早的 Zen2 布局都把封装温度放在 0x14 的 f32。
            let pkg = f32::from_le_bytes(buf[0x14..0x18].try_into().ok()?);
            if plausible_temp(pkg) {
                return Some(pkg);
            }
            let die = f64::from_le_bytes(buf[0x78..0x80].try_into().ok()?) as f32;
            plausible_temp(die).then_some(die)
        }

        fn try_load(&mut self) {
            let candidates = [
                (
                    r"C:\Windows\System32\Device.dll",
                    r"C:\Windows\System32\Platform.dll",
                ),
                (
                    r"C:\Program Files\AMD\CNext\CNext\Device.dll",
                    r"C:\Program Files\AMD\CNext\CNext\Platform.dll",
                ),
                (
                    r"C:\Program Files\AMD\RyzenMaster\bin\Device.dll",
                    r"C:\Program Files\AMD\RyzenMaster\bin\Platform.dll",
                ),
            ];
            for (device, platform) in candidates {
                let Ok(device_lib) = (unsafe { Library::new(device) }) else {
                    continue;
                };
                let Ok(platform_lib) = (unsafe { Library::new(platform) }) else {
                    continue;
                };
                let Ok(symbol) =
                    (unsafe { platform_lib.get::<unsafe extern "C" fn(*mut u8) -> i32>(b"GetRmCpuParameters\0") })
                else {
                    continue;
                };
                self.get_params = Some(*symbol);
                self._device = Some(device_lib);
                self._platform = Some(platform_lib);
                return;
            }
        }
    }

    fn hwinfo_cpu_temp() -> Option<f32> {
        let header = read_mapping(r"Global\HWiNFO_SENS_SM2", 48)
            .or_else(|| read_mapping("HWiNFO_SENS_SM2", 48))?;
        if header.len() < 48 {
            return None;
        }
        let sensor_off = u32_at(&header, 20)? as usize;
        let sensor_size = u32_at(&header, 24)? as usize;
        let sensor_count = u32_at(&header, 28)? as usize;
        let reading_off = u32_at(&header, 32)? as usize;
        let reading_size = u32_at(&header, 36)? as usize;
        let reading_count = u32_at(&header, 40)? as usize;
        if sensor_size < 8 || reading_size < 32 || sensor_count > 4096 || reading_count > 8192 {
            return None;
        }
        let need = reading_off
            .saturating_add(reading_count.saturating_mul(reading_size))
            .max(sensor_off.saturating_add(sensor_count.saturating_mul(sensor_size)));
        if need == 0 || need > 8 * 1024 * 1024 {
            return None;
        }
        let blob = read_mapping(r"Global\HWiNFO_SENS_SM2", need)
            .or_else(|| read_mapping("HWiNFO_SENS_SM2", need))?;

        let mut best: Option<(i32, f32)> = None;
        for i in 0..reading_count {
            let base = reading_off + i * reading_size;
            if base + 32 > blob.len() {
                break;
            }
            let kind = u32_at(&blob, base)?;
            if kind != 1 {
                continue;
            }
            let sensor_index = u32_at(&blob, base + 4)? as usize;
            let label = cstr_at(&blob, base + 12, 128);
            let user = cstr_at(&blob, base + 140, 128);
            let value_off = if reading_size >= 316 { 284 } else { reading_size.saturating_sub(32) };
            let value = f64_at(&blob, base + value_off)?;
            let temp = value as f32;
            if !plausible_temp(temp) {
                continue;
            }
            let sensor_name = if sensor_index < sensor_count {
                let sbase = sensor_off + sensor_index * sensor_size;
                cstr_at(&blob, sbase + 8, 128)
            } else {
                String::new()
            };
            let hay = format!("{sensor_name} {label} {user}").to_ascii_lowercase();
            if !(hay.contains("cpu") || hay.contains("tctl") || hay.contains("tdie")) {
                continue;
            }
            let mut score = 1;
            if hay.contains("tctl") || hay.contains("tdie") {
                score += 8;
            }
            if hay.contains("package") {
                score += 6;
            }
            if hay.contains("cpu") {
                score += 3;
            }
            if best.map(|(s, _)| score > s).unwrap_or(true) {
                best = Some((score, temp));
            }
        }
        best.map(|(_, t)| t)
    }

    fn coretemp_cpu_temp() -> Option<f32> {
        let blob = read_mapping("CoreTempMappingObjectEx", 4096)
            .or_else(|| read_mapping("CoreTempMappingObject", 4096))?;
        // uiLoad[256] + uiTjMax[128] + uiCoreCnt + uiCPUCnt，然后是 fTemp[256]
        let core_cnt = u32_at(&blob, 256 * 4 + 128 * 4)? as usize;
        if core_cnt == 0 || core_cnt > 256 {
            return None;
        }
        let temp_off = 256 * 4 + 128 * 4 + 8;
        let fahrenheit = blob.get(temp_off + 256 * 4 + 4 + 4 + 4 + 4 + 100).copied()? != 0;
        let delta = blob
            .get(temp_off + 256 * 4 + 4 + 4 + 4 + 4 + 100 + 1)
            .copied()?
            != 0;
        let mut best = None;
        for i in 0..core_cnt {
            let mut temp = f32_at(&blob, temp_off + i * 4)?;
            if delta {
                let tj = u32_at(&blob, 256 * 4 + i * 4)? as f32;
                temp = tj - temp;
            }
            if fahrenheit {
                temp = (temp - 32.0) / 1.8;
            }
            if plausible_temp(temp) {
                best = Some(best.map_or(temp, |b: f32| b.max(temp)));
            }
        }
        best
    }

    fn read_mapping(name: &str, size: usize) -> Option<Vec<u8>> {
        let wide = wide(name);
        let handle = unsafe { OpenFileMappingW(FILE_MAP_READ, 0, wide.as_ptr()) };
        if handle.is_null() {
            return None;
        }
        let view = unsafe { MapViewOfFile(handle, FILE_MAP_READ, 0, 0, size) };
        if view.Value.is_null() {
            unsafe { CloseHandle(handle) };
            return None;
        }
        let mut out = vec![0u8; size];
        unsafe {
            std::ptr::copy_nonoverlapping(view.Value.cast::<u8>(), out.as_mut_ptr(), size);
            UnmapViewOfFile(MEMORY_MAPPED_VIEW_ADDRESS { Value: view.Value });
            CloseHandle(handle as HANDLE);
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

    fn f64_at(buf: &[u8], off: usize) -> Option<f64> {
        let bytes = buf.get(off..off + 8)?;
        Some(f64::from_le_bytes(bytes.try_into().ok()?))
    }

    fn cstr_at(buf: &[u8], off: usize, max: usize) -> String {
        let Some(slice) = buf.get(off..off + max) else {
            return String::new();
        };
        c_buf_to_string(slice)
    }

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    unsafe fn wchar_to_string(ptr: *const u16) -> String {
        let mut len = 0usize;
        while *ptr.add(len) != 0 {
            len += 1;
            if len > 2048 {
                break;
            }
        }
        String::from_utf16_lossy(std::slice::from_raw_parts(ptr, len))
    }

    fn c_buf_to_string(buf: &[u8]) -> String {
        let end = buf.iter().position(|b| *b == 0).unwrap_or(buf.len());
        String::from_utf8_lossy(&buf[..end]).trim().to_string()
    }
}
