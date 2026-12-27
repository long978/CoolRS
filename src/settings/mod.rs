use serde::{Deserialize, Serialize};
use std::fs;
use std::path::PathBuf;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum TempUnit {
    Celsius,
    Fahrenheit,
}

impl TempUnit {
    pub fn format(self, celsius: f32) -> String {
        match self {
            Self::Celsius => format!("{:.0} °C", celsius),
            Self::Fahrenheit => format!("{:.0} °F", celsius * 1.8 + 32.0),
        }
    }

    pub fn format_opt(self, celsius: Option<f32>) -> String {
        celsius
            .map(|value| self.format(value))
            .unwrap_or_else(|| "—".into())
    }
}

pub fn format_watts(watts: Option<f32>) -> String {
    watts
        .map(|value| format!("{value:.0} W"))
        .unwrap_or_else(|| "—".into())
}

pub fn format_mhz(mhz: Option<u32>) -> String {
    mhz.map(|value| format!("{value} MHz"))
        .unwrap_or_else(|| "—".into())
}

pub fn format_vram(used_gb: Option<f32>, total_gb: Option<f32>) -> String {
    match (used_gb, total_gb) {
        (Some(used), Some(total)) if total > 0.0 => format!("{used:.0}/{total:.0} GB"),
        (Some(used), _) => format!("{used:.0} GB"),
        _ => "—".into(),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Language {
    ZhCn,
    EnUs,
}

impl Language {
    pub fn label(self) -> &'static str {
        match self {
            Self::ZhCn => "中文 (简体)",
            Self::EnUs => "English",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppSettings {
    pub autostart: bool,
    pub temp_unit: TempUnit,
    pub language: Language,
    pub auto_update: bool,
    pub version: String,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            autostart: true,
            temp_unit: TempUnit::Celsius,
            language: Language::ZhCn,
            auto_update: true,
            version: env!("CARGO_PKG_VERSION").into(),
        }
    }
}

impl AppSettings {
    fn path() -> PathBuf {
        crate::paths::config_dir().join("settings.json")
    }

    pub fn load() -> Self {
        let path = Self::path();
        let settings = if let Ok(text) = fs::read_to_string(&path) {
            serde_json::from_str(&text).unwrap_or_default()
        } else {
            Self::default()
        };
        settings.apply_autostart();
        settings
    }

    pub fn save(&self) {
        let path = Self::path();
        if let Some(parent) = path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        if let Ok(text) = serde_json::to_string_pretty(self) {
            let _ = fs::write(path, text);
        }
        self.apply_autostart();
    }

    fn apply_autostart(&self) {
        #[cfg(windows)]
        {
            use winreg::enums::*;
            use winreg::RegKey;
            let hkcu = RegKey::predef(HKEY_CURRENT_USER);
            let (key, _) = match hkcu.create_subkey(
                r"Software\Microsoft\Windows\CurrentVersion\Run",
            ) {
                Ok(k) => k,
                Err(_) => return,
            };
            let _ = key.delete_value("Deepcoor");
            if self.autostart {
                if let Ok(exe) = std::env::current_exe() {
                    let _ = key.set_value("CoolRS", &autostart_command(&exe));
                }
            } else {
                let _ = key.delete_value("CoolRS");
            }
        }
    }
}

/// 开机自启带上标记，托盘启动提示就能区分手动打开。
pub fn autostart_command(exe: &std::path::Path) -> String {
    format!("\"{}\" --autostart", exe.display())
}

#[cfg(test)]
mod tests {
    use super::autostart_command;
    use std::path::Path;

    #[test]
    fn autostart_command_marks_boot_launch() {
        let command = autostart_command(Path::new(r"C:\Program Files\CoolRS\coolrs.exe"));
        assert_eq!(
            command,
            "\"C:\\Program Files\\CoolRS\\coolrs.exe\" --autostart"
        );
    }
}
