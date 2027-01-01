#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod config;
mod engine;
mod platform;
mod ui;

use eframe::egui;

use crate::ui::FalseCtrlVApp;
use crate::ui::tray::{ICON_SIZE, generate_app_icon_rgba};

#[cfg(target_os = "windows")]
fn show_fatal_error_dialog(message: &str) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MB_OK, MessageBoxW};

    let title: Vec<u16> = "FalseCtrlV — Error al iniciar\0".encode_utf16().collect();
    let body: Vec<u16> = format!("{message}\0").encode_utf16().collect();
    // SAFETY: Both pointers reference valid null-terminated UTF-16 buffers that outlive the call.
    unsafe {
        MessageBoxW(
            std::ptr::null_mut(),
            body.as_ptr(),
            title.as_ptr(),
            MB_OK | MB_ICONERROR,
        );
    }
}

fn main() -> eframe::Result {
    let icon = egui::IconData {
        rgba: generate_app_icon_rgba(),
        width: ICON_SIZE,
        height: ICON_SIZE,
    };

    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("FalseCtrlV")
            .with_inner_size([660.0, 560.0])
            .with_min_inner_size([520.0, 440.0])
            .with_icon(icon),
        ..Default::default()
    };

    let result = eframe::run_native(
        "FalseCtrlV",
        options,
        Box::new(|cc| Ok(Box::new(FalseCtrlVApp::new(cc)))),
    );

    #[cfg(target_os = "windows")]
    if let Err(ref err) = result {
        show_fatal_error_dialog(&format!("No se pudo abrir la interfaz gráfica:\n{err}"));
    }

    result
}
