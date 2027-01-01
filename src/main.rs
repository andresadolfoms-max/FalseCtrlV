#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod config;
mod engine;
mod platform;
mod ui;

use eframe::egui;

use crate::ui::FalseCtrlVApp;
use crate::ui::tray::{ICON_SIZE, generate_app_icon_rgba};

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

    eframe::run_native(
        "FalseCtrlV",
        options,
        Box::new(|cc| Ok(Box::new(FalseCtrlVApp::new(cc)))),
    )
}
