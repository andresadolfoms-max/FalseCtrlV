use enigo::{Direction, Enigo, Key, Keyboard, Settings};
use global_hotkey::hotkey::HotKey;

use super::{ControlKey, InputBackend, PlatformError, is_wayland_env};

pub struct LinuxInputBackend {
    enigo: Enigo,
}

impl LinuxInputBackend {
    pub fn new() -> Result<Self, PlatformError> {
        let wayland_display = std::env::var("WAYLAND_DISPLAY").ok();
        let xdg_session_type = std::env::var("XDG_SESSION_TYPE").ok();
        let is_wayland = is_wayland_env(wayland_display.as_deref(), xdg_session_type.as_deref());
        let has_x11_display = std::env::var("DISPLAY")
            .ok()
            .is_some_and(|v| !v.trim().is_empty());

        if is_wayland && !has_x11_display {
            return Err(PlatformError::WaylandUnsupported);
        }

        let settings = Settings {
            linux_delay: 0,
            ..Settings::default()
        };
        let enigo = Enigo::new(&settings).map_err(|err| {
            if is_wayland {
                PlatformError::WaylandUnsupported
            } else {
                PlatformError::InitFailed(err.to_string())
            }
        })?;

        Ok(Self { enigo })
    }

    fn map_control_key(key: ControlKey) -> Key {
        match key {
            ControlKey::Enter => Key::Return,
            ControlKey::Backspace => Key::Backspace,
            ControlKey::Tab => Key::Tab,
            ControlKey::Shift => Key::LShift,
        }
    }
}

impl InputBackend for LinuxInputBackend {
    fn key_down_char(&mut self, ch: char) -> Result<(), PlatformError> {
        self.enigo
            .key(Key::Unicode(ch), Direction::Press)
            .map_err(|err| PlatformError::InjectFailed(err.to_string()))
    }

    fn key_up_char(&mut self, ch: char) -> Result<(), PlatformError> {
        self.enigo
            .key(Key::Unicode(ch), Direction::Release)
            .map_err(|err| PlatformError::InjectFailed(err.to_string()))
    }

    fn key_down_control(&mut self, key: ControlKey) -> Result<(), PlatformError> {
        self.enigo
            .key(Self::map_control_key(key), Direction::Press)
            .map_err(|err| PlatformError::InjectFailed(err.to_string()))
    }

    fn key_up_control(&mut self, key: ControlKey) -> Result<(), PlatformError> {
        self.enigo
            .key(Self::map_control_key(key), Direction::Release)
            .map_err(|err| PlatformError::InjectFailed(err.to_string()))
    }

    fn is_any_modifier_pressed(&self) -> bool {
        // Without a privileged /dev/input reader on Linux, rely on initial_delay_ms
        // so the user cleanly releases the trigger hotkey before typing begins.
        false
    }

    fn release_all_modifiers(&mut self) -> Result<(), PlatformError> {
        let keys = [Key::LShift, Key::RShift, Key::Control, Key::Alt, Key::Meta];
        let mut first_err = None;
        for key in keys {
            if let Err(err) = self.enigo.key(key, Direction::Release)
                && first_err.is_none()
            {
                first_err = Some(PlatformError::InjectFailed(err.to_string()));
            }
        }
        match first_err {
            Some(err) => Err(err),
            None => Ok(()),
        }
    }

    fn is_kill_switch_pressed(&self, _key: &HotKey) -> bool {
        // On Linux X11, kill-switch detection uses dynamic global-hotkey registration.
        false
    }
}
