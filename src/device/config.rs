//! 设备配置持久化（UI 写入，daemon 读取）。

use super::LmDeviceState;
use std::fs;
use std::path::PathBuf;

pub fn device_config_path() -> PathBuf {
    crate::paths::config_dir().join("device.json")
}

impl LmDeviceState {
    pub fn load() -> Self {
        let path = device_config_path();
        if let Ok(text) = fs::read_to_string(&path) {
            if let Ok(mut s) = serde_json::from_str::<LmDeviceState>(&text) {
                s.connected = false;
                if s.migrate_legacy_media_paths() {
                    s.save();
                }
                return s;
            }
        }
        Self::default()
    }

    pub fn save(&self) {
        let path = device_config_path();
        if let Some(parent) = path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        // 不持久化 connected
        let mut copy = self.clone();
        copy.connected = false;
        if let Ok(text) = serde_json::to_string_pretty(&copy) {
            let _ = fs::write(path, text);
        }
    }
}
