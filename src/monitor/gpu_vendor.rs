//! GPU 厂商库读数。按界面正在显示的显卡选择 AMD ADL、NVIDIA NVML 或 Intel IGCL。
//! 读不到的项保持空，不用别的显卡的数字顶上。

use std::ffi::c_void;

use libloading::os::windows::{Library as WinLibrary, LOAD_LIBRARY_SEARCH_SYSTEM32};
use libloading::Library;
use winreg::enums::HKEY_LOCAL_MACHINE;
use winreg::RegKey;

const ADL_MAX_PATH: usize = 256;
const ADL_OK: i32 = 0;
const ADL_VENDOR_AMD: i32 = 1002;
const PMLOG_CLK_GFXCLK: usize = 1;
const PMLOG_TEMPERATURE_EDGE: usize = 8;
const PMLOG_INFO_ACTIVITY_GFX: usize = 19;
const PMLOG_ASIC_POWER: usize = 23;
const PMLOG_TEMPERATURE_HOTSPOT: usize = 27;
const PMLOG_TEMPERATURE_GFX: usize = 28;
const PMLOG_GFX_POWER: usize = 30;
const PMLOG_TEMPERATURE_CPU: usize = 32;
const PMLOG_CPU_POWER: usize = 33;
const PMLOG_BOARD_POWER: usize = 73;
const PMLOG_MAX_SENSORS: usize = 256;
const OD6_TOTAL_POWER: i32 = 0;

const NVML_SUCCESS: i32 = 0;
const NVML_TEMPERATURE_GPU: u32 = 0;
const NVML_CLOCK_GRAPHICS: u32 = 0;

const CTL_SUCCESS: i32 = 0;
const CTL_UNSUPPORTED_VERSION: i32 = 0x4000_0009;
const CTL_INVALID_SIZE: i32 = 0x4000_000f;
const CTL_INIT_LEVEL_ZERO: u32 = 1;
const CTL_DEVICE_GRAPHICS: i32 = 1;
const CTL_ADAPTER_INTEGRATED: u32 = 1;
const CTL_MEM_DEVICE: i32 = 1;
const CTL_UNITS_MHZ: i32 = 0;
const CTL_UNITS_CELSIUS: i32 = 5;
const CTL_UNITS_JOULES: i32 = 6;
const CTL_UNITS_SECONDS: i32 = 7;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Vendor {
    Amd,
    Nvidia,
    Intel,
    Unknown,
}

#[derive(Default)]
pub struct GpuBits {
    pub load: Option<f32>,
    pub freq_mhz: Option<u32>,
    pub temp_c: Option<f32>,
    pub power_w: Option<f32>,
    pub vram_used_gb: Option<f32>,
    pub vram_total_gb: Option<f32>,
    pub cpu_temp_c: Option<f32>,
    pub cpu_power_w: Option<f32>,
}

pub struct GpuVendor {
    adl: Option<Adl>,
    nvml: Option<Nvml>,
    igcl: Option<Igcl>,
}

impl GpuVendor {
    pub fn open() -> Self {
        Self {
            adl: Adl::open(),
            nvml: Nvml::open(),
            igcl: Igcl::open(),
        }
    }

    pub fn sample(
        &mut self,
        gpu_name: &str,
        pdh_load: Option<f32>,
        pdh_vram_used_gb: Option<f32>,
    ) -> GpuBits {
        let mut bits = match vendor_of(gpu_name) {
            Vendor::Amd => self.adl.as_mut().and_then(|adl| adl.sample(gpu_name)),
            Vendor::Nvidia => self.nvml.as_mut().and_then(|nvml| nvml.sample(gpu_name)),
            Vendor::Intel => self.igcl.as_mut().and_then(|igcl| igcl.sample(gpu_name)),
            Vendor::Unknown => self.sample_any(gpu_name),
        }
        .unwrap_or_default();

        if bits.load.is_none() {
            bits.load = pdh_load.filter(|v| plausible_load(*v));
        }
        if bits.vram_used_gb.is_none() {
            bits.vram_used_gb = pdh_vram_used_gb.filter(|v| v.is_finite() && *v >= 0.0);
        }
        if bits.vram_total_gb.is_none() {
            bits.vram_total_gb = registry_vram_total(gpu_name);
        }
        bits
    }

    fn sample_any(&mut self, gpu_name: &str) -> Option<GpuBits> {
        let mut best: Option<GpuBits> = None;
        let mut consider = |sample: Option<GpuBits>| {
            let Some(sample) = sample else {
                return;
            };
            let replace = match &best {
                None => true,
                Some(current) => score(&sample) > score(current),
            };
            if replace {
                best = Some(sample);
            }
        };
        consider(self.adl.as_mut().and_then(|adl| adl.sample(gpu_name)));
        consider(self.nvml.as_mut().and_then(|nvml| nvml.sample(gpu_name)));
        consider(self.igcl.as_mut().and_then(|igcl| igcl.sample(gpu_name)));
        best
    }
}

fn score(bits: &GpuBits) -> i32 {
    let mut score = 0;
    if bits.temp_c.is_some() {
        score += 40;
    }
    if bits.power_w.is_some() {
        score += 20;
    }
    if bits.vram_total_gb.unwrap_or(0.0) >= 2.0 {
        score += 20;
    }
    if bits.load.is_some() {
        score += 5;
    }
    score
}

fn vendor_of(name: &str) -> Vendor {
    let name = name.to_ascii_uppercase();
    if name.contains("NVIDIA")
        || name.contains("GEFORCE")
        || name.contains("RTX")
        || name.contains("GTX")
        || name.contains("QUADRO")
    {
        Vendor::Nvidia
    } else if name.contains("RADEON") || name.contains("AMD") {
        Vendor::Amd
    } else if name.contains("INTEL") || name.contains(" ARC") || name.starts_with("ARC ") {
        Vendor::Intel
    } else {
        Vendor::Unknown
    }
}

fn names_match(want: &str, got: &str) -> bool {
    let want = normalize_name(want);
    let got = normalize_name(got);
    if want.is_empty() || want == "—" || got.is_empty() {
        return false;
    }
    got.contains(&want) || want.contains(&got)
}

fn normalize_name(name: &str) -> String {
    name.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_ascii_lowercase()
}

fn load_system32(name: &str) -> Option<Library> {
    let library = unsafe { WinLibrary::load_with_flags(name, LOAD_LIBRARY_SEARCH_SYSTEM32) }.ok()?;
    Some(Library::from(library))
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

fn plausible_freq(v: u32) -> bool {
    v <= 5000
}

fn bytes_to_gb(bytes: u64) -> f32 {
    bytes as f32 / (1024.0 * 1024.0 * 1024.0)
}

fn c_buf_to_string(buf: &[u8]) -> String {
    let end = buf.iter().position(|b| *b == 0).unwrap_or(buf.len());
    String::from_utf8_lossy(&buf[..end]).trim().to_string()
}

fn registry_vram_total(gpu_name: &str) -> Option<f32> {
    const DISPLAY_CLASS: &str =
        r"SYSTEM\CurrentControlSet\Control\Class\{4d36e968-e325-11ce-bfc1-08002be10318}";
    let class = RegKey::predef(HKEY_LOCAL_MACHINE)
        .open_subkey(DISPLAY_CLASS)
        .ok()?;
    for key in class.enum_keys().filter_map(|key| key.ok()) {
        if key.len() != 4 || !key.chars().all(|c| c.is_ascii_hexdigit()) {
            continue;
        }
        let Ok(sub) = class.open_subkey(&key) else {
            continue;
        };
        let Ok(desc) = sub.get_value::<String, _>("DriverDesc") else {
            continue;
        };
        if !names_match(gpu_name, desc.trim()) {
            continue;
        }
        let Ok(bytes) = sub
            .get_value::<u64, _>("HardwareInformation.qwMemorySize")
            .or_else(|_| {
                sub.get_value::<u32, _>("HardwareInformation.MemorySize")
                    .map(|v| v as u64)
            })
        else {
            continue;
        };
        if bytes > 0 {
            return Some(bytes_to_gb(bytes));
        }
    }
    None
}

struct Adl {
    _lib: Library,
    context: *mut c_void,
    destroy: unsafe extern "system" fn(*mut c_void) -> i32,
    num_adapters: unsafe extern "system" fn(*mut c_void, *mut i32) -> i32,
    adapter_info: unsafe extern "system" fn(*mut c_void, *mut AdapterInfo, i32) -> i32,
    pmlog: Option<unsafe extern "system" fn(*mut c_void, i32, *mut PmLog) -> i32>,
    temperature: Option<unsafe extern "system" fn(*mut c_void, i32, i32, *mut AdlTemperature) -> i32>,
    activity: Option<unsafe extern "system" fn(*mut c_void, i32, *mut AdlActivity) -> i32>,
    od6_power: Option<unsafe extern "system" fn(*mut c_void, i32, i32, *mut i32) -> i32>,
    vram_used: Option<unsafe extern "system" fn(*mut c_void, i32, *mut i32) -> i32>,
    memory_info: Option<unsafe extern "system" fn(*mut c_void, i32, *mut AdlMemoryInfo) -> i32>,
    adapter_index: Option<i32>,
    adapter_name: String,
}

impl Adl {
    fn open() -> Option<Self> {
        let lib = load_system32("atiadlxx.dll").or_else(|| load_system32("atiadlxy.dll"))?;
        unsafe {
            let create: libloading::Symbol<
                unsafe extern "system" fn(
                    unsafe extern "system" fn(i32) -> *mut c_void,
                    i32,
                    *mut *mut c_void,
                ) -> i32,
            > = lib.get(b"ADL2_Main_Control_Create\0").ok()?;
            let destroy = *lib
                .get::<unsafe extern "system" fn(*mut c_void) -> i32>(b"ADL2_Main_Control_Destroy\0")
                .ok()?;
            let num_adapters = *lib
                .get::<unsafe extern "system" fn(*mut c_void, *mut i32) -> i32>(
                    b"ADL2_Adapter_NumberOfAdapters_Get\0",
                )
                .ok()?;
            let adapter_info = *lib
                .get::<unsafe extern "system" fn(*mut c_void, *mut AdapterInfo, i32) -> i32>(
                    b"ADL2_Adapter_AdapterInfo_Get\0",
                )
                .ok()?;
            let pmlog = lib
                .get::<unsafe extern "system" fn(*mut c_void, i32, *mut PmLog) -> i32>(
                    b"ADL2_New_QueryPMLogData_Get\0",
                )
                .ok()
                .map(|symbol| *symbol);
            let temperature = lib
                .get::<unsafe extern "system" fn(*mut c_void, i32, i32, *mut AdlTemperature) -> i32>(
                    b"ADL2_Overdrive5_Temperature_Get\0",
                )
                .ok()
                .map(|symbol| *symbol);
            let activity = lib
                .get::<unsafe extern "system" fn(*mut c_void, i32, *mut AdlActivity) -> i32>(
                    b"ADL2_Overdrive5_CurrentActivity_Get\0",
                )
                .ok()
                .map(|symbol| *symbol);
            let od6_power = lib
                .get::<unsafe extern "system" fn(*mut c_void, i32, i32, *mut i32) -> i32>(
                    b"ADL2_Overdrive6_CurrentPower_Get\0",
                )
                .ok()
                .map(|symbol| *symbol);
            if pmlog.is_none() && temperature.is_none() && activity.is_none() {
                return None;
            }
            let vram_used = lib
                .get::<unsafe extern "system" fn(*mut c_void, i32, *mut i32) -> i32>(
                    b"ADL2_Adapter_DedicatedVRAMUsage_Get\0",
                )
                .ok()
                .map(|symbol| *symbol);
            let memory_info = lib
                .get::<unsafe extern "system" fn(*mut c_void, i32, *mut AdlMemoryInfo) -> i32>(
                    b"ADL2_Adapter_MemoryInfo_Get\0",
                )
                .ok()
                .map(|symbol| *symbol);

            let mut context = std::ptr::null_mut();
            if create(adl_alloc, 1, &mut context) != ADL_OK || context.is_null() {
                return None;
            }
            Some(Self {
                _lib: lib,
                context,
                destroy,
                num_adapters,
                adapter_info,
                pmlog,
                temperature,
                activity,
                od6_power,
                vram_used,
                memory_info,
                adapter_index: None,
                adapter_name: String::new(),
            })
        }
    }

    fn sample(&mut self, gpu_name: &str) -> Option<GpuBits> {
        let index = self.pick_adapter(gpu_name)?;
        let mut bits = GpuBits::default();
        let mut discrete = false;

        if let Some(get) = self.memory_info {
            let mut info = AdlMemoryInfo {
                memory_size: 0,
                memory_type: [0; ADL_MAX_PATH],
                bandwidth: 0,
            };
            if unsafe { get(self.context, index, &mut info) } == ADL_OK && info.memory_size > 0 {
                bits.vram_total_gb = Some(bytes_to_gb(info.memory_size as u64));
                discrete = info.memory_size >= 2 * 1024 * 1024 * 1024;
            }
        }
        if let Some(get) = self.vram_used {
            let mut mb = 0i32;
            if unsafe { get(self.context, index, &mut mb) } == ADL_OK && mb >= 0 {
                bits.vram_used_gb = Some(mb as f32 / 1024.0);
            }
        }

        if let Some(query) = self.pmlog {
            let mut log = PmLog {
                size: std::mem::size_of::<PmLog>() as i32,
                sensors: [AdlSensor {
                    supported: 0,
                    value: 0,
                }; PMLOG_MAX_SENSORS],
            };
            if unsafe { query(self.context, index, &mut log) } == ADL_OK {
                bits.temp_c = sensor_temp(&log, PMLOG_TEMPERATURE_EDGE)
                    .or_else(|| sensor_temp(&log, PMLOG_TEMPERATURE_GFX))
                    .or_else(|| sensor_temp(&log, PMLOG_TEMPERATURE_HOTSPOT));
                bits.power_w = if discrete {
                    sensor_power(&log, PMLOG_BOARD_POWER)
                        .or_else(|| sensor_power(&log, PMLOG_ASIC_POWER))
                        .or_else(|| sensor_power(&log, PMLOG_GFX_POWER))
                } else {
                    sensor_power(&log, PMLOG_GFX_POWER).or_else(|| sensor_power(&log, PMLOG_ASIC_POWER))
                };
                bits.load = sensor_value(&log, PMLOG_INFO_ACTIVITY_GFX)
                    .map(|v| v as f32)
                    .filter(|v| plausible_load(*v));
                bits.freq_mhz = sensor_value(&log, PMLOG_CLK_GFXCLK)
                    .and_then(|v| u32::try_from(v).ok())
                    .filter(|v| plausible_freq(*v));
                bits.cpu_temp_c = sensor_temp(&log, PMLOG_TEMPERATURE_CPU);
                bits.cpu_power_w = sensor_power(&log, PMLOG_CPU_POWER);
            }
        }

        if bits.temp_c.is_none() {
            if let Some(get) = self.temperature {
                let mut temp = AdlTemperature {
                    size: std::mem::size_of::<AdlTemperature>() as i32,
                    millidegrees: 0,
                };
                if unsafe { get(self.context, index, 0, &mut temp) } == ADL_OK {
                    let celsius = temp.millidegrees as f32 / 1000.0;
                    bits.temp_c = plausible_temp(celsius).then_some(celsius);
                }
            }
        }
        if let Some(get) = self.activity {
            let mut activity = AdlActivity {
                size: std::mem::size_of::<AdlActivity>() as i32,
                engine_clock: 0,
                memory_clock: 0,
                vddc: 0,
                activity_percent: 0,
                performance_level: 0,
                bus_speed: 0,
                bus_lanes: 0,
                max_bus_lanes: 0,
                reserved: 0,
            };
            if unsafe { get(self.context, index, &mut activity) } == ADL_OK {
                if bits.freq_mhz.is_none() && activity.engine_clock > 0 {
                    let mhz = (activity.engine_clock / 100) as u32;
                    bits.freq_mhz = plausible_freq(mhz).then_some(mhz);
                }
                if bits.load.is_none() {
                    let load = activity.activity_percent as f32;
                    bits.load = plausible_load(load).then_some(load);
                }
            }
        }
        if bits.power_w.is_none() && discrete {
            if let Some(get) = self.od6_power {
                let mut raw = 0i32;
                if unsafe { get(self.context, index, OD6_TOTAL_POWER, &mut raw) } == ADL_OK && raw >= 0
                {
                    let watts = raw as f32 / 256.0;
                    bits.power_w = plausible_power(watts).then_some(watts);
                }
            }
        }

        if bits.temp_c.is_none()
            && bits.power_w.is_none()
            && bits.load.is_none()
            && bits.freq_mhz.is_none()
            && bits.vram_total_gb.is_none()
        {
            self.adapter_index = None;
            return None;
        }
        Some(bits)
    }

    fn pick_adapter(&mut self, gpu_name: &str) -> Option<i32> {
        if let Some(index) = self.adapter_index {
            if self.adapter_name.is_empty() || names_match(gpu_name, &self.adapter_name) {
                return Some(index);
            }
            self.adapter_index = None;
        }
        let mut count = 0i32;
        if unsafe { (self.num_adapters)(self.context, &mut count) } != ADL_OK || count <= 0 {
            return None;
        }
        let mut infos = vec![
            AdapterInfo {
                size: std::mem::size_of::<AdapterInfo>() as i32,
                adapter_index: 0,
                udid: [0; ADL_MAX_PATH],
                bus: 0,
                device: 0,
                function: 0,
                vendor_id: 0,
                adapter_name: [0; ADL_MAX_PATH],
                display_name: [0; ADL_MAX_PATH],
                present: 0,
                exist: 0,
                driver_path: [0; ADL_MAX_PATH],
                driver_path_ext: [0; ADL_MAX_PATH],
                pnp: [0; ADL_MAX_PATH],
                os_display_index: 0,
            };
            count as usize
        ];
        let bytes = (infos.len() * std::mem::size_of::<AdapterInfo>()) as i32;
        if unsafe { (self.adapter_info)(self.context, infos.as_mut_ptr(), bytes) } != ADL_OK {
            return None;
        }

        let mut best: Option<(i32, i32, String)> = None;
        let mut seen_bus = Vec::new();
        for info in &infos {
            if (info.present == 0 && info.exist == 0)
                || (info.vendor_id != ADL_VENDOR_AMD && info.vendor_id != 0x1002)
            {
                continue;
            }
            let bus_key = (info.bus, info.device, info.function);
            if seen_bus.contains(&bus_key) {
                continue;
            }
            seen_bus.push(bus_key);

            let name = c_buf_to_string(&info.adapter_name);
            let mut vram = 0i64;
            if let Some(get) = self.memory_info {
                let mut mem = AdlMemoryInfo {
                    memory_size: 0,
                    memory_type: [0; ADL_MAX_PATH],
                    bandwidth: 0,
                };
                if unsafe { get(self.context, info.adapter_index, &mut mem) } == ADL_OK {
                    vram = mem.memory_size;
                }
            }
            let mut score = 0;
            if info.present != 0 {
                score += 20;
            }
            if vram >= 2 * 1024 * 1024 * 1024 {
                score += 40;
            }
            if names_match(gpu_name, &name) {
                score += 100;
            }
            if best.as_ref().map(|(_, old, _)| score > *old).unwrap_or(true) {
                best = Some((info.adapter_index, score, name));
            }
        }
        if let Some((index, _, name)) = best {
            self.adapter_index = Some(index);
            self.adapter_name = name;
        }
        self.adapter_index
    }
}

impl Drop for Adl {
    fn drop(&mut self) {
        if !self.context.is_null() {
            unsafe { (self.destroy)(self.context) };
            self.context = std::ptr::null_mut();
        }
    }
}

fn sensor_value(log: &PmLog, id: usize) -> Option<i32> {
    let sensor = log.sensors.get(id)?;
    (sensor.supported != 0).then_some(sensor.value)
}

fn sensor_temp(log: &PmLog, id: usize) -> Option<f32> {
    let v = sensor_value(log, id)? as f32;
    plausible_temp(v).then_some(v)
}

fn sensor_power(log: &PmLog, id: usize) -> Option<f32> {
    let v = sensor_value(log, id)? as f32;
    plausible_power(v).then_some(v)
}

#[repr(C)]
#[derive(Clone, Copy)]
struct AdapterInfo {
    size: i32,
    adapter_index: i32,
    udid: [u8; ADL_MAX_PATH],
    bus: i32,
    device: i32,
    function: i32,
    vendor_id: i32,
    adapter_name: [u8; ADL_MAX_PATH],
    display_name: [u8; ADL_MAX_PATH],
    present: i32,
    exist: i32,
    driver_path: [u8; ADL_MAX_PATH],
    driver_path_ext: [u8; ADL_MAX_PATH],
    pnp: [u8; ADL_MAX_PATH],
    os_display_index: i32,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct AdlSensor {
    supported: i32,
    value: i32,
}

#[repr(C)]
struct PmLog {
    size: i32,
    sensors: [AdlSensor; PMLOG_MAX_SENSORS],
}

#[repr(C)]
struct AdlMemoryInfo {
    memory_size: i64,
    memory_type: [u8; ADL_MAX_PATH],
    bandwidth: i64,
}

#[repr(C)]
struct AdlTemperature {
    size: i32,
    millidegrees: i32,
}

#[repr(C)]
struct AdlActivity {
    size: i32,
    engine_clock: i32,
    memory_clock: i32,
    vddc: i32,
    activity_percent: i32,
    performance_level: i32,
    bus_speed: i32,
    bus_lanes: i32,
    max_bus_lanes: i32,
    reserved: i32,
}

unsafe extern "system" fn adl_alloc(size: i32) -> *mut c_void {
    if size <= 0 {
        return std::ptr::null_mut();
    }
    malloc(size as usize)
}

extern "C" {
    fn malloc(size: usize) -> *mut c_void;
}

struct Nvml {
    _lib: Library,
    shutdown: unsafe extern "C" fn() -> i32,
    devices: Vec<NvmlDevice>,
}

struct NvmlDevice {
    handle: *mut c_void,
    name: String,
    utilization: unsafe extern "C" fn(*mut c_void, *mut NvmlUtilization) -> i32,
    temperature: unsafe extern "C" fn(*mut c_void, u32, *mut u32) -> i32,
    power: Option<unsafe extern "C" fn(*mut c_void, *mut u32) -> i32>,
    clock: Option<unsafe extern "C" fn(*mut c_void, u32, *mut u32) -> i32>,
    memory: Option<unsafe extern "C" fn(*mut c_void, *mut NvmlMemory) -> i32>,
}

impl Nvml {
    fn open() -> Option<Self> {
        let lib = load_system32("nvml.dll")?;
        unsafe {
            let init = *lib
                .get::<unsafe extern "C" fn() -> i32>(b"nvmlInit_v2\0")
                .or_else(|_| lib.get::<unsafe extern "C" fn() -> i32>(b"nvmlInit\0"))
                .ok()?;
            let shutdown = *lib
                .get::<unsafe extern "C" fn() -> i32>(b"nvmlShutdown\0")
                .ok()?;
            if init() != NVML_SUCCESS {
                return None;
            }
            let count_fn = lib
                .get::<unsafe extern "C" fn(*mut u32) -> i32>(b"nvmlDeviceGetCount_v2\0")
                .or_else(|_| lib.get::<unsafe extern "C" fn(*mut u32) -> i32>(b"nvmlDeviceGetCount\0"))
                .ok()
                .map(|symbol| *symbol);
            let handle_fn = lib
                .get::<unsafe extern "C" fn(u32, *mut *mut c_void) -> i32>(
                    b"nvmlDeviceGetHandleByIndex_v2\0",
                )
                .or_else(|_| {
                    lib.get::<unsafe extern "C" fn(u32, *mut *mut c_void) -> i32>(
                        b"nvmlDeviceGetHandleByIndex\0",
                    )
                })
                .ok()
                .map(|symbol| *symbol);
            let (Some(count_fn), Some(handle_fn)) = (count_fn, handle_fn) else {
                shutdown();
                return None;
            };
            let mut count = 0u32;
            if count_fn(&mut count) != NVML_SUCCESS || count == 0 {
                shutdown();
                return None;
            }
            let utilization = *lib
                .get::<unsafe extern "C" fn(*mut c_void, *mut NvmlUtilization) -> i32>(
                    b"nvmlDeviceGetUtilizationRates\0",
                )
                .ok()?;
            let temperature = *lib
                .get::<unsafe extern "C" fn(*mut c_void, u32, *mut u32) -> i32>(
                    b"nvmlDeviceGetTemperature\0",
                )
                .ok()?;
            let power = lib
                .get::<unsafe extern "C" fn(*mut c_void, *mut u32) -> i32>(b"nvmlDeviceGetPowerUsage\0")
                .ok()
                .map(|symbol| *symbol);
            let clock = lib
                .get::<unsafe extern "C" fn(*mut c_void, u32, *mut u32) -> i32>(
                    b"nvmlDeviceGetClockInfo\0",
                )
                .ok()
                .map(|symbol| *symbol);
            let memory = lib
                .get::<unsafe extern "C" fn(*mut c_void, *mut NvmlMemory) -> i32>(
                    b"nvmlDeviceGetMemoryInfo\0",
                )
                .ok()
                .map(|symbol| *symbol);
            let name_fn = lib
                .get::<unsafe extern "C" fn(*mut c_void, *mut u8, u32) -> i32>(b"nvmlDeviceGetName\0")
                .ok()
                .map(|symbol| *symbol);

            let mut devices = Vec::new();
            for index in 0..count {
                let mut handle = std::ptr::null_mut();
                if handle_fn(index, &mut handle) != NVML_SUCCESS || handle.is_null() {
                    continue;
                }
                let mut name = String::new();
                if let Some(get_name) = name_fn {
                    let mut buf = [0u8; 96];
                    if get_name(handle, buf.as_mut_ptr(), buf.len() as u32) == NVML_SUCCESS {
                        name = c_buf_to_string(&buf);
                    }
                }
                devices.push(NvmlDevice {
                    handle,
                    name,
                    utilization,
                    temperature,
                    power,
                    clock,
                    memory,
                });
            }
            if devices.is_empty() {
                shutdown();
                return None;
            }
            Some(Self {
                _lib: lib,
                shutdown,
                devices,
            })
        }
    }

    fn sample(&mut self, gpu_name: &str) -> Option<GpuBits> {
        let device = self.pick(gpu_name)?;
        let mut bits = GpuBits::default();
        let mut util = NvmlUtilization { gpu: 0, memory: 0 };
        if unsafe { (device.utilization)(device.handle, &mut util) } == NVML_SUCCESS {
            let load = util.gpu as f32;
            bits.load = plausible_load(load).then_some(load);
        }
        let mut temp = 0u32;
        if unsafe { (device.temperature)(device.handle, NVML_TEMPERATURE_GPU, &mut temp) }
            == NVML_SUCCESS
        {
            let celsius = temp as f32;
            bits.temp_c = plausible_temp(celsius).then_some(celsius);
        }
        if let Some(get) = device.power {
            let mut mw = 0u32;
            if unsafe { get(device.handle, &mut mw) } == NVML_SUCCESS {
                let watts = mw as f32 / 1000.0;
                bits.power_w = plausible_power(watts).then_some(watts);
            }
        }
        if let Some(get) = device.clock {
            let mut mhz = 0u32;
            if unsafe { get(device.handle, NVML_CLOCK_GRAPHICS, &mut mhz) } == NVML_SUCCESS
                && plausible_freq(mhz)
            {
                bits.freq_mhz = Some(mhz);
            }
        }
        if let Some(get) = device.memory {
            let mut mem = NvmlMemory {
                total: 0,
                free: 0,
                used: 0,
            };
            if unsafe { get(device.handle, &mut mem) } == NVML_SUCCESS {
                if mem.total > 0 {
                    bits.vram_total_gb = Some(bytes_to_gb(mem.total));
                }
                bits.vram_used_gb = Some(bytes_to_gb(mem.used));
            }
        }
        Some(bits)
    }

    fn pick(&self, gpu_name: &str) -> Option<&NvmlDevice> {
        if let Some(device) = self
            .devices
            .iter()
            .find(|device| names_match(gpu_name, &device.name))
        {
            return Some(device);
        }
        if vendor_of(gpu_name) == Vendor::Nvidia || vendor_of(gpu_name) == Vendor::Unknown {
            return self.devices.iter().max_by_key(|device| {
                let mut mem = NvmlMemory {
                    total: 0,
                    free: 0,
                    used: 0,
                };
                if let Some(get) = device.memory {
                    let _ = unsafe { get(device.handle, &mut mem) };
                }
                mem.total
            });
        }
        None
    }
}

impl Drop for Nvml {
    fn drop(&mut self) {
        unsafe { (self.shutdown)() };
    }
}

#[repr(C)]
struct NvmlUtilization {
    gpu: u32,
    memory: u32,
}

#[repr(C)]
struct NvmlMemory {
    total: u64,
    free: u64,
    used: u64,
}

struct Igcl {
    lib: Option<Library>,
    api: *mut c_void,
    close: unsafe extern "C" fn(*mut c_void) -> i32,
    telemetry: Option<unsafe extern "C" fn(*mut c_void, *mut CtlTelemetry) -> i32>,
    enum_memory: Option<unsafe extern "C" fn(*mut c_void, *mut u32, *mut *mut c_void) -> i32>,
    memory_props: Option<unsafe extern "C" fn(*mut c_void, *mut CtlMemProps) -> i32>,
    memory_state: Option<unsafe extern "C" fn(*mut c_void, *mut CtlMemState) -> i32>,
    power_energy: Option<unsafe extern "C" fn(*mut c_void, *mut CtlEnergy) -> i32>,
    devices: Vec<IgclDevice>,
}

struct IgclDevice {
    handle: *mut c_void,
    name: String,
    integrated: bool,
    telemetry_version: u8,
    previous: Option<EnergyStamp>,
    domain_previous: Option<(u64, u64)>,
    power_domain: Option<*mut c_void>,
}

#[derive(Clone, Copy)]
struct EnergyStamp {
    joules: f64,
    seconds: f64,
    busy_seconds: Option<f64>,
}

impl Igcl {
    fn open() -> Option<Self> {
        let lib = load_system32("ControlLib.dll")?;
        unsafe {
            let init: libloading::Symbol<
                unsafe extern "C" fn(*mut CtlInit, *mut *mut c_void) -> i32,
            > = lib.get(b"ctlInit\0").ok()?;
            let close = *lib
                .get::<unsafe extern "C" fn(*mut c_void) -> i32>(b"ctlClose\0")
                .ok()?;
            let enumerate = *lib
                .get::<unsafe extern "C" fn(*mut c_void, *mut u32, *mut *mut c_void) -> i32>(
                    b"ctlEnumerateDevices\0",
                )
                .ok()?;
            let properties = *lib
                .get::<unsafe extern "C" fn(*mut c_void, *mut CtlDeviceProps) -> i32>(
                    b"ctlGetDeviceProperties\0",
                )
                .ok()?;
            let mut args = CtlInit {
                size: std::mem::size_of::<CtlInit>() as u32,
                version: 0,
                app_version: (1 << 16) | 1,
                flags: CTL_INIT_LEVEL_ZERO,
                supported: 0,
                uid: [0; 4],
            };
            let mut api = std::ptr::null_mut();
            if init(&mut args, &mut api) != CTL_SUCCESS || api.is_null() {
                return None;
            }
            let mut count = 0u32;
            if enumerate(api, &mut count, std::ptr::null_mut()) != CTL_SUCCESS
                || !(1..=16).contains(&count)
            {
                close(api);
                return None;
            }
            let mut handles = vec![std::ptr::null_mut(); count as usize];
            if enumerate(api, &mut count, handles.as_mut_ptr()) != CTL_SUCCESS {
                close(api);
                return None;
            }
            let telemetry = lib
                .get::<unsafe extern "C" fn(*mut c_void, *mut CtlTelemetry) -> i32>(
                    b"ctlPowerTelemetryGet\0",
                )
                .ok()
                .map(|symbol| *symbol);
            let enum_memory = lib
                .get::<unsafe extern "C" fn(*mut c_void, *mut u32, *mut *mut c_void) -> i32>(
                    b"ctlEnumMemoryModules\0",
                )
                .ok()
                .map(|symbol| *symbol);
            let memory_props = lib
                .get::<unsafe extern "C" fn(*mut c_void, *mut CtlMemProps) -> i32>(
                    b"ctlMemoryGetProperties\0",
                )
                .ok()
                .map(|symbol| *symbol);
            let memory_state = lib
                .get::<unsafe extern "C" fn(*mut c_void, *mut CtlMemState) -> i32>(
                    b"ctlMemoryGetState\0",
                )
                .ok()
                .map(|symbol| *symbol);
            let enum_power = lib
                .get::<unsafe extern "C" fn(*mut c_void, *mut u32, *mut *mut c_void) -> i32>(
                    b"ctlEnumPowerDomains\0",
                )
                .ok()
                .map(|symbol| *symbol);
            let power_energy = lib
                .get::<unsafe extern "C" fn(*mut c_void, *mut CtlEnergy) -> i32>(
                    b"ctlPowerGetEnergyCounter\0",
                )
                .ok()
                .map(|symbol| *symbol);
            let mut devices = Vec::new();
            for handle in handles.into_iter().take(count as usize) {
                if handle.is_null() {
                    continue;
                }
                let Some(props) = read_device_props(properties, handle) else {
                    continue;
                };
                if props.device_type != CTL_DEVICE_GRAPHICS {
                    continue;
                }
                let integrated = props.graphics_adapter_properties & CTL_ADAPTER_INTEGRATED != 0;
                let power_domain = if integrated {
                    None
                } else {
                    single_handle(enum_power, handle)
                };
                devices.push(IgclDevice {
                    handle,
                    name: c_buf_to_string(&props.name),
                    integrated,
                    telemetry_version: 1,
                    previous: None,
                    domain_previous: None,
                    power_domain,
                });
            }
            if devices.is_empty() {
                close(api);
                return None;
            }
            Some(Self {
                lib: Some(lib),
                api,
                close,
                telemetry,
                enum_memory,
                memory_props,
                memory_state,
                power_energy,
                devices,
            })
        }
    }

    fn sample(&mut self, gpu_name: &str) -> Option<GpuBits> {
        let index = self.pick(gpu_name)?;
        let telemetry_fn = self.telemetry;
        let power_energy = self.power_energy;
        let handle = self.devices[index].handle;
        let integrated = self.devices[index].integrated;
        let mut bits = GpuBits::default();
        {
            let device = &mut self.devices[index];
            if let Some(query) = telemetry_fn {
                if let Some(telemetry) = read_telemetry(query, device) {
                    bits.temp_c = telemetry
                        .gpu_temperature
                        .scalar(CTL_UNITS_CELSIUS)
                        .map(|v| v as f32)
                        .filter(|v| plausible_temp(*v));
                    bits.freq_mhz = telemetry
                        .gpu_clock
                        .scalar(CTL_UNITS_MHZ)
                        .map(|v| v.round() as u32)
                        .filter(|v| plausible_freq(*v));
                    let stamp = energy_stamp(&telemetry);
                    if let (Some(previous), Some(current)) = (device.previous, stamp) {
                        let dt = current.seconds - previous.seconds;
                        if (0.2..=5.0).contains(&dt) {
                            if let (Some(before), Some(now)) =
                                (previous.busy_seconds, current.busy_seconds)
                            {
                                let load = ((now - before) / dt * 100.0) as f32;
                                bits.load = plausible_load(load).then_some(load);
                            }
                            if !device.integrated {
                                let watts = ((current.joules - previous.joules) / dt) as f32;
                                bits.power_w = plausible_power(watts).then_some(watts);
                            }
                        }
                    }
                    device.previous = stamp.or(device.previous);
                }
            }
            if !device.integrated && bits.power_w.is_none() {
                bits.power_w = domain_power(power_energy, device);
            }
        }
        let (used, total) = self.memory_usage(handle, integrated);
        bits.vram_used_gb = used;
        bits.vram_total_gb = total;
        Some(bits)
    }

    fn pick(&self, gpu_name: &str) -> Option<usize> {
        if let Some(index) = self
            .devices
            .iter()
            .position(|device| names_match(gpu_name, &device.name))
        {
            return Some(index);
        }
        if vendor_of(gpu_name) == Vendor::Intel || vendor_of(gpu_name) == Vendor::Unknown {
            self.devices
                .iter()
                .position(|device| !device.integrated)
                .or(Some(0))
        } else {
            None
        }
    }

    fn memory_usage(&self, handle: *mut c_void, integrated: bool) -> (Option<f32>, Option<f32>) {
        let (Some(enumerate), Some(state_fn)) = (self.enum_memory, self.memory_state) else {
            return (None, None);
        };
        let Some(modules) = enum_handles(enumerate, handle) else {
            return (None, None);
        };
        let mut chosen: Option<(f32, f32, bool)> = None;
        for module in modules {
            let mut state = CtlMemState {
                size: std::mem::size_of::<CtlMemState>() as u32,
                version: 0,
                free: 0,
                total: 0,
            };
            if unsafe { state_fn(module, &mut state) } != CTL_SUCCESS || state.total == 0 {
                continue;
            }
            let location = self.memory_props.and_then(|get| {
                let mut props = CtlMemProps {
                    size: std::mem::size_of::<CtlMemProps>() as u32,
                    version: 0,
                    mem_type: 0,
                    location: 0,
                    physical_size: 0,
                    bus_width: 0,
                    channels: 0,
                };
                (unsafe { get(module, &mut props) } == CTL_SUCCESS).then_some(props.location)
            });
            let device_local = location == Some(CTL_MEM_DEVICE);
            if integrated && !device_local && chosen.is_some() {
                continue;
            }
            let used = state.total.saturating_sub(state.free);
            let candidate = (bytes_to_gb(used), bytes_to_gb(state.total), device_local);
            chosen = Some(match chosen {
                Some(current) if current.2 && !device_local => current,
                Some(current) if current.1 >= candidate.1 && current.2 == device_local => current,
                _ => candidate,
            });
            if device_local {
                break;
            }
        }
        chosen
            .map(|(used, total, _)| (Some(used), Some(total)))
            .unwrap_or((None, None))
    }
}

impl Drop for Igcl {
    fn drop(&mut self) {
        if !self.api.is_null() {
            unsafe { (self.close)(self.api) };
            self.api = std::ptr::null_mut();
        }
        // ControlLib 注册的 ETW 回调不随卸载注销，进程内保持加载。
        if let Some(lib) = self.lib.take() {
            std::mem::forget(lib);
        }
    }
}

fn read_device_props(
    get: unsafe extern "C" fn(*mut c_void, *mut CtlDeviceProps) -> i32,
    handle: *mut c_void,
) -> Option<CtlDeviceProps> {
    for version in [2u8, 1, 0] {
        let mut props = CtlDeviceProps::new(version);
        let status = unsafe { get(handle, &mut props) };
        if status == CTL_SUCCESS {
            return Some(props);
        }
        if status != CTL_UNSUPPORTED_VERSION && status != CTL_INVALID_SIZE {
            return None;
        }
    }
    None
}

fn read_telemetry(
    query: unsafe extern "C" fn(*mut c_void, *mut CtlTelemetry) -> i32,
    device: &mut IgclDevice,
) -> Option<CtlTelemetry> {
    let mut telemetry = CtlTelemetry::new(device.telemetry_version);
    let mut status = unsafe { query(device.handle, &mut telemetry) };
    if device.telemetry_version != 0
        && (status == CTL_UNSUPPORTED_VERSION || status == CTL_INVALID_SIZE)
    {
        device.telemetry_version = 0;
        telemetry = CtlTelemetry::new(0);
        status = unsafe { query(device.handle, &mut telemetry) };
    }
    (status == CTL_SUCCESS).then_some(telemetry)
}

fn energy_stamp(telemetry: &CtlTelemetry) -> Option<EnergyStamp> {
    let seconds = telemetry.timestamp.scalar(CTL_UNITS_SECONDS)?;
    let card = telemetry.card_energy.scalar(CTL_UNITS_JOULES);
    let chip = telemetry.gpu_energy.scalar(CTL_UNITS_JOULES);
    let joules = card.or(chip)?;
    if !seconds.is_finite() || !joules.is_finite() || seconds < 0.0 || joules < 0.0 {
        return None;
    }
    Some(EnergyStamp {
        joules,
        seconds,
        busy_seconds: telemetry.global_activity.scalar(CTL_UNITS_SECONDS),
    })
}

fn domain_power(
    query: Option<unsafe extern "C" fn(*mut c_void, *mut CtlEnergy) -> i32>,
    device: &mut IgclDevice,
) -> Option<f32> {
    let query = query?;
    let domain = device.power_domain?;
    let mut energy = CtlEnergy {
        size: std::mem::size_of::<CtlEnergy>() as u32,
        version: 0,
        energy: 0,
        timestamp: 0,
    };
    if unsafe { query(domain, &mut energy) } != CTL_SUCCESS {
        device.domain_previous = None;
        return None;
    }
    let previous = device.domain_previous.replace((energy.energy, energy.timestamp));
    let (before_energy, before_time) = previous?;
    if energy.timestamp <= before_time || energy.energy < before_energy {
        return None;
    }
    let dt = (energy.timestamp - before_time) as f64 / 1_000_000.0;
    if !(0.2..=5.0).contains(&dt) {
        return None;
    }
    let watts = ((energy.energy - before_energy) as f64 / 1_000_000.0 / dt) as f32;
    plausible_power(watts).then_some(watts)
}

fn single_handle(
    enumerate: Option<unsafe extern "C" fn(*mut c_void, *mut u32, *mut *mut c_void) -> i32>,
    parent: *mut c_void,
) -> Option<*mut c_void> {
    let handles = enum_handles(enumerate?, parent)?;
    (handles.len() == 1).then_some(handles[0])
}

fn enum_handles(
    enumerate: unsafe extern "C" fn(*mut c_void, *mut u32, *mut *mut c_void) -> i32,
    parent: *mut c_void,
) -> Option<Vec<*mut c_void>> {
    let mut count = 0u32;
    if unsafe { enumerate(parent, &mut count, std::ptr::null_mut()) } != CTL_SUCCESS
        || !(1..=16).contains(&count)
    {
        return None;
    }
    let mut handles = vec![std::ptr::null_mut(); count as usize];
    if unsafe { enumerate(parent, &mut count, handles.as_mut_ptr()) } != CTL_SUCCESS {
        return None;
    }
    handles.truncate(count as usize);
    handles.retain(|handle| !handle.is_null());
    (!handles.is_empty()).then_some(handles)
}

#[repr(C)]
struct CtlInit {
    size: u32,
    version: u8,
    app_version: u32,
    flags: u32,
    supported: u32,
    uid: [u32; 4],
}

#[repr(C)]
struct CtlFirmware {
    major: u64,
    minor: u64,
    build: u64,
}

#[repr(C)]
struct CtlBdf {
    bus: u8,
    device: u8,
    function: u8,
}

#[repr(C)]
struct CtlDeviceProps {
    size: u32,
    version: u8,
    device_id: *mut c_void,
    device_id_size: u32,
    device_type: i32,
    supported: u32,
    driver_version: u64,
    firmware: CtlFirmware,
    pci_vendor_id: u32,
    pci_device_id: u32,
    rev_id: u32,
    num_eus_per_sub_slice: u32,
    num_sub_slices_per_slice: u32,
    num_slices: u32,
    name: [u8; 100],
    graphics_adapter_properties: u32,
    frequency: u32,
    pci_subsys_id: u16,
    pci_subsys_vendor_id: u16,
    adapter_bdf: CtlBdf,
    num_xe_cores: u32,
    reserved: [u8; 108],
}

impl CtlDeviceProps {
    fn new(version: u8) -> Self {
        Self {
            size: std::mem::size_of::<Self>() as u32,
            version,
            device_id: std::ptr::null_mut(),
            device_id_size: 0,
            device_type: 0,
            supported: 0,
            driver_version: 0,
            firmware: CtlFirmware {
                major: 0,
                minor: 0,
                build: 0,
            },
            pci_vendor_id: 0,
            pci_device_id: 0,
            rev_id: 0,
            num_eus_per_sub_slice: 0,
            num_sub_slices_per_slice: 0,
            num_slices: 0,
            name: [0; 100],
            graphics_adapter_properties: 0,
            frequency: 0,
            pci_subsys_id: 0,
            pci_subsys_vendor_id: 0,
            adapter_bdf: CtlBdf {
                bus: 0,
                device: 0,
                function: 0,
            },
            num_xe_cores: 0,
            reserved: [0; 108],
        }
    }
}

#[repr(C)]
#[derive(Clone, Copy)]
struct CtlItem {
    supported: u8,
    units: i32,
    kind: i32,
    value: u64,
}

impl Default for CtlItem {
    fn default() -> Self {
        Self {
            supported: 0,
            units: 0,
            kind: 0,
            value: 0,
        }
    }
}

impl CtlItem {
    fn scalar(&self, units: i32) -> Option<f64> {
        if self.supported == 0 || self.units != units {
            return None;
        }
        let value = match self.kind {
            0 => self.value as i8 as f64,
            1 => self.value as u8 as f64,
            2 => self.value as i16 as f64,
            3 => self.value as u16 as f64,
            4 => self.value as i32 as f64,
            5 => self.value as u32 as f64,
            6 => self.value as i64 as f64,
            7 => self.value as f64,
            8 => f32::from_bits(self.value as u32) as f64,
            9 => f64::from_bits(self.value),
            _ => return None,
        };
        value.is_finite().then_some(value)
    }
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct CtlPsu {
    supported: u8,
    kind: i32,
    energy: CtlItem,
    voltage: CtlItem,
}

#[repr(C)]
struct CtlTelemetry {
    size: u32,
    version: u8,
    timestamp: CtlItem,
    gpu_energy: CtlItem,
    gpu_voltage: CtlItem,
    gpu_clock: CtlItem,
    gpu_temperature: CtlItem,
    global_activity: CtlItem,
    render_activity: CtlItem,
    media_activity: CtlItem,
    gpu_power_limited: u8,
    gpu_temperature_limited: u8,
    gpu_current_limited: u8,
    gpu_voltage_limited: u8,
    gpu_utilization_limited: u8,
    vram_energy: CtlItem,
    vram_voltage: CtlItem,
    vram_clock: CtlItem,
    vram_effective_clock: CtlItem,
    vram_read: CtlItem,
    vram_write: CtlItem,
    vram_temperature: CtlItem,
    vram_power_limited: u8,
    vram_temperature_limited: u8,
    vram_current_limited: u8,
    vram_voltage_limited: u8,
    vram_utilization_limited: u8,
    card_energy: CtlItem,
    psu: [CtlPsu; 5],
    fan: [CtlItem; 5],
    gpu_vr_temp: CtlItem,
    vram_vr_temp: CtlItem,
    sa_vr_temp: CtlItem,
    effective_clock: CtlItem,
    over_voltage_percent: CtlItem,
    power_percent: CtlItem,
    temperature_percent: CtlItem,
    read_bandwidth: CtlItem,
    write_bandwidth: CtlItem,
}

impl CtlTelemetry {
    fn new(version: u8) -> Self {
        let size = if version == 0 {
            std::mem::offset_of!(Self, gpu_vr_temp) as u32
        } else {
            std::mem::size_of::<Self>() as u32
        };
        Self {
            size,
            version,
            timestamp: CtlItem::default(),
            gpu_energy: CtlItem::default(),
            gpu_voltage: CtlItem::default(),
            gpu_clock: CtlItem::default(),
            gpu_temperature: CtlItem::default(),
            global_activity: CtlItem::default(),
            render_activity: CtlItem::default(),
            media_activity: CtlItem::default(),
            gpu_power_limited: 0,
            gpu_temperature_limited: 0,
            gpu_current_limited: 0,
            gpu_voltage_limited: 0,
            gpu_utilization_limited: 0,
            vram_energy: CtlItem::default(),
            vram_voltage: CtlItem::default(),
            vram_clock: CtlItem::default(),
            vram_effective_clock: CtlItem::default(),
            vram_read: CtlItem::default(),
            vram_write: CtlItem::default(),
            vram_temperature: CtlItem::default(),
            vram_power_limited: 0,
            vram_temperature_limited: 0,
            vram_current_limited: 0,
            vram_voltage_limited: 0,
            vram_utilization_limited: 0,
            card_energy: CtlItem::default(),
            psu: [CtlPsu::default(); 5],
            fan: [CtlItem::default(); 5],
            gpu_vr_temp: CtlItem::default(),
            vram_vr_temp: CtlItem::default(),
            sa_vr_temp: CtlItem::default(),
            effective_clock: CtlItem::default(),
            over_voltage_percent: CtlItem::default(),
            power_percent: CtlItem::default(),
            temperature_percent: CtlItem::default(),
            read_bandwidth: CtlItem::default(),
            write_bandwidth: CtlItem::default(),
        }
    }
}

#[repr(C)]
struct CtlMemProps {
    size: u32,
    version: u8,
    mem_type: i32,
    location: i32,
    physical_size: u64,
    bus_width: i32,
    channels: i32,
}

#[repr(C)]
struct CtlMemState {
    size: u32,
    version: u8,
    free: u64,
    total: u64,
}

#[repr(C)]
struct CtlEnergy {
    size: u32,
    version: u8,
    energy: u64,
    timestamp: u64,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn igcl_layouts_match_the_windows_header() {
        assert_eq!(std::mem::size_of::<CtlInit>(), 36);
        assert_eq!(std::mem::size_of::<CtlItem>(), 24);
        assert_eq!(std::mem::offset_of!(CtlItem, value), 16);
        assert_eq!(std::mem::offset_of!(CtlTelemetry, gpu_clock), 80);
        assert_eq!(std::mem::offset_of!(CtlTelemetry, gpu_temperature), 104);
        assert_eq!(std::mem::offset_of!(CtlTelemetry, gpu_vr_temp), 808);
        assert_eq!(std::mem::size_of::<CtlTelemetry>(), 1024);
        assert_eq!(std::mem::size_of::<CtlMemState>(), 24);
        assert_eq!(std::mem::size_of::<CtlEnergy>(), 24);
        assert_eq!(std::mem::offset_of!(CtlDeviceProps, name), 88);
    }

    #[test]
    fn vendor_follows_the_displayed_gpu_name() {
        assert_eq!(vendor_of("AMD Radeon RX 7800 XT"), Vendor::Amd);
        assert_eq!(vendor_of("NVIDIA GeForce RTX 4070"), Vendor::Nvidia);
        assert_eq!(vendor_of("Intel Arc A770"), Vendor::Intel);
        assert!(names_match("AMD  Radeon RX 7800 XT", "AMD Radeon RX 7800 XT"));
    }

    #[test]
    fn telemetry_item_reads_supported_celsius() {
        let item = CtlItem {
            supported: 1,
            units: CTL_UNITS_CELSIUS,
            kind: 9,
            value: 41.5f64.to_bits(),
        };
        assert_eq!(item.scalar(CTL_UNITS_CELSIUS), Some(41.5));
        assert_eq!(item.scalar(CTL_UNITS_MHZ), None);
    }

    #[test]
    fn live_gpu_sample_keeps_missing_fields_empty() {
        let mut vendor = GpuVendor::open();
        let _ = vendor.sample("AMD Radeon RX 7800 XT", None, None);
        std::thread::sleep(std::time::Duration::from_millis(1100));
        let bits = vendor.sample("AMD Radeon RX 7800 XT", None, None);
        eprintln!(
            "amd load={:?} freq={:?} temp={:?} power={:?} vram={:?}/{:?}",
            bits.load, bits.freq_mhz, bits.temp_c, bits.power_w, bits.vram_used_gb, bits.vram_total_gb
        );
        let other = vendor.sample("NVIDIA GeForce RTX 4070", None, None);
        assert!(other.temp_c.is_none());
        assert!(other.power_w.is_none());
    }
}
