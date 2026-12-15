//! Where the app keeps its files. Mirrors Tauri's `app_config_dir()`: the
//! platform config directory joined with the bundle identifier.

use std::path::PathBuf;

/// `identifier` in `apps/desktop/src-tauri/tauri.conf.json`.
pub const APP_IDENTIFIER: &str = "dev.yapstack.app";

pub const DB_FILE: &str = "yapstack.db";

/// Sits beside [`DB_FILE`] only while the app's sync cutover swaps database files.
pub const CUTOVER_JOURNAL_FILE: &str = "yapstack.db.cutover-journal";

/// `~/Library/Application Support/dev.yapstack.app` on macOS,
/// `%APPDATA%\dev.yapstack.app` on Windows, `$XDG_CONFIG_HOME/dev.yapstack.app`
/// (or `~/.config/…`) elsewhere. `None` when the environment names no home.
pub fn app_config_dir() -> Option<PathBuf> {
    platform_config_dir().map(|dir| dir.join(APP_IDENTIFIER))
}

pub fn default_db_path() -> Option<PathBuf> {
    app_config_dir().map(|dir| dir.join(DB_FILE))
}

#[cfg(target_os = "macos")]
fn platform_config_dir() -> Option<PathBuf> {
    home().map(|h| h.join("Library").join("Application Support"))
}

#[cfg(windows)]
fn platform_config_dir() -> Option<PathBuf> {
    absolute_env("APPDATA")
}

#[cfg(not(any(target_os = "macos", windows)))]
fn platform_config_dir() -> Option<PathBuf> {
    absolute_env("XDG_CONFIG_HOME").or_else(|| home().map(|h| h.join(".config")))
}

#[cfg(not(windows))]
fn home() -> Option<PathBuf> {
    absolute_env("HOME")
}

fn absolute_env(name: &str) -> Option<PathBuf> {
    std::env::var_os(name)
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identifier_matches_tauri_conf() {
        let conf: serde_json::Value = serde_json::from_str(include_str!(
            "../../../apps/desktop/src-tauri/tauri.conf.json"
        ))
        .unwrap();
        assert_eq!(conf["identifier"], APP_IDENTIFIER);
    }

    #[test]
    fn db_path_sits_in_the_identifier_dir() {
        let path = default_db_path().expect("test environment has a home");
        assert!(path.ends_with(format!("{APP_IDENTIFIER}/{DB_FILE}")));
        #[cfg(target_os = "macos")]
        assert!(path
            .to_string_lossy()
            .contains("/Library/Application Support/"));
    }
}
