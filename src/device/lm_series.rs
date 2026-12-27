//! LM-Series LCD 设备状态（UI + worker 共享）。
//! USB 传输见 `usb` / `protocol`（社区协议）。

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum LmMode {
    Multimedia,
    Digital,
}

impl LmMode {
    pub fn label(self) -> &'static str {
        match self {
            Self::Multimedia => "多媒体模式",
            Self::Digital => "数字模式",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ImageTransition {
    Single,
    Slide,
    Fade,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum TransitionInterval {
    Sec3,
    Sec5,
    Sec7,
}

impl TransitionInterval {
    pub fn seconds(self) -> u32 {
        match self {
            Self::Sec3 => 3,
            Self::Sec5 => 5,
            Self::Sec7 => 7,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum DigitalSlot {
    CpuTemp,
    CpuFreq,
    CpuPower,
    GpuTemp,
    GpuPower,
    GpuLoad,
    MemUsage,
}

impl DigitalSlot {
    pub fn label(self) -> &'static str {
        match self {
            Self::CpuTemp => "CPU温度",
            Self::CpuFreq => "CPU频率",
            Self::CpuPower => "CPU功耗",
            Self::GpuTemp => "GPU温度",
            Self::GpuPower => "GPU功耗",
            Self::GpuLoad => "GPU负载",
            Self::MemUsage => "内存占用",
        }
    }

    pub fn all() -> &'static [DigitalSlot] {
        &[
            Self::CpuTemp,
            Self::CpuFreq,
            Self::CpuPower,
            Self::GpuTemp,
            Self::GpuPower,
            Self::GpuLoad,
            Self::MemUsage,
        ]
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LmDeviceState {
    pub connected: bool,
    pub model: String,
    pub mode: LmMode,
    pub transition: ImageTransition,
    pub interval: TransitionInterval,
    /// 图片绝对路径（媒体库内）
    pub images: Vec<String>,
    /// GIF 绝对路径
    pub gifs: Vec<String>,
    /// 视频路径
    pub videos: Vec<String>,
    /// UI 当前预览/选中的媒体。GIF / 视频锁定该项；静图在平移/淡入时仍参与图片轮播。
    #[serde(default)]
    pub focus_path: Option<String>,
    /// 静图轮播墙钟起点（unix 毫秒）。点选图片、改动画或间隔时重写，供预览和冷头屏对齐。
    #[serde(default)]
    pub slideshow_epoch_ms: u64,
    /// 亮度 10–100（协议）
    #[serde(default = "default_brightness")]
    pub brightness: u16,
    /// 禅状态（息屏）；协议为 toggle，本地记期望状态
    #[serde(default)]
    pub zen_mode: bool,
    pub main_data: DigitalSlot,
    pub aux1: DigitalSlot,
    pub aux2: DigitalSlot,
    pub preset: DigitalPreset,
}

fn default_brightness() -> u16 {
    70
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum DigitalPreset {
    Custom,
    CpuMonitor,
    GpuMonitor,
    PowerMonitor,
}

impl DigitalPreset {
    pub fn apply(self, state: &mut LmDeviceState) {
        match self {
            Self::Custom => {}
            Self::CpuMonitor => {
                state.main_data = DigitalSlot::CpuTemp;
                state.aux1 = DigitalSlot::CpuFreq;
                state.aux2 = DigitalSlot::CpuPower;
            }
            Self::GpuMonitor => {
                state.main_data = DigitalSlot::CpuTemp;
                state.aux1 = DigitalSlot::GpuTemp;
                state.aux2 = DigitalSlot::GpuPower;
            }
            Self::PowerMonitor => {
                state.main_data = DigitalSlot::CpuPower;
                state.aux1 = DigitalSlot::CpuTemp;
                state.aux2 = DigitalSlot::GpuPower;
            }
        }
        state.preset = self;
    }
}

impl Default for LmDeviceState {
    fn default() -> Self {
        Self {
            connected: false,
            model: "LM-Series".into(),
            mode: LmMode::Digital,
            transition: ImageTransition::Slide,
            interval: TransitionInterval::Sec5,
            images: Vec::new(),
            gifs: Vec::new(),
            videos: Vec::new(),
            focus_path: None,
            slideshow_epoch_ms: 0,
            brightness: 70,
            zen_mode: false,
            main_data: DigitalSlot::CpuTemp,
            aux1: DigitalSlot::GpuTemp,
            aux2: DigitalSlot::GpuPower,
            preset: DigitalPreset::GpuMonitor,
        }
    }
}

impl LmDeviceState {
    pub fn push_config(&self) {
        self.save();
    }

    pub fn unix_ms() -> u64 {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0)
    }

    /// 从当前选中静图重新开始轮播，并让预览与设备用同一起点。
    pub fn restart_slideshow(&mut self) {
        self.slideshow_epoch_ms = Self::unix_ms().max(1);
    }

    pub fn migrate_legacy_media_paths(&mut self) -> bool {
        let mut changed = false;
        for path in self
            .images
            .iter_mut()
            .chain(self.gifs.iter_mut())
            .chain(self.videos.iter_mut())
        {
            let migrated = crate::paths::migrate_stored_path(path);
            if migrated != *path {
                *path = migrated;
                changed = true;
            }
        }
        if let Some(focus) = self.focus_path.as_mut() {
            let migrated = crate::paths::migrate_stored_path(focus);
            if migrated != *focus {
                *focus = migrated;
                changed = true;
            }
        }
        changed
    }
}
