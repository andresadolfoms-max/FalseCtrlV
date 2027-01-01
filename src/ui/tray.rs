use std::sync::Arc;

use crossbeam_channel::{Receiver, unbounded};
use tray_icon::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};

pub const ICON_SIZE: u32 = 32;

const MENU_TOGGLE_ID: &str = "toggle_window";
const MENU_STOP_ID: &str = "stop_typing";
const MENU_QUIT_ID: &str = "quit_app";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayAction {
    ToggleWindow,
    StopTyping,
    Quit,
}

/// Procedurally builds a crisp 32x32 RGBA badge icon shared by the window and system tray.
pub fn generate_app_icon_rgba() -> Vec<u8> {
    let size = ICON_SIZE as usize;
    let mut rgba = vec![0u8; size * size * 4];

    let set_px = |buf: &mut [u8], x: usize, y: usize, color: [u8; 4]| {
        if x < size && y < size {
            let idx = (y * size + x) * 4;
            buf[idx..idx + 4].copy_from_slice(&color);
        }
    };

    // Rounded dark-slate badge with subtle cyan border
    let radius = 6.0f32;
    let max_coord = (size - 1) as f32;
    for y in 0..size {
        for x in 0..size {
            let fx = x as f32;
            let fy = y as f32;
            let dx = if fx < radius {
                radius - fx
            } else if fx > max_coord - radius {
                fx - (max_coord - radius)
            } else {
                0.0
            };
            let dy = if fy < radius {
                radius - fy
            } else if fy > max_coord - radius {
                fy - (max_coord - radius)
            } else {
                0.0
            };
            let dist = (dx * dx + dy * dy).sqrt();
            if dist <= radius + 0.5 {
                let is_border =
                    dist >= radius - 1.3 || x <= 1 || x >= size - 2 || y <= 1 || y >= size - 2;
                let color = if is_border {
                    [56, 189, 248, 255] // sky-400 accent border
                } else {
                    [15, 23, 42, 255] // slate-900 background
                };
                set_px(&mut rgba, x, y, color);
            }
        }
    }

    // Minimalist keycap / typing cursor glyph (">_" inspired)
    let glyph = [226, 232, 240, 255]; // slate-200
    let accent = [56, 189, 248, 255]; // sky-400

    // Caret ">"
    for i in 0..5 {
        for thick in 0..2 {
            set_px(&mut rgba, 8 + i, 10 + i + thick, glyph);
            set_px(&mut rgba, 8 + i, 20 - i - thick, glyph);
        }
    }

    // Underscore / typing cursor "_"
    for x in 16..24 {
        for y in 19..22 {
            set_px(&mut rgba, x, y, accent);
        }
    }

    // Subtle top keycap line
    for x in 16..22 {
        set_px(&mut rgba, x, 11, [148, 163, 184, 255]);
    }

    rgba
}

pub struct AppTray {
    tray_icon: TrayIcon,
    stop_item: MenuItem,
    last_tooltip: String,
    last_stop_enabled: bool,
}

impl AppTray {
    pub fn new(
        repaint: Arc<dyn Fn() + Send + Sync>,
    ) -> Result<(Self, Receiver<TrayAction>), String> {
        let (tx, rx) = unbounded();

        let toggle_item = MenuItem::with_id(MENU_TOGGLE_ID, "Mostrar / Ocultar", true, None);
        let stop_item = MenuItem::with_id(MENU_STOP_ID, "Detener escritura", false, None);
        let sep = PredefinedMenuItem::separator();
        let quit_item = MenuItem::with_id(MENU_QUIT_ID, "Salir", true, None);

        let menu = Menu::new();
        menu.append(&toggle_item)
            .map_err(|e| format!("No se pudo armar el menú del tray: {e}"))?;
        menu.append(&stop_item)
            .map_err(|e| format!("No se pudo armar el menú del tray: {e}"))?;
        menu.append(&sep)
            .map_err(|e| format!("No se pudo armar el menú del tray: {e}"))?;
        menu.append(&quit_item)
            .map_err(|e| format!("No se pudo armar el menú del tray: {e}"))?;

        let rgba = generate_app_icon_rgba();
        let icon = Icon::from_rgba(rgba, ICON_SIZE, ICON_SIZE)
            .map_err(|e| format!("No se pudo crear el ícono de bandeja: {e}"))?;

        let tooltip = "FalseCrtlV — En espera".to_string();
        let tray_icon = TrayIconBuilder::new()
            .with_tooltip(&tooltip)
            .with_menu(Box::new(menu))
            .with_menu_on_left_click(false)
            .with_icon(icon)
            .build()
            .map_err(|e| {
                format!("No se pudo inicializar el ícono en la bandeja del sistema: {e}")
            })?;

        let tx_menu = tx.clone();
        let repaint_menu = Arc::clone(&repaint);
        MenuEvent::set_event_handler(Some(Arc::new(move |event: MenuEvent| {
            let action = match event.id().0.as_str() {
                MENU_TOGGLE_ID => Some(TrayAction::ToggleWindow),
                MENU_STOP_ID => Some(TrayAction::StopTyping),
                MENU_QUIT_ID => Some(TrayAction::Quit),
                _ => None,
            };
            if let Some(action) = action {
                let _ = tx_menu.send(action);
                repaint_menu();
            }
        })));

        TrayIconEvent::set_event_handler(Some(move |event: TrayIconEvent| {
            let should_toggle = matches!(
                event,
                TrayIconEvent::DoubleClick {
                    button: MouseButton::Left,
                    ..
                } | TrayIconEvent::Click {
                    button: MouseButton::Left,
                    button_state: MouseButtonState::Up,
                    ..
                }
            );
            if should_toggle {
                let _ = tx.send(TrayAction::ToggleWindow);
                repaint();
            }
        }));

        Ok((
            Self {
                tray_icon,
                stop_item,
                last_tooltip: tooltip,
                last_stop_enabled: false,
            },
            rx,
        ))
    }

    pub fn update_status(&mut self, tooltip: &str, stop_enabled: bool) {
        if self.last_stop_enabled != stop_enabled {
            self.stop_item.set_enabled(stop_enabled);
            self.last_stop_enabled = stop_enabled;
        }
        if self.last_tooltip != tooltip {
            let _ = self.tray_icon.set_tooltip(Some(tooltip));
            self.last_tooltip = tooltip.to_string();
        }
    }
}
