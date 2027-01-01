//! What WikiHub remembers: look, language, and the last list so that the window is full at once.
use crate::catalog::Tool;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

static GERMAN: AtomicBool = AtomicBool::new(false);

/// Text in the chosen language.
pub fn t(de: &'static str, en: &'static str) -> &'static str {
    if GERMAN.load(Relaxed) { de } else { en }
}

pub fn speak(german: bool) {
    GERMAN.store(german, Relaxed);
}

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub german: bool,
    /// "light" (default), "dark" or "system" (like Windows).
    pub mode: String,
    /// Id of the colour theme.
    pub colors: String,
    /// Look for updates in the background and tell about them.
    pub watch: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Settings { german: windows_is_german(), mode: crate::palette::DEFAULT_MODE.id().into(), colors: crate::palette::DEFAULT_ID.into(), watch: true }
    }
}

fn windows_is_german() -> bool {
    winreg::RegKey::predef(winreg::enums::HKEY_CURRENT_USER)
        .open_subkey("Control Panel\\International")
        .and_then(|k| k.get_value::<String, _>("LocaleName"))
        .is_ok_and(|l| l.to_lowercase().starts_with("de"))
}

fn file(name: &str) -> PathBuf {
    std::env::var_os("WIKIHUB_HOME").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(std::env::var_os("APPDATA").unwrap_or_default()).join("WikiHub")).join(name)
}

fn read<T: serde::de::DeserializeOwned>(name: &str) -> Option<T> {
    serde_json::from_slice(&std::fs::read(file(name)).ok()?).ok()
}

/// Writes a new file first, so that a crash never leaves half of one.
fn write<T: Serialize>(name: &str, what: &T) {
    let (to, part) = (file(name), file(&format!("{name}.part")));
    let Ok(text) = serde_json::to_vec_pretty(what) else { return };
    let _ = to.parent().map(std::fs::create_dir_all);
    if std::fs::write(&part, text).is_ok() {
        let _ = std::fs::rename(part, to);
    }
}

pub fn load() -> Settings {
    read("settings.json").unwrap_or_default()
}

pub fn save(s: &Settings) {
    write("settings.json", s);
}

pub fn last_list() -> Vec<Tool> {
    read("tools.json").unwrap_or_default()
}

pub fn keep_list(l: &Vec<Tool>) {
    write("tools.json", l);
}

/// The updates that were last told about.
pub fn last_told() -> Vec<String> {
    read("told.json").unwrap_or_default()
}

pub fn keep_told(l: &Vec<String>) {
    write("told.json", l);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_broken_or_old_file_does_no_harm() {
        let s: Settings = serde_json::from_str(r#"{"colors": "flow", "gone": 1}"#).unwrap();
        assert_eq!((s.colors.as_str(), s.mode.as_str()), ("flow", "light"));
        assert!(serde_json::from_str::<Settings>("{").is_err());
    }
}
