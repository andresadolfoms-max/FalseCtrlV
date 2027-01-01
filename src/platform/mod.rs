use global_hotkey::hotkey::HotKey;
use thiserror::Error;

#[cfg(target_os = "linux")]
pub mod linux;
#[cfg(target_os = "windows")]
pub mod windows;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ControlKey {
    Enter,
    Backspace,
    Tab,
    Shift,
}

#[derive(Debug, Error)]
pub enum PlatformError {
    #[cfg(target_os = "linux")]
    #[error("No se pudo inicializar el backend de entrada: {0}")]
    InitFailed(String),
    #[error(
        "SendInput solo envió {sent}/{expected} eventos ({os_error}). \
         En Windows, verificá que la ventana destino no se esté ejecutando como Administrador (restricción UIPI)."
    )]
    #[cfg(target_os = "windows")]
    SendInputBlocked {
        sent: u32,
        expected: u32,
        os_error: std::io::Error,
    },
    #[cfg(target_os = "linux")]
    #[error("No se pudo inyectar la tecla en el sistema operativo: {0}")]
    InjectFailed(String),
    #[cfg(target_os = "windows")]
    #[error("No se pudo inyectar la tecla en el sistema operativo: {0}")]
    InjectFailed(String),
    #[cfg(target_os = "linux")]
    #[error(
        "Se detectó una sesión Wayland pura sin servidor X11/XWayland disponible. \
         Por seguridad, Wayland bloquea la inyección global de teclado; ejecutá en X11/XWayland o aguardá soporte futuro vía uinput."
    )]
    WaylandUnsupported,
    #[cfg(not(any(target_os = "windows", target_os = "linux")))]
    #[error("Plataforma no soportada para inyección de teclado nativa.")]
    UnsupportedPlatform,
}

#[derive(Debug, Clone)]
pub struct PlatformInfo {
    pub os_name: &'static str,
    pub is_wayland: bool,
    pub warning: Option<String>,
    pub backend_name: &'static str,
}

pub trait InputBackend: Send {
    fn key_down_char(&mut self, ch: char) -> Result<(), PlatformError>;
    fn key_up_char(&mut self, ch: char) -> Result<(), PlatformError>;
    fn key_down_control(&mut self, key: ControlKey) -> Result<(), PlatformError>;
    fn key_up_control(&mut self, key: ControlKey) -> Result<(), PlatformError>;
    fn is_any_modifier_pressed(&self) -> bool;
    fn release_all_modifiers(&mut self) -> Result<(), PlatformError>;
    fn is_kill_switch_pressed(&self, key: &HotKey) -> bool;
}

/// Encodes a Unicode scalar value into UTF-16 code units (length 1 for BMP, 2 for surrogate pairs).
#[cfg(any(target_os = "windows", test))]
pub fn encode_char_utf16(ch: char) -> ([u16; 2], usize) {
    let mut buf = [0u16; 2];
    let encoded = ch.encode_utf16(&mut buf);
    let len = encoded.len();
    (buf, len)
}

/// Detects whether the current Linux session is running under Wayland.
#[cfg(any(target_os = "linux", test))]
pub fn is_wayland_env(wayland_display: Option<&str>, xdg_session_type: Option<&str>) -> bool {
    let has_wayland_display = wayland_display.is_some_and(|v| !v.trim().is_empty());
    let is_wayland_session = xdg_session_type.is_some_and(|v| v.eq_ignore_ascii_case("wayland"));
    has_wayland_display || is_wayland_session
}

pub fn detect_platform_info() -> PlatformInfo {
    #[cfg(target_os = "windows")]
    {
        PlatformInfo {
            os_name: "Windows",
            is_wayland: false,
            warning: None,
            backend_name: "Windows SendInput (KEYEVENTF_UNICODE + ScanCode)",
        }
    }
    #[cfg(target_os = "linux")]
    {
        let wayland_display = std::env::var("WAYLAND_DISPLAY").ok();
        let xdg_session_type = std::env::var("XDG_SESSION_TYPE").ok();
        let is_wayland = is_wayland_env(wayland_display.as_deref(), xdg_session_type.as_deref());
        let warning = if is_wayland {
            Some(
                "Sesión Wayland detectada: Wayland restringe la inyección global de teclado y los atajos globales. \
                 La escritura automática solo funcionará en ventanas XWayland o iniciando sesión en X11 (soporte futuro previsto vía uinput)."
                    .to_string(),
            )
        } else {
            None
        };
        PlatformInfo {
            os_name: "Linux",
            is_wayland,
            warning,
            backend_name: if is_wayland {
                "Linux X11/XWayland (enigo x11rb)"
            } else {
                "Linux X11 (enigo x11rb)"
            },
        }
    }
    #[cfg(not(any(target_os = "windows", target_os = "linux")))]
    {
        PlatformInfo {
            os_name: std::env::consts::OS,
            is_wayland: false,
            warning: Some("Plataforma no soportada para inyección de teclado.".to_string()),
            backend_name: "No disponible",
        }
    }
}

pub fn create_backend() -> Result<Box<dyn InputBackend>, PlatformError> {
    #[cfg(target_os = "windows")]
    {
        Ok(Box::new(windows::WindowsInputBackend::new()))
    }
    #[cfg(target_os = "linux")]
    {
        let backend = linux::LinuxInputBackend::new()?;
        Ok(Box::new(backend))
    }
    #[cfg(not(any(target_os = "windows", target_os = "linux")))]
    {
        Err(PlatformError::UnsupportedPlatform)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encode_spanish_chars_as_utf16() {
        for ch in [
            'ñ', 'Ñ', 'á', 'é', 'í', 'ó', 'ú', 'ü', '¿', '¡', '«', '»', '€',
        ] {
            let (units, len) = encode_char_utf16(ch);
            assert_eq!(len, 1);
            assert_eq!(units[0], ch as u16);
        }
        // Surrogate pair outside BMP
        let (_, len) = encode_char_utf16('😀');
        assert_eq!(len, 2);
    }

    #[test]
    fn detect_wayland_correctly() {
        assert!(is_wayland_env(Some("wayland-0"), None));
        assert!(is_wayland_env(None, Some("wayland")));
        assert!(is_wayland_env(Some("wayland-1"), Some("Wayland")));
        assert!(!is_wayland_env(Some(""), Some("x11")));
        assert!(!is_wayland_env(None, Some("x11")));
        assert!(!is_wayland_env(None, None));
    }
}
