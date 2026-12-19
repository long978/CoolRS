//! 应用数据目录：`%APPDATA%\coolrs`。若仅有旧目录 `deepcoor`，启动时迁过来。

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

const DIR_NAME: &str = "coolrs";
const LEGACY_DIR_NAME: &str = "deepcoor";

pub fn config_dir() -> PathBuf {
    static DIR: OnceLock<PathBuf> = OnceLock::new();
    DIR.get_or_init(resolve_config_dir).clone()
}

fn config_base() -> PathBuf {
    dirs::config_dir().unwrap_or_else(|| PathBuf::from("."))
}

fn resolve_config_dir() -> PathBuf {
    let base = config_base();
    let new = base.join(DIR_NAME);
    let old = base.join(LEGACY_DIR_NAME);
    if !new.exists() && old.exists() {
        if std::fs::rename(&old, &new).is_err() {
            return old;
        }
    }
    new
}

/// 把旧配置里指向 `%APPDATA%\deepcoor\...` 的绝对路径改到当前目录。
pub fn migrate_stored_path(path: &str) -> String {
    let new_dir = config_dir();
    let old_dir = config_base().join(LEGACY_DIR_NAME);
    let old_win = old_dir.to_string_lossy().replace('/', "\\");
    let new_win = new_dir.to_string_lossy().replace('/', "\\");
    let normalized = path.replace('/', "\\");
    if starts_with_ignore_ascii_case(&normalized, &old_win) {
        return format!("{new_win}{}", &normalized[old_win.len()..]);
    }
    if !Path::new(path).exists() {
        if let Some(name) = Path::new(path).file_name() {
            let candidate = new_dir.join("media").join(name);
            if candidate.exists() {
                return candidate.to_string_lossy().into_owned();
            }
        }
    }
    path.to_string()
}

fn starts_with_ignore_ascii_case(value: &str, prefix: &str) -> bool {
    value.len() >= prefix.len()
        && value.as_bytes()[..prefix.len()].eq_ignore_ascii_case(prefix.as_bytes())
}
