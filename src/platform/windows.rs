use std::mem::size_of;

use global_hotkey::hotkey::{Code, HotKey, Modifiers};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_EXTENDEDKEY,
    KEYEVENTF_KEYUP, KEYEVENTF_UNICODE, MAPVK_VK_TO_VSC, MapVirtualKeyW, SendInput, VK_0, VK_1,
    VK_2, VK_3, VK_4, VK_5, VK_6, VK_7, VK_8, VK_9, VK_A, VK_B, VK_BACK, VK_C, VK_CONTROL, VK_D,
    VK_DELETE, VK_E, VK_END, VK_ESCAPE, VK_F, VK_F1, VK_F2, VK_F3, VK_F4, VK_F5, VK_F6, VK_F7,
    VK_F8, VK_F9, VK_F10, VK_F11, VK_F12, VK_G, VK_H, VK_HOME, VK_I, VK_INSERT, VK_J, VK_K, VK_L,
    VK_LCONTROL, VK_LMENU, VK_LSHIFT, VK_LWIN, VK_M, VK_MENU, VK_N, VK_NEXT, VK_O, VK_P, VK_PAUSE,
    VK_PRIOR, VK_Q, VK_R, VK_RCONTROL, VK_RETURN, VK_RMENU, VK_RSHIFT, VK_RWIN, VK_S, VK_SCROLL,
    VK_SHIFT, VK_SPACE, VK_T, VK_TAB, VK_U, VK_V, VK_W, VK_X, VK_Y, VK_Z,
};

use super::{ControlKey, InputBackend, PlatformError, encode_char_utf16};

pub struct WindowsInputBackend;

impl WindowsInputBackend {
    pub fn new() -> Self {
        Self
    }

    fn send_inputs(inputs: &[INPUT]) -> Result<(), PlatformError> {
        if inputs.is_empty() {
            return Ok(());
        }
        let expected = u32::try_from(inputs.len()).map_err(|_| {
            PlatformError::InjectFailed("demasiados eventos de entrada".to_string())
        })?;
        let cb_size = i32::try_from(size_of::<INPUT>())
            .map_err(|_| PlatformError::InjectFailed("tamaño de INPUT inválido".to_string()))?;

        // SAFETY: `inputs` points to a valid, initialized slice of `INPUT` structs
        // with length `expected` and element size `cb_size`.
        let sent = unsafe { SendInput(expected, inputs.as_ptr(), cb_size) };
        if sent != expected {
            return Err(PlatformError::SendInputBlocked {
                sent,
                expected,
                os_error: std::io::Error::last_os_error(),
            });
        }
        Ok(())
    }

    fn unicode_input(code_unit: u16, key_up: bool) -> INPUT {
        let mut flags = KEYEVENTF_UNICODE;
        if key_up {
            flags |= KEYEVENTF_KEYUP;
        }
        INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: 0,
                    wScan: code_unit,
                    dwFlags: flags,
                    time: 0,
                    dwExtraInfo: 0,
                },
            },
        }
    }

    fn vk_input(vk: u16, extended: bool, key_up: bool) -> INPUT {
        // SAFETY: `MapVirtualKeyW` is a stateless user32 query taking integer codes.
        let scan_code = unsafe { MapVirtualKeyW(u32::from(vk), MAPVK_VK_TO_VSC) } as u16;
        let mut flags = 0;
        if extended {
            flags |= KEYEVENTF_EXTENDEDKEY;
        }
        if key_up {
            flags |= KEYEVENTF_KEYUP;
        }
        INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: vk,
                    wScan: scan_code,
                    dwFlags: flags,
                    time: 0,
                    dwExtraInfo: 0,
                },
            },
        }
    }

    fn is_vk_down(vk: u16) -> bool {
        // SAFETY: `GetAsyncKeyState` is a stateless user32 query taking a VK integer code.
        let state = unsafe { GetAsyncKeyState(i32::from(vk)) };
        (state as u16 & 0x8000) != 0
    }

    fn control_key_vk(key: ControlKey) -> (u16, bool) {
        match key {
            ControlKey::Enter => (VK_RETURN, false),
            ControlKey::Backspace => (VK_BACK, false),
            ControlKey::Tab => (VK_TAB, false),
            ControlKey::Shift => (VK_LSHIFT, false),
        }
    }

    fn code_to_vk(code: Code) -> Option<u16> {
        let vk = match code {
            Code::KeyA => VK_A,
            Code::KeyB => VK_B,
            Code::KeyC => VK_C,
            Code::KeyD => VK_D,
            Code::KeyE => VK_E,
            Code::KeyF => VK_F,
            Code::KeyG => VK_G,
            Code::KeyH => VK_H,
            Code::KeyI => VK_I,
            Code::KeyJ => VK_J,
            Code::KeyK => VK_K,
            Code::KeyL => VK_L,
            Code::KeyM => VK_M,
            Code::KeyN => VK_N,
            Code::KeyO => VK_O,
            Code::KeyP => VK_P,
            Code::KeyQ => VK_Q,
            Code::KeyR => VK_R,
            Code::KeyS => VK_S,
            Code::KeyT => VK_T,
            Code::KeyU => VK_U,
            Code::KeyV => VK_V,
            Code::KeyW => VK_W,
            Code::KeyX => VK_X,
            Code::KeyY => VK_Y,
            Code::KeyZ => VK_Z,
            Code::Digit0 => VK_0,
            Code::Digit1 => VK_1,
            Code::Digit2 => VK_2,
            Code::Digit3 => VK_3,
            Code::Digit4 => VK_4,
            Code::Digit5 => VK_5,
            Code::Digit6 => VK_6,
            Code::Digit7 => VK_7,
            Code::Digit8 => VK_8,
            Code::Digit9 => VK_9,
            Code::F1 => VK_F1,
            Code::F2 => VK_F2,
            Code::F3 => VK_F3,
            Code::F4 => VK_F4,
            Code::F5 => VK_F5,
            Code::F6 => VK_F6,
            Code::F7 => VK_F7,
            Code::F8 => VK_F8,
            Code::F9 => VK_F9,
            Code::F10 => VK_F10,
            Code::F11 => VK_F11,
            Code::F12 => VK_F12,
            Code::Escape => VK_ESCAPE,
            Code::Pause => VK_PAUSE,
            Code::ScrollLock => VK_SCROLL,
            Code::Insert => VK_INSERT,
            Code::Delete => VK_DELETE,
            Code::Home => VK_HOME,
            Code::End => VK_END,
            Code::PageUp => VK_PRIOR,
            Code::PageDown => VK_NEXT,
            Code::Space => VK_SPACE,
            Code::Tab => VK_TAB,
            Code::Enter => VK_RETURN,
            Code::Backspace => VK_BACK,
            _ => return None,
        };
        Some(vk)
    }
}

impl Default for WindowsInputBackend {
    fn default() -> Self {
        Self::new()
    }
}

impl InputBackend for WindowsInputBackend {
    fn key_down_char(&mut self, ch: char) -> Result<(), PlatformError> {
        let (units, len) = encode_char_utf16(ch);
        let mut batch = Vec::with_capacity(len);
        for &unit in &units[..len] {
            batch.push(Self::unicode_input(unit, false));
        }
        Self::send_inputs(&batch)
    }

    fn key_up_char(&mut self, ch: char) -> Result<(), PlatformError> {
        let (units, len) = encode_char_utf16(ch);
        let mut batch = Vec::with_capacity(len);
        for &unit in &units[..len] {
            batch.push(Self::unicode_input(unit, true));
        }
        Self::send_inputs(&batch)
    }

    fn key_down_control(&mut self, key: ControlKey) -> Result<(), PlatformError> {
        let (vk, extended) = Self::control_key_vk(key);
        let input = Self::vk_input(vk, extended, false);
        Self::send_inputs(&[input])
    }

    fn key_up_control(&mut self, key: ControlKey) -> Result<(), PlatformError> {
        let (vk, extended) = Self::control_key_vk(key);
        let input = Self::vk_input(vk, extended, true);
        Self::send_inputs(&[input])
    }

    fn is_any_modifier_pressed(&self) -> bool {
        const MOD_VKS: &[u16] = &[
            VK_CONTROL,
            VK_LCONTROL,
            VK_RCONTROL,
            VK_MENU,
            VK_LMENU,
            VK_RMENU,
            VK_SHIFT,
            VK_LSHIFT,
            VK_RSHIFT,
            VK_LWIN,
            VK_RWIN,
        ];
        MOD_VKS.iter().any(|&vk| Self::is_vk_down(vk))
    }

    fn release_all_modifiers(&mut self) -> Result<(), PlatformError> {
        let releases = [
            Self::vk_input(VK_LSHIFT, false, true),
            Self::vk_input(VK_RSHIFT, true, true),
            Self::vk_input(VK_LCONTROL, false, true),
            Self::vk_input(VK_RCONTROL, true, true),
            Self::vk_input(VK_LMENU, false, true),
            Self::vk_input(VK_RMENU, true, true),
            Self::vk_input(VK_LWIN, true, true),
            Self::vk_input(VK_RWIN, true, true),
        ];
        Self::send_inputs(&releases)
    }

    fn is_kill_switch_pressed(&self, key: &HotKey) -> bool {
        let Some(main_vk) = Self::code_to_vk(key.key) else {
            return false;
        };
        if !Self::is_vk_down(main_vk) {
            return false;
        }
        if key.mods.contains(Modifiers::CONTROL)
            && !(Self::is_vk_down(VK_CONTROL)
                || Self::is_vk_down(VK_LCONTROL)
                || Self::is_vk_down(VK_RCONTROL))
        {
            return false;
        }
        if key.mods.contains(Modifiers::ALT)
            && !(Self::is_vk_down(VK_MENU)
                || Self::is_vk_down(VK_LMENU)
                || Self::is_vk_down(VK_RMENU))
        {
            return false;
        }
        if key.mods.contains(Modifiers::SHIFT)
            && !(Self::is_vk_down(VK_SHIFT)
                || Self::is_vk_down(VK_LSHIFT)
                || Self::is_vk_down(VK_RSHIFT))
        {
            return false;
        }
        if key.mods.contains(Modifiers::META)
            && !(Self::is_vk_down(VK_LWIN) || Self::is_vk_down(VK_RWIN))
        {
            return false;
        }
        true
    }
}
