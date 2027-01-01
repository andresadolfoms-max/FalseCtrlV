use std::fs;
use std::path::{Path, PathBuf};

use directories::ProjectDirs;
use global_hotkey::hotkey::{Code, HotKey, Modifiers};
use serde::{Deserialize, Serialize};
use thiserror::Error;

pub const DEFAULT_TRIGGER_HOTKEY: &str = "Ctrl+Alt+V";
pub const DEFAULT_KILL_SWITCH_KEY: &str = "Escape";

pub const MIN_WPM: f32 = 30.0;
pub const MAX_WPM: f32 = 140.0;
pub const DEFAULT_WPM: f32 = 65.0;

pub const MIN_VARIABILITY: f32 = 0.0;
pub const MAX_VARIABILITY: f32 = 1.0;
pub const DEFAULT_VARIABILITY: f32 = 0.35;

pub const MIN_INITIAL_DELAY_MS: u64 = 300;
pub const MAX_INITIAL_DELAY_MS: u64 = 5000;
pub const DEFAULT_INITIAL_DELAY_MS: u64 = 1500;

pub const MIN_TYPO_RATE_PERCENT: f32 = 0.0;
pub const MAX_TYPO_RATE_PERCENT: f32 = 8.0;
pub const DEFAULT_TYPO_RATE_PERCENT: f32 = 1.5;

pub const MIN_THINKING_PAUSE_WORDS: usize = 4;
pub const MAX_THINKING_PAUSE_WORDS: usize = 50;
pub const DEFAULT_THINKING_PAUSE_WORDS: usize = 14;

#[derive(Debug, Error)]
pub enum ConfigError {
    #[error("No se pudo determinar el directorio de configuración del sistema operativo.")]
    NoConfigDir,
    #[error("No se pudo acceder al archivo de configuración ({path}): {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("Error al leer el archivo TOML ({path}): {source}")]
    Parse {
        path: PathBuf,
        #[source]
        source: toml::de::Error,
    },
    #[error("Error al serializar la configuración en TOML: {0}")]
    Serialize(#[from] toml::ser::Error),
    #[error("Combinación de teclas inválida '{spec}': {reason}")]
    InvalidHotkey { spec: String, reason: String },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NewlineMode {
    #[default]
    Enter,
    ShiftEnter,
}

impl NewlineMode {
    pub fn label(self) -> &'static str {
        match self {
            Self::Enter => "Enter",
            Self::ShiftEnter => "Shift + Enter",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppConfig {
    pub wpm: f32,
    pub variability: f32,
    pub initial_delay_ms: u64,
    pub newline_mode: NewlineMode,
    pub enable_typos: bool,
    pub typo_rate_percent: f32,
    pub thinking_pause_enabled: bool,
    pub thinking_pause_every_words: usize,
    pub trigger_hotkey: String,
    pub kill_switch_key: String,
    pub minimize_to_tray_on_close: bool,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            wpm: DEFAULT_WPM,
            variability: DEFAULT_VARIABILITY,
            initial_delay_ms: DEFAULT_INITIAL_DELAY_MS,
            newline_mode: NewlineMode::Enter,
            enable_typos: false,
            typo_rate_percent: DEFAULT_TYPO_RATE_PERCENT,
            thinking_pause_enabled: true,
            thinking_pause_every_words: DEFAULT_THINKING_PAUSE_WORDS,
            trigger_hotkey: DEFAULT_TRIGGER_HOTKEY.to_string(),
            kill_switch_key: DEFAULT_KILL_SWITCH_KEY.to_string(),
            minimize_to_tray_on_close: true,
        }
    }
}

impl AppConfig {
    /// Clamps all numeric values to safe ranges and repairs invalid hotkey strings.
    pub fn sanitize(&mut self) {
        if !self.wpm.is_finite() {
            self.wpm = DEFAULT_WPM;
        }
        self.wpm = self.wpm.clamp(MIN_WPM, MAX_WPM);

        if !self.variability.is_finite() {
            self.variability = DEFAULT_VARIABILITY;
        }
        self.variability = self.variability.clamp(MIN_VARIABILITY, MAX_VARIABILITY);

        self.initial_delay_ms = self
            .initial_delay_ms
            .clamp(MIN_INITIAL_DELAY_MS, MAX_INITIAL_DELAY_MS);

        if !self.typo_rate_percent.is_finite() {
            self.typo_rate_percent = DEFAULT_TYPO_RATE_PERCENT;
        }
        self.typo_rate_percent = self
            .typo_rate_percent
            .clamp(MIN_TYPO_RATE_PERCENT, MAX_TYPO_RATE_PERCENT);

        self.thinking_pause_every_words = self
            .thinking_pause_every_words
            .clamp(MIN_THINKING_PAUSE_WORDS, MAX_THINKING_PAUSE_WORDS);

        if let Ok(hk) = parse_hotkey(&self.trigger_hotkey) {
            self.trigger_hotkey = format_hotkey(&hk);
        } else {
            self.trigger_hotkey = DEFAULT_TRIGGER_HOTKEY.to_string();
        }

        if let Ok(ks) = parse_hotkey(&self.kill_switch_key) {
            self.kill_switch_key = format_hotkey(&ks);
        } else {
            self.kill_switch_key = DEFAULT_KILL_SWITCH_KEY.to_string();
        }
    }

    pub fn parse_trigger_hotkey(&self) -> Result<HotKey, ConfigError> {
        parse_hotkey(&self.trigger_hotkey)
    }

    pub fn parse_kill_switch(&self) -> Result<HotKey, ConfigError> {
        parse_hotkey(&self.kill_switch_key)
    }
}

pub fn config_file_path() -> Result<PathBuf, ConfigError> {
    let dirs =
        ProjectDirs::from("io", "falsectrlv", "FalseCtrlV").ok_or(ConfigError::NoConfigDir)?;
    Ok(dirs.config_dir().join("config.toml"))
}

/// Loads configuration from disk. Returns defaults and an optional user-facing warning on error.
pub fn load_config() -> (AppConfig, Option<String>) {
    let path = match config_file_path() {
        Ok(p) => p,
        Err(err) => return (AppConfig::default(), Some(err.to_string())),
    };
    load_config_from_path(&path)
}

pub fn load_config_from_path(path: &Path) -> (AppConfig, Option<String>) {
    if !path.exists() {
        return (AppConfig::default(), None);
    }

    let raw = match fs::read_to_string(path) {
        Ok(content) => content,
        Err(source) => {
            let err = ConfigError::Io {
                path: path.to_path_buf(),
                source,
            };
            return (
                AppConfig::default(),
                Some(format!("{err}. Se usarán valores predeterminados.")),
            );
        }
    };

    match toml::from_str::<AppConfig>(&raw) {
        Ok(mut cfg) => {
            cfg.sanitize();
            (cfg, None)
        }
        Err(source) => {
            let err = ConfigError::Parse {
                path: path.to_path_buf(),
                source,
            };
            (
                AppConfig::default(),
                Some(format!("{err}. Se usarán valores predeterminados.")),
            )
        }
    }
}

pub fn save_config(cfg: &AppConfig) -> Result<PathBuf, ConfigError> {
    let path = config_file_path()?;
    save_config_to_path(cfg, &path)?;
    Ok(path)
}

pub fn save_config_to_path(cfg: &AppConfig, path: &Path) -> Result<(), ConfigError> {
    let mut sanitized = cfg.clone();
    sanitized.sanitize();

    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|source| ConfigError::Io {
            path: parent.to_path_buf(),
            source,
        })?;
    }

    let serialized = toml::to_string_pretty(&sanitized)?;
    let tmp_path = path.with_extension("toml.tmp");
    fs::write(&tmp_path, serialized).map_err(|source| ConfigError::Io {
        path: tmp_path.clone(),
        source,
    })?;
    fs::rename(&tmp_path, path).map_err(|source| ConfigError::Io {
        path: path.to_path_buf(),
        source,
    })?;
    Ok(())
}

/// Parses human-friendly hotkey strings such as `"Ctrl+Alt+V"`, `"Ctrl+Shift+Y"`, or `"Escape"`.
pub fn parse_hotkey(spec: &str) -> Result<HotKey, ConfigError> {
    let trimmed = spec.trim();
    if trimmed.is_empty() {
        return Err(ConfigError::InvalidHotkey {
            spec: spec.to_string(),
            reason: "la cadena está vacía".to_string(),
        });
    }

    let mut mods = Modifiers::empty();
    let mut main_key: Option<Code> = None;

    for raw_token in trimmed.split('+') {
        let token = raw_token.trim();
        if token.is_empty() {
            return Err(ConfigError::InvalidHotkey {
                spec: spec.to_string(),
                reason: "hay un separador '+' sin tecla".to_string(),
            });
        }

        let upper = token.to_ascii_uppercase();
        match upper.as_str() {
            "CTRL" | "CONTROL" => {
                if main_key.is_some() {
                    return Err(ConfigError::InvalidHotkey {
                        spec: spec.to_string(),
                        reason: "los modificadores deben ir antes de la tecla principal"
                            .to_string(),
                    });
                }
                mods |= Modifiers::CONTROL;
            }
            "ALT" | "OPTION" => {
                if main_key.is_some() {
                    return Err(ConfigError::InvalidHotkey {
                        spec: spec.to_string(),
                        reason: "los modificadores deben ir antes de la tecla principal"
                            .to_string(),
                    });
                }
                mods |= Modifiers::ALT;
            }
            "SHIFT" => {
                if main_key.is_some() {
                    return Err(ConfigError::InvalidHotkey {
                        spec: spec.to_string(),
                        reason: "los modificadores deben ir antes de la tecla principal"
                            .to_string(),
                    });
                }
                mods |= Modifiers::SHIFT;
            }
            "WIN" | "SUPER" | "META" | "CMD" => {
                if main_key.is_some() {
                    return Err(ConfigError::InvalidHotkey {
                        spec: spec.to_string(),
                        reason: "los modificadores deben ir antes de la tecla principal"
                            .to_string(),
                    });
                }
                mods |= Modifiers::META;
            }
            _ => {
                if main_key.is_some() {
                    return Err(ConfigError::InvalidHotkey {
                        spec: spec.to_string(),
                        reason: "solo se permite una tecla principal".to_string(),
                    });
                }
                let code = parse_key_code(&upper).ok_or_else(|| ConfigError::InvalidHotkey {
                    spec: spec.to_string(),
                    reason: format!("tecla no reconocida: '{token}'"),
                })?;
                main_key = Some(code);
            }
        }
    }

    let key = main_key.ok_or_else(|| ConfigError::InvalidHotkey {
        spec: spec.to_string(),
        reason: "falta la tecla principal".to_string(),
    })?;

    let opt_mods = if mods.is_empty() { None } else { Some(mods) };
    Ok(HotKey::new(opt_mods, key))
}

pub fn format_hotkey(hotkey: &HotKey) -> String {
    let mut parts = Vec::with_capacity(5);
    if hotkey.mods.contains(Modifiers::CONTROL) {
        parts.push("Ctrl");
    }
    if hotkey.mods.contains(Modifiers::ALT) {
        parts.push("Alt");
    }
    if hotkey.mods.contains(Modifiers::SHIFT) {
        parts.push("Shift");
    }
    if hotkey.mods.contains(Modifiers::META) {
        parts.push("Win");
    }
    let key_name = format_key_code(hotkey.key);
    let mut out = parts.join("+");
    if !out.is_empty() {
        out.push('+');
    }
    out.push_str(key_name);
    out
}

fn parse_key_code(upper: &str) -> Option<Code> {
    let code = match upper {
        "A" | "KEYA" => Code::KeyA,
        "B" | "KEYB" => Code::KeyB,
        "C" | "KEYC" => Code::KeyC,
        "D" | "KEYD" => Code::KeyD,
        "E" | "KEYE" => Code::KeyE,
        "F" | "KEYF" => Code::KeyF,
        "G" | "KEYG" => Code::KeyG,
        "H" | "KEYH" => Code::KeyH,
        "I" | "KEYI" => Code::KeyI,
        "J" | "KEYJ" => Code::KeyJ,
        "K" | "KEYK" => Code::KeyK,
        "L" | "KEYL" => Code::KeyL,
        "M" | "KEYM" => Code::KeyM,
        "N" | "KEYN" => Code::KeyN,
        "O" | "KEYO" => Code::KeyO,
        "P" | "KEYP" => Code::KeyP,
        "Q" | "KEYQ" => Code::KeyQ,
        "R" | "KEYR" => Code::KeyR,
        "S" | "KEYS" => Code::KeyS,
        "T" | "KEYT" => Code::KeyT,
        "U" | "KEYU" => Code::KeyU,
        "V" | "KEYV" => Code::KeyV,
        "W" | "KEYW" => Code::KeyW,
        "X" | "KEYX" => Code::KeyX,
        "Y" | "KEYY" => Code::KeyY,
        "Z" | "KEYZ" => Code::KeyZ,
        "0" | "DIGIT0" => Code::Digit0,
        "1" | "DIGIT1" => Code::Digit1,
        "2" | "DIGIT2" => Code::Digit2,
        "3" | "DIGIT3" => Code::Digit3,
        "4" | "DIGIT4" => Code::Digit4,
        "5" | "DIGIT5" => Code::Digit5,
        "6" | "DIGIT6" => Code::Digit6,
        "7" | "DIGIT7" => Code::Digit7,
        "8" | "DIGIT8" => Code::Digit8,
        "9" | "DIGIT9" => Code::Digit9,
        "F1" => Code::F1,
        "F2" => Code::F2,
        "F3" => Code::F3,
        "F4" => Code::F4,
        "F5" => Code::F5,
        "F6" => Code::F6,
        "F7" => Code::F7,
        "F8" => Code::F8,
        "F9" => Code::F9,
        "F10" => Code::F10,
        "F11" => Code::F11,
        "F12" => Code::F12,
        "ESC" | "ESCAPE" => Code::Escape,
        "PAUSE" | "BREAK" => Code::Pause,
        "SCROLLLOCK" | "SCRLK" => Code::ScrollLock,
        "INSERT" | "INS" => Code::Insert,
        "DELETE" | "DEL" => Code::Delete,
        "HOME" => Code::Home,
        "END" => Code::End,
        "PAGEUP" | "PGUP" => Code::PageUp,
        "PAGEDOWN" | "PGDN" => Code::PageDown,
        "SPACE" => Code::Space,
        "TAB" => Code::Tab,
        "ENTER" | "RETURN" => Code::Enter,
        "BACKSPACE" => Code::Backspace,
        _ => return None,
    };
    Some(code)
}

pub fn format_key_code(code: Code) -> &'static str {
    match code {
        Code::KeyA => "A",
        Code::KeyB => "B",
        Code::KeyC => "C",
        Code::KeyD => "D",
        Code::KeyE => "E",
        Code::KeyF => "F",
        Code::KeyG => "G",
        Code::KeyH => "H",
        Code::KeyI => "I",
        Code::KeyJ => "J",
        Code::KeyK => "K",
        Code::KeyL => "L",
        Code::KeyM => "M",
        Code::KeyN => "N",
        Code::KeyO => "O",
        Code::KeyP => "P",
        Code::KeyQ => "Q",
        Code::KeyR => "R",
        Code::KeyS => "S",
        Code::KeyT => "T",
        Code::KeyU => "U",
        Code::KeyV => "V",
        Code::KeyW => "W",
        Code::KeyX => "X",
        Code::KeyY => "Y",
        Code::KeyZ => "Z",
        Code::Digit0 => "0",
        Code::Digit1 => "1",
        Code::Digit2 => "2",
        Code::Digit3 => "3",
        Code::Digit4 => "4",
        Code::Digit5 => "5",
        Code::Digit6 => "6",
        Code::Digit7 => "7",
        Code::Digit8 => "8",
        Code::Digit9 => "9",
        Code::F1 => "F1",
        Code::F2 => "F2",
        Code::F3 => "F3",
        Code::F4 => "F4",
        Code::F5 => "F5",
        Code::F6 => "F6",
        Code::F7 => "F7",
        Code::F8 => "F8",
        Code::F9 => "F9",
        Code::F10 => "F10",
        Code::F11 => "F11",
        Code::F12 => "F12",
        Code::Escape => "Escape",
        Code::Pause => "Pause",
        Code::ScrollLock => "ScrollLock",
        Code::Insert => "Insert",
        Code::Delete => "Delete",
        Code::Home => "Home",
        Code::End => "End",
        Code::PageUp => "PageUp",
        Code::PageDown => "PageDown",
        Code::Space => "Space",
        Code::Tab => "Tab",
        Code::Enter => "Enter",
        Code::Backspace => "Backspace",
        _ => "Unknown",
    }
}

pub const PRESET_TRIGGER_HOTKEYS: &[&str] = &[
    "Ctrl+Alt+V",
    "Ctrl+Shift+Y",
    "Ctrl+Alt+T",
    "Ctrl+Shift+F9",
    "Alt+F8",
];

pub const PRESET_KILL_SWITCH_KEYS: &[&str] = &[
    "Escape",
    "Pause",
    "F12",
    "ScrollLock",
    "Ctrl+Escape",
    "Ctrl+Shift+Escape",
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_and_format_hotkeys() {
        let hk = parse_hotkey("ctrl + alt + v").expect("valid trigger hotkey");
        assert_eq!(format_hotkey(&hk), "Ctrl+Alt+V");

        let ks = parse_hotkey("ESC").expect("valid escape alias");
        assert_eq!(format_hotkey(&ks), "Escape");

        let combo = parse_hotkey("control+shift+y").expect("valid combo");
        assert_eq!(format_hotkey(&combo), "Ctrl+Shift+Y");

        assert!(parse_hotkey("").is_err());
        assert!(parse_hotkey("V+Ctrl").is_err());
        assert!(parse_hotkey("Ctrl+A+B").is_err());
        assert!(parse_hotkey("Ctrl+TeclaRara").is_err());
    }

    #[test]
    fn sanitize_clamps_out_of_range_and_nan() {
        let mut cfg = AppConfig {
            wpm: f32::NAN,
            variability: 4.5,
            initial_delay_ms: 10,
            typo_rate_percent: -5.0,
            thinking_pause_every_words: 999,
            trigger_hotkey: "invalid".to_string(),
            kill_switch_key: "".to_string(),
            ..AppConfig::default()
        };
        cfg.sanitize();
        assert_eq!(cfg.wpm, DEFAULT_WPM);
        assert_eq!(cfg.variability, MAX_VARIABILITY);
        assert_eq!(cfg.initial_delay_ms, MIN_INITIAL_DELAY_MS);
        assert_eq!(cfg.typo_rate_percent, MIN_TYPO_RATE_PERCENT);
        assert_eq!(cfg.thinking_pause_every_words, MAX_THINKING_PAUSE_WORDS);
        assert_eq!(cfg.trigger_hotkey, DEFAULT_TRIGGER_HOTKEY);
        assert_eq!(cfg.kill_switch_key, DEFAULT_KILL_SWITCH_KEY);
    }

    #[test]
    fn save_and_load_toml_roundtrip() {
        let temp_dir =
            std::env::temp_dir().join(format!("false-ctrl-v-config-test-{}", std::process::id()));
        let path = temp_dir.join("config.toml");

        let original = AppConfig {
            wpm: 88.0,
            variability: 0.55,
            initial_delay_ms: 2100,
            newline_mode: NewlineMode::ShiftEnter,
            enable_typos: true,
            typo_rate_percent: 2.25,
            thinking_pause_enabled: false,
            thinking_pause_every_words: 20,
            trigger_hotkey: "Ctrl+Shift+Y".to_string(),
            kill_switch_key: "F12".to_string(),
            minimize_to_tray_on_close: false,
        };

        save_config_to_path(&original, &path).expect("save config succeeds");
        let (loaded, warning) = load_config_from_path(&path);
        assert!(warning.is_none());
        assert_eq!(loaded, original);

        let _ = fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn corrupted_toml_returns_defaults_and_warning() {
        let temp_dir = std::env::temp_dir().join(format!(
            "false-ctrl-v-bad-config-test-{}",
            std::process::id()
        ));
        let path = temp_dir.join("config.toml");
        fs::create_dir_all(&temp_dir).expect("create temp dir");
        fs::write(&path, "wpm = [[[not valid toml").expect("write corrupted file");

        let (loaded, warning) = load_config_from_path(&path);
        assert!(warning.is_some());
        assert_eq!(loaded, AppConfig::default());

        let _ = fs::remove_dir_all(&temp_dir);
    }
}
