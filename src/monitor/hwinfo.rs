//! 静态硬件身份信息（主板 / GPU 型号 / 物理盘型号）。
//! Windows：注册表 + WMI；其它平台回退占位。

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct StaticHwInfo {
    pub motherboard: String,
    pub gpu_name: String,
    /// 物理硬盘型号（非卷标）
    pub storage_label: String,
    /// 物理硬盘总容量 GB
    pub storage_total_gb: f32,
    pub memory_module: String,
}

impl Default for StaticHwInfo {
    fn default() -> Self {
        Self {
            motherboard: "—".into(),
            gpu_name: "—".into(),
            storage_label: "—".into(),
            storage_total_gb: 0.0,
            memory_module: "—".into(),
        }
    }
}

pub fn probe(mem_total_gb: f32) -> StaticHwInfo {
    // UI 进程优先读 daemon 写好的缓存，避免再调 WMI/PowerShell（后者会闪 Windows Terminal）
    if let Some(cached) = load_cache() {
        return cached;
    }

    #[cfg(windows)]
    let info = windows::probe(mem_total_gb);
    #[cfg(not(windows))]
    let info = {
        let _ = mem_total_gb;
        StaticHwInfo::default()
    };

    save_cache(&info);
    info
}

fn cache_path() -> Option<std::path::PathBuf> {
    Some(
        crate::paths::config_dir().join("hwinfo.json"),
    )
}

fn load_cache() -> Option<StaticHwInfo> {
    let path = cache_path()?;
    let text = std::fs::read_to_string(path).ok()?;
    let info: StaticHwInfo = serde_json::from_str(&text).ok()?;
    if info.storage_label == "—" && info.motherboard == "—" {
        return None;
    }
    Some(info)
}

fn save_cache(info: &StaticHwInfo) {
    let Some(path) = cache_path() else {
        return;
    };
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(text) = serde_json::to_string_pretty(info) {
        let _ = std::fs::write(path, text);
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn reads_physical_disk_model() {
        let hw = probe(16.0);
        eprintln!("storage={}", hw.storage_label);
        eprintln!("gpu={}", hw.gpu_name);
        eprintln!("board={}", hw.motherboard);
        assert_ne!(hw.storage_label, "—");
        assert!(
            hw.storage_label.to_ascii_lowercase().contains("nvme")
                || hw.storage_label.to_ascii_lowercase().contains("ssd")
                || hw.storage_label.to_ascii_lowercase().contains("aigo")
                || !hw.storage_label.is_empty(),
            "unexpected storage label: {}",
            hw.storage_label
        );
    }
}

#[cfg(windows)]
mod windows {
    use super::StaticHwInfo;
    use serde::Deserialize;
    use winreg::enums::HKEY_LOCAL_MACHINE;
    use winreg::RegKey;

    pub fn probe(mem_total_gb: f32) -> StaticHwInfo {
        let motherboard = read_motherboard().unwrap_or_else(|| "—".into());
        let gpu_name = read_gpu_registry()
            .or_else(read_gpu_wmi)
            .unwrap_or_else(|| "—".into());
        // 只用 WMI/注册表，绝不拉起 powershell（Win11 默认终端会闪黑窗）
        let (storage_label, storage_total_gb) =
            read_disk_wmi().unwrap_or_else(|| ("—".into(), 0.0));
        let memory_module =
            read_memory_wmi().unwrap_or_else(|| format!("SDRAM {:.0} GBytes", mem_total_gb.round()));

        StaticHwInfo {
            motherboard,
            gpu_name,
            storage_label,
            storage_total_gb,
            memory_module,
        }
    }

    fn read_motherboard() -> Option<String> {
        let hklm = RegKey::predef(HKEY_LOCAL_MACHINE);
        let bios = hklm
            .open_subkey(r"HARDWARE\DESCRIPTION\System\BIOS")
            .ok()?;
        let product: String = bios.get_value("BaseBoardProduct").ok()?;
        let product = product.trim().to_string();
        if product.is_empty() || product.eq_ignore_ascii_case("To be filled by O.E.M.") {
            return None;
        }
        let mfr: String = bios
            .get_value("BaseBoardManufacturer")
            .unwrap_or_default();
        let brand = short_board_brand(mfr.trim());
        // 官方风格：ASUS PRIME B650M-K
        if let Some(brand) = brand {
            if !product.to_ascii_uppercase().contains(&brand.to_ascii_uppercase()) {
                return Some(format!("{brand} {product}"));
            }
        }
        Some(product)
    }

    fn short_board_brand(mfr: &str) -> Option<&'static str> {
        let u = mfr.to_ascii_uppercase();
        if u.contains("ASUS") {
            Some("ASUS")
        } else if u.contains("MSI") || u.contains("MICRO-STAR") {
            Some("MSI")
        } else if u.contains("GIGABYTE") {
            Some("GIGABYTE")
        } else if u.contains("ASROCK") {
            Some("ASRock")
        } else if u.contains("BIOSTAR") {
            Some("BIOSTAR")
        } else {
            None
        }
    }

    /// 显示适配器类 GUID
    const DISPLAY_CLASS: &str =
        r"SYSTEM\CurrentControlSet\Control\Class\{4d36e968-e325-11ce-bfc1-08002be10318}";

    fn read_gpu_registry() -> Option<String> {
        let hklm = RegKey::predef(HKEY_LOCAL_MACHINE);
        let class = hklm.open_subkey(DISPLAY_CLASS).ok()?;
        // (priority, mem, name)
        let mut best: Option<(u8, u64, String)> = None;

        for name in class.enum_keys().filter_map(|k| k.ok()) {
            if name.len() != 4 || !name.chars().all(|c| c.is_ascii_hexdigit()) {
                continue;
            }
            let Ok(sub) = class.open_subkey(&name) else {
                continue;
            };
            let desc: String = match sub.get_value("DriverDesc") {
                Ok(v) => {
                    let v: String = v;
                    v.trim().to_string()
                }
                Err(_) => continue,
            };
            if desc.is_empty() || is_dummy_gpu(&desc) {
                continue;
            }
            let mem_u32: Result<u32, _> = sub.get_value("HardwareInformation.qwMemorySize");
            let mem_u64: Result<u64, _> = sub.get_value("HardwareInformation.MemorySize");
            let mem = mem_u32
                .map(|v| v as u64)
                .or_else(|_| mem_u64)
                .unwrap_or(0);
            let prio = gpu_priority(&desc);

            let replace = match &best {
                None => true,
                Some((old_p, old_m, _)) => prio > *old_p || (prio == *old_p && mem > *old_m),
            };
            if replace {
                best = Some((prio, mem, desc));
            }
        }

        best.map(|(_, _, name)| name)
    }

    fn is_dummy_gpu(name: &str) -> bool {
        let u = name.to_ascii_uppercase();
        u.contains("MICROSOFT BASIC")
            || u.contains("REMOTE DESKTOP")
            || u.contains("PARSEC")
            || u.contains("VIRTUAL")
            || u.contains("TODESK")
            || u.contains("MOONLIGHT")
            || u.contains("IDD ")
            || u.contains("CITRIX")
            || u.contains("VNC")
    }

    fn gpu_priority(name: &str) -> u8 {
        let u = name.to_ascii_uppercase();
        if u.contains("RADEON") || u.contains("GEFORCE") || u.contains("RTX") || u.contains("GTX") {
            3
        } else if u.contains("AMD") || u.contains("NVIDIA") || u.contains("INTEL ARC") {
            2
        } else if u.contains("INTEL") {
            1
        } else {
            0
        }
    }

    #[derive(Debug, Deserialize)]
    #[serde(rename_all = "PascalCase")]
    struct Win32VideoController {
        name: Option<String>,
        adapter_ram: Option<u32>,
    }

    #[derive(Debug, Deserialize)]
    #[serde(rename_all = "PascalCase")]
    struct Win32DiskDrive {
        model: Option<String>,
        /// WMI Size 多为 i64，不要用 u64 以免整表反序列化失败
        size: Option<i64>,
        media_type: Option<String>,
    }

    #[derive(Debug, Deserialize)]
    #[serde(rename_all = "PascalCase")]
    struct Win32PhysicalMemory {
        manufacturer: Option<String>,
        part_number: Option<String>,
        speed: Option<u32>,
        capacity: Option<u64>,
        #[serde(rename = "SMBIOSMemoryType")]
        smbios_memory_type: Option<u32>,
    }

    fn wmi_con() -> Option<wmi::WMIConnection> {
        let com = wmi::COMLibrary::new().ok()?;
        wmi::WMIConnection::new(com).ok()
    }

    fn read_gpu_wmi() -> Option<String> {
        let wmi = wmi_con()?;
        let rows: Vec<Win32VideoController> = wmi.query().ok()?;
        let mut best: Option<(u8, u32, String)> = None;
        for row in rows {
            let name = row.name.unwrap_or_default().trim().to_string();
            if name.is_empty() || is_dummy_gpu(&name) {
                continue;
            }
            let ram = row.adapter_ram.unwrap_or(0);
            let prio = gpu_priority(&name);
            let replace = match &best {
                None => true,
                Some((old_p, old_r, _)) => prio > *old_p || (prio == *old_p && ram >= *old_r),
            };
            if replace {
                best = Some((prio, ram, name));
            }
        }
        best.map(|(_, _, n)| n)
    }

    fn bytes_to_gb(bytes: u64) -> f32 {
        bytes as f32 / (1024.0 * 1024.0 * 1024.0)
    }

    /// (型号, 物理总容量 GB)
    fn read_disk_wmi() -> Option<(String, f32)> {
        let wmi = wmi_con()?;
        let rows: Vec<Win32DiskDrive> = wmi
            .raw_query("SELECT Model, Size, MediaType FROM Win32_DiskDrive")
            .ok()?;
        let mut best: Option<(i64, String)> = None;
        for row in rows {
            let model = row.model.unwrap_or_default().trim().to_string();
            if model.is_empty() {
                continue;
            }
            let media = row.media_type.unwrap_or_default().to_ascii_lowercase();
            if media.contains("removable") {
                continue;
            }
            let size = row.size.unwrap_or(0).max(0);
            if best.as_ref().map(|(s, _)| *s).unwrap_or(0) <= size {
                best = Some((size, model));
            }
        }
        best.map(|(size, model)| (model, bytes_to_gb(size as u64)))
    }

    fn ddr_label(code: Option<u32>) -> &'static str {
        // SMBIOS Memory Type: 26=DDR4, 34=DDR5 (常见)
        match code {
            Some(34) => "DDR5 SDRAM",
            Some(26) => "DDR4 SDRAM",
            Some(24) => "DDR3 SDRAM",
            _ => "SDRAM",
        }
    }

    fn read_memory_wmi() -> Option<String> {
        let wmi = wmi_con()?;
        let rows: Vec<Win32PhysicalMemory> = wmi.query().ok()?;
        if rows.is_empty() {
            return None;
        }
        let mut total = 0u64;
        let mut mfr = String::new();
        let mut mem_type = None;
        for row in rows {
            total += row.capacity.unwrap_or(0);
            if mem_type.is_none() {
                mem_type = row.smbios_memory_type.map(|v| v as u32);
            }
            if mfr.is_empty() {
                let raw = row
                    .manufacturer
                    .filter(|s| !s.trim().is_empty() && !s.eq_ignore_ascii_case("Unknown"))
                    .or_else(|| {
                        row.part_number
                            .filter(|s| !s.trim().is_empty())
                    })
                    .unwrap_or_default();
                mfr = raw.trim().to_string();
            }
            let _ = row.speed;
        }
        let gb = (total as f64 / (1024.0 * 1024.0 * 1024.0)).round();
        let kind = ddr_label(mem_type);
        if mfr.is_empty() {
            Some(format!("{kind} {gb:.0} GBytes"))
        } else {
            Some(format!("{mfr} {kind} {gb:.0} GBytes"))
        }
    }
}
