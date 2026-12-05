use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Clone, Copy, PartialEq, Serialize, Deserialize)]
pub enum GameAction {
    Nothing,
    Hide,
    MoveToOther,
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub music: bool,
    pub messages: bool,
    pub idle_pill: bool,
    pub show_art: bool,
    pub show_avatars: bool,
    pub notif_secs: f32,
    pub top_offset: f32,
    pub scale: f32,
    pub opacity: f32,
    pub blocklist: String,
    pub autostart: bool,
    /// Имя монитора (например \\.\DISPLAY2). Пусто — основной.
    pub monitor: String,
    pub game_action: GameAction,
    /// Сколько окон острова может быть одновременно (1–4).
    pub max_cards: u8,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            music: true,
            messages: true,
            idle_pill: true,
            show_art: true,
            show_avatars: true,
            notif_secs: 5.0,
            top_offset: 6.0,
            scale: 1.0,
            opacity: 1.0,
            blocklist: "Windows.System, SecurityAndMaintenance".into(),
            autostart: false,
            monitor: String::new(),
            game_action: GameAction::Hide,
            max_cards: 3,
        }
    }
}

fn path() -> Option<PathBuf> {
    dirs::config_dir().map(|d| d.join("DynamicIslandWin").join("settings.json"))
}

impl Settings {
    pub fn load() -> Self {
        path()
            .and_then(|p| std::fs::read_to_string(p).ok())
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default()
    }

    pub fn save(&self) {
        if let Some(p) = path() {
            if let Some(dir) = p.parent() {
                let _ = std::fs::create_dir_all(dir);
            }
            if let Ok(s) = serde_json::to_string_pretty(self) {
                let _ = std::fs::write(p, s);
            }
        }
    }
}

/// Добавляет / убирает программу из автозапуска Windows (HKCU\...\Run).
pub fn set_autostart(on: bool) {
    use winreg::enums::*;
    use winreg::RegKey;

    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    if let Ok(key) = hkcu.open_subkey_with_flags(
        "Software\\Microsoft\\Windows\\CurrentVersion\\Run",
        KEY_SET_VALUE,
    ) {
        if on {
            if let Ok(exe) = std::env::current_exe() {
                let value = format!("\"{}\"", exe.display());
                let _ = key.set_value("DynamicIslandWin", &value);
            }
        } else {
            let _ = key.delete_value("DynamicIslandWin");
        }
    }
}
