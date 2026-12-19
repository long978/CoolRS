//! daemon 写入、UI 读取的运行状态（跨进程）。

use super::worker::DeviceStatus;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::PathBuf;

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct RuntimeStatus {
    pub connected: bool,
    pub frames_sent: u64,
    #[serde(default)]
    pub push_fps: f32,
    pub last_error: Option<String>,
    /// 例如缺少 FFmpeg、解码失败等
    pub media_note: Option<String>,
}

pub fn status_path() -> PathBuf {
    crate::paths::config_dir().join("status.json")
}

impl RuntimeStatus {
    pub fn load() -> Self {
        let path = status_path();
        if let Ok(text) = fs::read_to_string(&path) {
            if let Ok(s) = serde_json::from_str(&text) {
                return s;
            }
        }
        Self::default()
    }

    pub fn save(&self) {
        let path = status_path();
        if let Some(parent) = path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        if let Ok(text) = serde_json::to_string(self) {
            let _ = fs::write(path, text);
        }
    }

    pub fn from_device(st: &DeviceStatus, media_note: Option<String>) -> Self {
        Self {
            connected: st.connected,
            frames_sent: st.frames_sent,
            push_fps: st.push_fps,
            last_error: st.last_error.clone(),
            media_note,
        }
    }
}
