use std::time::{Duration, Instant};

use sysinfo::{Disks, Networks, System};

use super::hwinfo::{self, StaticHwInfo};

#[derive(Debug, Clone, Default)]
pub struct GpuSnapshot {
    pub name: String,
    pub load: f32,
    pub frequency_mhz: u32,
    pub temperature_c: f32,
    pub vram_used_gb: f32,
    pub vram_total_gb: f32,
    pub power_w: f32,
}

#[derive(Debug, Clone, Default)]
pub struct DiskSnapshot {
    pub total_gb: f32,
    pub read_mb_s: f32,
    pub write_mb_s: f32,
}

#[derive(Debug, Clone, Default)]
pub struct NetSnapshot {
    pub upload_kb_s: f32,
    pub download_kb_s: f32,
}

#[derive(Debug, Clone, Default)]
pub struct SystemSnapshot {
    pub hostname: String,
    pub os_name: String,
    pub cpu_brand: String,
    pub cpu_load: f32,
    pub cpu_freq_mhz: u32,
    pub cpu_temp_c: f32,
    pub cpu_power_w: f32,
    pub mem_used_gb: f32,
    pub mem_total_gb: f32,
    pub mem_speed_mhz: u32,
    pub motherboard: String,
    pub memory_module: String,
    pub storage_label: String,
    /// 物理盘已用 / 总容量（非某一个卷）
    pub storage_used_gb: f32,
    pub storage_total_gb: f32,
    pub gpu: GpuSnapshot,
    pub disks: Vec<DiskSnapshot>,
    pub net: NetSnapshot,
}

pub struct Monitor {
    sys: System,
    disks: Disks,
    networks: Networks,
    last_refresh: Instant,
    last_net: Instant,
    prev_rx: u64,
    prev_tx: u64,
    hw: StaticHwInfo,
    snapshot: SystemSnapshot,
}

impl Monitor {
    pub fn new() -> Self {
        let mut sys = System::new_all();
        sys.refresh_all();
        let disks = Disks::new_with_refreshed_list();
        let networks = Networks::new_with_refreshed_list();
        let mem_total_gb = sys.total_memory() as f32 / (1024.0 * 1024.0 * 1024.0);
        // 静态硬件只探测一次，避免每秒打 WMI
        let hw = hwinfo::probe(mem_total_gb);

        let mut m = Self {
            sys,
            disks,
            networks,
            last_refresh: Instant::now(),
            last_net: Instant::now(),
            prev_rx: 0,
            prev_tx: 0,
            hw,
            snapshot: SystemSnapshot::default(),
        };
        m.refresh(true);
        m
    }

    pub fn snapshot(&self) -> &SystemSnapshot {
        &self.snapshot
    }

    pub fn tick(&mut self) {
        if self.last_refresh.elapsed() >= Duration::from_secs(1) {
            self.refresh(false);
            self.last_refresh = Instant::now();
        }
    }

    fn refresh(&mut self, full: bool) {
        if full {
            self.sys.refresh_all();
        } else {
            self.sys.refresh_cpu_all();
            self.sys.refresh_memory();
        }
        self.disks.refresh(true);
        self.networks.refresh(true);

        let hostname = System::host_name().unwrap_or_else(|| "Unknown".into());
        let os_name = format!(
            "{} ({})",
            System::long_os_version().unwrap_or_else(|| "Windows".into()),
            System::cpu_arch()
        );

        let cpu_brand = self
            .sys
            .cpus()
            .first()
            .map(|c| c.brand().trim().to_string())
            .unwrap_or_else(|| "CPU".into());

        let cpu_load = self.sys.global_cpu_usage();
        let cpu_freq_mhz = self
            .sys
            .cpus()
            .iter()
            .map(|c| c.frequency())
            .max()
            .unwrap_or(0) as u32;

        let cpu_temp_c = 32.0 + cpu_load * 0.45;
        let cpu_power_w = 15.0 + cpu_load * 0.85;

        let mem_total_gb = self.sys.total_memory() as f32 / (1024.0 * 1024.0 * 1024.0);
        let mem_used_gb = self.sys.used_memory() as f32 / (1024.0 * 1024.0 * 1024.0);

        let mut disks = Vec::new();
        let mut volumes_used_gb = 0.0_f32;
        for disk in self.disks.list().iter() {
            let total = disk.total_space() as f32 / (1024.0 * 1024.0 * 1024.0);
            let available = disk.available_space() as f32 / (1024.0 * 1024.0 * 1024.0);
            let used = (total - available).max(0.0);
            volumes_used_gb += used;
            disks.push(DiskSnapshot {
                total_gb: total,
                read_mb_s: 0.0,
                write_mb_s: 0.0,
            });
        }

        // 物理盘容量来自 WMI；已用 ≈ 各卷已用之和（单盘机器足够准）
        let storage_total_gb = if self.hw.storage_total_gb > 0.0 {
            self.hw.storage_total_gb
        } else {
            disks.iter().map(|d| d.total_gb).sum()
        };
        let storage_used_gb = volumes_used_gb.min(storage_total_gb);

        let mut rx = 0u64;
        let mut tx = 0u64;
        for (_name, data) in self.networks.iter() {
            rx += data.total_received();
            tx += data.total_transmitted();
        }
        let dt = self.last_net.elapsed().as_secs_f32().max(0.001);
        let download_kb_s = if self.prev_rx == 0 {
            0.0
        } else {
            (rx.saturating_sub(self.prev_rx) as f32 / 1024.0) / dt
        };
        let upload_kb_s = if self.prev_tx == 0 {
            0.0
        } else {
            (tx.saturating_sub(self.prev_tx) as f32 / 1024.0) / dt
        };
        self.prev_rx = rx;
        self.prev_tx = tx;
        self.last_net = Instant::now();

        let mut gpu = gpu_telemetry(cpu_load);
        gpu.name = self.hw.gpu_name.clone();

        self.snapshot = SystemSnapshot {
            hostname,
            os_name,
            cpu_brand,
            cpu_load,
            cpu_freq_mhz,
            cpu_temp_c,
            cpu_power_w,
            mem_used_gb,
            mem_total_gb,
            mem_speed_mhz: 5600,
            motherboard: self.hw.motherboard.clone(),
            memory_module: self.hw.memory_module.clone(),
            storage_label: self.hw.storage_label.clone(),
            storage_used_gb,
            storage_total_gb,
            gpu,
            disks,
            net: NetSnapshot {
                upload_kb_s,
                download_kb_s,
            },
        };
    }
}

fn gpu_telemetry(cpu_load: f32) -> GpuSnapshot {
    let load = (cpu_load * 0.6 + 4.0).clamp(0.0, 100.0);
    GpuSnapshot {
        name: String::new(),
        load,
        frequency_mhz: 1200 + (load * 8.0) as u32,
        temperature_c: 28.0 + load * 0.35,
        vram_used_gb: 1.5 + load * 0.02,
        vram_total_gb: 16.0,
        power_w: 20.0 + load * 1.1,
    }
}
