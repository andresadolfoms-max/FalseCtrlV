pub mod tray;

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use crossbeam_channel::{Receiver, unbounded};
use eframe::egui;
use global_hotkey::hotkey::HotKey;
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};

use crate::config::{
    self, AppConfig, MAX_INITIAL_DELAY_MS, MAX_THINKING_PAUSE_WORDS, MAX_TYPO_RATE_PERCENT,
    MAX_VARIABILITY, MAX_WPM, MIN_INITIAL_DELAY_MS, MIN_THINKING_PAUSE_WORDS,
    MIN_TYPO_RATE_PERCENT, MIN_VARIABILITY, MIN_WPM, NewlineMode, PRESET_KILL_SWITCH_KEYS,
    PRESET_TRIGGER_HOTKEYS,
};
use crate::engine::typer::{AbortReason, TyperController, TyperState};
use crate::engine::{compute_text_stats, format_duration_es};
use crate::platform::{self, PlatformInfo};
use crate::ui::tray::{AppTray, TrayAction};

const UNARMED_HOTKEY_ID: u64 = u64::MAX;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ActiveTab {
    Main,
    Settings,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BannerKind {
    Info,
    Warning,
    Error,
}

#[derive(Debug, Clone)]
struct StatusBanner {
    kind: BannerKind,
    text: String,
}

pub struct FalseCtrlVApp {
    config: AppConfig,
    config_path_display: String,
    text_buffer: String,
    active_tab: ActiveTab,
    platform_info: PlatformInfo,
    banner: Option<StatusBanner>,

    trigger_draft: String,
    kill_switch_draft: String,
    parsed_kill_switch: HotKey,

    typer: TyperController,
    hotkey_manager: Option<GlobalHotKeyManager>,
    registered_trigger: Option<HotKey>,
    registered_kill_switch: Option<HotKey>,
    active_trigger_id: Arc<AtomicU64>,
    active_kill_switch_id: Arc<AtomicU64>,
    trigger_rx: Receiver<()>,

    tray: Option<AppTray>,
    tray_rx: Option<Receiver<TrayAction>>,
    window_visible: bool,
    quit_requested: bool,
}

impl FalseCtrlVApp {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        Self::apply_dark_theme(&cc.egui_ctx);

        let (loaded_cfg, config_warning) = config::load_config();
        let config_path_display = match config::config_file_path() {
            Ok(p) => p.display().to_string(),
            Err(err) => format!("(no disponible: {err})"),
        };

        let platform_info = platform::detect_platform_info();

        let repaint_ctx = cc.egui_ctx.clone();
        let repaint: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
            repaint_ctx.request_repaint();
        });

        let typer = TyperController::new(Arc::clone(&repaint));
        let cancel_flag = typer.cancel_flag();
        let kill_switch_flag = typer.kill_switch_flag();

        let active_trigger_id = Arc::new(AtomicU64::new(UNARMED_HOTKEY_ID));
        let active_kill_switch_id = Arc::new(AtomicU64::new(UNARMED_HOTKEY_ID));
        let (trigger_tx, trigger_rx) = unbounded();

        // Install global hotkey event handler that immediately triggers the kill-switch
        // atomically without waiting for the next UI pass.
        {
            let trigger_id_ref = Arc::clone(&active_trigger_id);
            let ks_id_ref = Arc::clone(&active_kill_switch_id);
            let repaint_hk = Arc::clone(&repaint);
            GlobalHotKeyEvent::set_event_handler(Some(move |event: GlobalHotKeyEvent| {
                if event.state() != HotKeyState::Pressed {
                    return;
                }
                let id = u64::from(event.id());
                if id == ks_id_ref.load(Ordering::SeqCst) {
                    kill_switch_flag.store(true, Ordering::SeqCst);
                    cancel_flag.store(true, Ordering::SeqCst);
                    repaint_hk();
                } else if id == trigger_id_ref.load(Ordering::SeqCst) {
                    let _ = trigger_tx.send(());
                    repaint_hk();
                }
            }));
        }

        let mut banner = config_warning.map(|text| StatusBanner {
            kind: BannerKind::Warning,
            text,
        });

        let hotkey_manager = match GlobalHotKeyManager::new() {
            Ok(mgr) => Some(mgr),
            Err(err) => {
                banner = Some(StatusBanner {
                    kind: BannerKind::Warning,
                    text: format!(
                        "No se pudo inicializar el gestor de atajos globales: {err}. \
                         Podés usar el botón 'Iniciar ahora' desde la ventana."
                    ),
                });
                None
            }
        };

        let parsed_kill_switch = loaded_cfg
            .parse_kill_switch()
            .or_else(|_| config::parse_hotkey(config::DEFAULT_KILL_SWITCH_KEY))
            .unwrap_or_else(|_| HotKey::new(None, global_hotkey::hotkey::Code::Escape));

        let (tray, tray_rx) = match AppTray::new(Arc::clone(&repaint)) {
            Ok((t, rx)) => (Some(t), Some(rx)),
            Err(err) => {
                if banner.is_none() {
                    banner = Some(StatusBanner {
                        kind: BannerKind::Warning,
                        text: err,
                    });
                }
                (None, None)
            }
        };

        let mut app = Self {
            trigger_draft: loaded_cfg.trigger_hotkey.clone(),
            kill_switch_draft: loaded_cfg.kill_switch_key.clone(),
            config: loaded_cfg,
            config_path_display,
            text_buffer: String::new(),
            active_tab: ActiveTab::Main,
            platform_info,
            banner,
            parsed_kill_switch,
            typer,
            hotkey_manager,
            registered_trigger: None,
            registered_kill_switch: None,
            active_trigger_id,
            active_kill_switch_id,
            trigger_rx,
            tray,
            tray_rx,
            window_visible: true,
            quit_requested: false,
        };

        app.register_trigger_hotkey_from_config();
        app
    }

    fn apply_dark_theme(ctx: &egui::Context) {
        ctx.set_theme(egui::Theme::Dark);
        let mut visuals = egui::Visuals::dark();
        visuals.window_fill = egui::Color32::from_rgb(15, 23, 42);
        visuals.panel_fill = egui::Color32::from_rgb(15, 23, 42);
        visuals.faint_bg_color = egui::Color32::from_rgb(24, 34, 54);
        visuals.extreme_bg_color = egui::Color32::from_rgb(9, 14, 26);
        visuals.widgets.inactive.bg_fill = egui::Color32::from_rgb(30, 41, 59);
        visuals.widgets.hovered.bg_fill = egui::Color32::from_rgb(51, 65, 85);
        visuals.widgets.active.bg_fill = egui::Color32::from_rgb(14, 116, 144);
        visuals.selection.bg_fill = egui::Color32::from_rgb(14, 165, 233);
        ctx.set_visuals(visuals);
    }

    fn persist_config(&mut self) {
        if let Err(err) = config::save_config(&self.config) {
            self.banner = Some(StatusBanner {
                kind: BannerKind::Error,
                text: format!("No se pudo guardar la configuración: {err}"),
            });
        }
    }

    fn register_trigger_hotkey_from_config(&mut self) {
        let Some(ref mgr) = self.hotkey_manager else {
            return;
        };

        if let Some(prev) = self.registered_trigger.take() {
            let _ = mgr.unregister(prev);
            self.active_trigger_id
                .store(UNARMED_HOTKEY_ID, Ordering::SeqCst);
        }

        let hk = match self.config.parse_trigger_hotkey() {
            Ok(hk) => hk,
            Err(err) => {
                self.banner = Some(StatusBanner {
                    kind: BannerKind::Error,
                    text: err.to_string(),
                });
                return;
            }
        };

        match mgr.register(hk) {
            Ok(()) => {
                self.active_trigger_id
                    .store(u64::from(hk.id()), Ordering::SeqCst);
                self.registered_trigger = Some(hk);
            }
            Err(err) => {
                self.banner = Some(StatusBanner {
                    kind: BannerKind::Warning,
                    text: format!(
                        "No se pudo registrar el atajo global '{}': {err}. \
                         Probá con otra combinación en Ajustes.",
                        self.config.trigger_hotkey
                    ),
                });
            }
        }
    }

    /// Registers the kill-switch dynamically ONLY while Countdown/Typing is active.
    fn sync_kill_switch_registration(&mut self) {
        let should_be_armed = self.typer.is_active();
        if should_be_armed {
            if self.registered_kill_switch.is_some() {
                return;
            }
            // Avoid conflict if user configured identical trigger and kill-switch.
            if let Some(trigger) = self.registered_trigger
                && trigger.mods == self.parsed_kill_switch.mods
                && trigger.key == self.parsed_kill_switch.key
            {
                return;
            }
            if let Some(ref mgr) = self.hotkey_manager
                && mgr.register(self.parsed_kill_switch).is_ok()
            {
                self.active_kill_switch_id
                    .store(u64::from(self.parsed_kill_switch.id()), Ordering::SeqCst);
                self.registered_kill_switch = Some(self.parsed_kill_switch);
            }
            // If dynamic registration fails (e.g., ESC already claimed by another app),
            // Windows still detects it physically via GetAsyncKeyState without blocking the OS.
        } else {
            self.disarm_kill_switch();
        }
    }

    fn disarm_kill_switch(&mut self) {
        self.active_kill_switch_id
            .store(UNARMED_HOTKEY_ID, Ordering::SeqCst);
        if let Some(ks) = self.registered_kill_switch.take()
            && let Some(ref mgr) = self.hotkey_manager
        {
            let _ = mgr.unregister(ks);
        }
    }

    fn start_typing(&mut self) {
        if self.typer.is_active() {
            return;
        }
        if self.text_buffer.is_empty() {
            self.banner = Some(StatusBanner {
                kind: BannerKind::Warning,
                text: "No hay texto cargado en el editor. Escribí o pegá manualmente el texto primero."
                    .to_string(),
            });
            return;
        }

        match self.typer.start(
            self.config.clone(),
            self.parsed_kill_switch,
            self.text_buffer.clone(),
        ) {
            Ok(()) => {
                self.banner = None;
                self.sync_kill_switch_registration();
            }
            Err(err) => {
                self.banner = Some(StatusBanner {
                    kind: BannerKind::Error,
                    text: err,
                });
            }
        }
    }

    fn cancel_typing(&mut self) {
        if self.typer.is_active() {
            self.typer.cancel();
        }
    }

    fn update_tray_status(&mut self) {
        let Some(ref mut tray) = self.tray else {
            return;
        };
        let active = self.typer.is_active();
        let tooltip = match self.typer.state() {
            TyperState::Idle => format!("FalseCtrlV — En espera ({})", self.config.trigger_hotkey),
            TyperState::Countdown { remaining_ms, .. } => {
                format!(
                    "FalseCtrlV — Cuenta regresiva ({:.1} s)",
                    *remaining_ms as f32 / 1000.0
                )
            }
            TyperState::Typing {
                typed_chars,
                total_chars,
            } => {
                let pct = if *total_chars == 0 {
                    0
                } else {
                    (typed_chars * 100) / total_chars
                };
                format!("FalseCtrlV — Escribiendo ({pct}%)")
            }
            TyperState::Aborted { .. } => "FalseCtrlV — Abortado".to_string(),
        };
        tray.update_status(&tooltip, active);
    }

    fn apply_trigger_draft(&mut self) {
        match config::parse_hotkey(&self.trigger_draft) {
            Ok(hk) => {
                let formatted = config::format_hotkey(&hk);
                self.config.trigger_hotkey = formatted.clone();
                self.trigger_draft = formatted;
                self.register_trigger_hotkey_from_config();
                self.persist_config();
                if self.registered_trigger.is_some() {
                    self.banner = Some(StatusBanner {
                        kind: BannerKind::Info,
                        text: format!(
                            "Atajo global actualizado a '{}'.",
                            self.config.trigger_hotkey
                        ),
                    });
                }
            }
            Err(err) => {
                self.banner = Some(StatusBanner {
                    kind: BannerKind::Error,
                    text: err.to_string(),
                });
            }
        }
    }

    fn apply_kill_switch_draft(&mut self) {
        match config::parse_hotkey(&self.kill_switch_draft) {
            Ok(hk) => {
                self.disarm_kill_switch();
                let formatted = config::format_hotkey(&hk);
                self.config.kill_switch_key = formatted.clone();
                self.kill_switch_draft = formatted;
                self.parsed_kill_switch = hk;
                self.persist_config();
                self.sync_kill_switch_registration();
                let same_as_trigger = self
                    .registered_trigger
                    .is_some_and(|t| t.mods == hk.mods && t.key == hk.key);
                if same_as_trigger {
                    self.banner = Some(StatusBanner {
                        kind: BannerKind::Warning,
                        text: format!(
                            "El Kill-Switch '{}' coincide con el atajo global de inicio. Conviene elegir una tecla distinta.",
                            self.config.kill_switch_key
                        ),
                    });
                } else {
                    self.banner = Some(StatusBanner {
                        kind: BannerKind::Info,
                        text: format!(
                            "Tecla Kill-Switch actualizada a '{}' (solo activa durante Countdown/Typing).",
                            self.config.kill_switch_key
                        ),
                    });
                }
            }
            Err(err) => {
                self.banner = Some(StatusBanner {
                    kind: BannerKind::Error,
                    text: err.to_string(),
                });
            }
        }
    }

    fn process_background_events(&mut self, ctx: &egui::Context) {
        // 1. Worker state events
        let (_changed, message) = self.typer.poll_events();
        if let Some(msg) = message {
            let kind = match self.typer.state() {
                TyperState::Aborted {
                    reason: AbortReason::Error(_) | AbortReason::ModifiersHeld,
                    ..
                } => BannerKind::Error,
                TyperState::Aborted { .. } => BannerKind::Warning,
                _ => BannerKind::Info,
            };
            self.banner = Some(StatusBanner { kind, text: msg });
        }

        // 2. Keep dynamic kill-switch strictly synced with active state
        self.sync_kill_switch_registration();

        // 3. Global trigger hotkey events
        let mut trigger_fired = false;
        while self.trigger_rx.try_recv().is_ok() {
            trigger_fired = true;
        }
        if trigger_fired {
            self.start_typing();
        }

        // 4. Tray actions
        let mut pending_tray_actions = Vec::new();
        if let Some(ref rx) = self.tray_rx {
            while let Ok(action) = rx.try_recv() {
                pending_tray_actions.push(action);
            }
        }
        for action in pending_tray_actions {
            match action {
                TrayAction::ToggleWindow => {
                    self.window_visible = !self.window_visible;
                    ctx.send_viewport_cmd(egui::ViewportCommand::Visible(self.window_visible));
                    if self.window_visible {
                        ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
                    }
                }
                TrayAction::StopTyping => {
                    self.cancel_typing();
                }
                TrayAction::Quit => {
                    self.quit_requested = true;
                    self.cancel_typing();
                    self.disarm_kill_switch();
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
            }
        }

        // 5. Intercept window close when minimize-to-tray is active
        if ctx.input(|i| i.viewport().close_requested())
            && self.config.minimize_to_tray_on_close
            && !self.quit_requested
            && self.tray.is_some()
        {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.window_visible = false;
            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
        }

        self.update_tray_status();
    }

    fn state_badge_info(&self) -> (String, egui::Color32) {
        match self.typer.state() {
            TyperState::Idle => ("Idle".to_string(), egui::Color32::from_rgb(56, 189, 248)),
            TyperState::Countdown { remaining_ms, .. } => (
                format!("Countdown ({:.1} s)", *remaining_ms as f32 / 1000.0),
                egui::Color32::from_rgb(250, 204, 21),
            ),
            TyperState::Typing {
                typed_chars,
                total_chars,
            } => {
                let pct = if *total_chars == 0 {
                    0
                } else {
                    (typed_chars * 100) / total_chars
                };
                (
                    format!("Typing ({pct}%)"),
                    egui::Color32::from_rgb(74, 222, 128),
                )
            }
            TyperState::Aborted { .. } => (
                "Aborted".to_string(),
                egui::Color32::from_rgb(248, 113, 113),
            ),
        }
    }

    fn render_header(&mut self, ui: &mut egui::Ui) {
        egui::Panel::top("header_panel")
            .frame(
                egui::Frame::new()
                    .fill(egui::Color32::from_rgb(17, 24, 39))
                    .inner_margin(egui::Margin::symmetric(14, 10))
                    .stroke(egui::Stroke::new(1.0, egui::Color32::from_rgb(30, 41, 59))),
            )
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(
                        egui::RichText::new("FalseCtrlV")
                            .size(18.0)
                            .strong()
                            .color(egui::Color32::from_rgb(241, 245, 249)),
                    );

                    let (badge_text, badge_color) = self.state_badge_info();
                    egui::Frame::new()
                        .fill(badge_color.linear_multiply(0.16))
                        .stroke(egui::Stroke::new(1.0, badge_color.linear_multiply(0.65)))
                        .corner_radius(egui::CornerRadius::same(10))
                        .inner_margin(egui::Margin::symmetric(8, 2))
                        .show(ui, |ui| {
                            ui.label(
                                egui::RichText::new(badge_text)
                                    .size(12.0)
                                    .strong()
                                    .color(badge_color),
                            );
                        });

                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.selectable_value(&mut self.active_tab, ActiveTab::Settings, "Ajustes");
                        ui.selectable_value(&mut self.active_tab, ActiveTab::Main, "Principal");
                    });
                });

                ui.add_space(2.0);
                ui.horizontal(|ui| {
                    let wayland_suffix = if self.platform_info.is_wayland {
                        " (Wayland)"
                    } else {
                        ""
                    };
                    ui.label(
                        egui::RichText::new(format!(
                            "{}{} · {} · Atajo: {} · Kill-Switch: {}",
                            self.platform_info.os_name,
                            wayland_suffix,
                            self.platform_info.backend_name,
                            self.config.trigger_hotkey,
                            self.config.kill_switch_key
                        ))
                        .size(11.0)
                        .color(egui::Color32::from_rgb(148, 163, 184)),
                    );
                });
            });
    }

    fn render_banners(&mut self, ui: &mut egui::Ui) {
        if let Some(ref warning) = self.platform_info.warning {
            egui::Frame::new()
                .fill(egui::Color32::from_rgba_unmultiplied(120, 53, 15, 110))
                .stroke(egui::Stroke::new(
                    1.0,
                    egui::Color32::from_rgb(245, 158, 11),
                ))
                .corner_radius(egui::CornerRadius::same(6))
                .inner_margin(egui::Margin::symmetric(10, 7))
                .show(ui, |ui| {
                    ui.label(
                        egui::RichText::new(format!("Aviso de plataforma: {warning}"))
                            .size(12.0)
                            .color(egui::Color32::from_rgb(254, 243, 199)),
                    );
                });
            ui.add_space(6.0);
        }

        let mut dismiss = false;
        if let Some(ref banner) = self.banner {
            let (bg, border, fg) = match banner.kind {
                BannerKind::Info => (
                    egui::Color32::from_rgba_unmultiplied(12, 74, 110, 110),
                    egui::Color32::from_rgb(56, 189, 248),
                    egui::Color32::from_rgb(224, 242, 254),
                ),
                BannerKind::Warning => (
                    egui::Color32::from_rgba_unmultiplied(120, 53, 15, 110),
                    egui::Color32::from_rgb(250, 204, 21),
                    egui::Color32::from_rgb(254, 249, 195),
                ),
                BannerKind::Error => (
                    egui::Color32::from_rgba_unmultiplied(127, 29, 29, 125),
                    egui::Color32::from_rgb(248, 113, 113),
                    egui::Color32::from_rgb(254, 226, 226),
                ),
            };
            egui::Frame::new()
                .fill(bg)
                .stroke(egui::Stroke::new(1.0, border))
                .corner_radius(egui::CornerRadius::same(6))
                .inner_margin(egui::Margin::symmetric(10, 6))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(egui::RichText::new(&banner.text).size(12.0).color(fg));
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui.small_button("✕").clicked() {
                                dismiss = true;
                            }
                        });
                    });
                });
            ui.add_space(6.0);
        }
        if dismiss {
            self.banner = None;
        }
    }

    fn render_main_tab(&mut self, ui: &mut egui::Ui) {
        let stats = compute_text_stats(&self.text_buffer, &self.config);
        let is_active = self.typer.is_active();

        ui.horizontal(|ui| {
            ui.label(
                egui::RichText::new("Texto a escribir (carga manual)")
                    .strong()
                    .color(egui::Color32::from_rgb(226, 232, 240)),
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let clear_btn = ui.add_enabled(
                    !self.text_buffer.is_empty() && !is_active,
                    egui::Button::new("Limpiar texto"),
                );
                if clear_btn.clicked() {
                    self.text_buffer.clear();
                    self.banner = None;
                }
            });
        });

        ui.add_space(4.0);

        let editor_height = (ui.available_height() - 126.0).max(150.0);
        egui::ScrollArea::vertical()
            .id_salt("main_text_scroll")
            .max_height(editor_height)
            .show(ui, |ui| {
                let edit = egui::TextEdit::multiline(&mut self.text_buffer)
                    .id_source("manual_text_editor")
                    .desired_width(f32::INFINITY)
                    .min_size(egui::vec2(ui.available_width(), editor_height))
                    .hint_text(
                        "Escribí o pegá manualmente aquí el texto que querés simular.\n\
                         Al presionar el atajo global en otra ventana, la app NO lee el portapapeles del sistema.",
                    )
                    .font(egui::TextStyle::Monospace);
                ui.add_enabled(!is_active, edit);
            });

        ui.add_space(8.0);

        // Live counters
        egui::Frame::new()
            .fill(egui::Color32::from_rgb(20, 29, 47))
            .stroke(egui::Stroke::new(1.0, egui::Color32::from_rgb(30, 41, 59)))
            .corner_radius(egui::CornerRadius::same(6))
            .inner_margin(egui::Margin::symmetric(10, 7))
            .show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.label(
                        egui::RichText::new(format!("Caracteres: {}", stats.chars))
                            .size(12.0)
                            .color(egui::Color32::from_rgb(203, 213, 225)),
                    );
                    ui.separator();
                    ui.label(
                        egui::RichText::new(format!("Palabras: {}", stats.words))
                            .size(12.0)
                            .color(egui::Color32::from_rgb(203, 213, 225)),
                    );
                    ui.separator();
                    ui.label(
                        egui::RichText::new(format!("Líneas: {}", stats.lines))
                            .size(12.0)
                            .color(egui::Color32::from_rgb(203, 213, 225)),
                    );
                    ui.separator();
                    ui.label(
                        egui::RichText::new(format!(
                            "Tiempo est. ({:.0} WPM): {}",
                            self.config.wpm,
                            format_duration_es(stats.estimated_seconds)
                        ))
                        .size(12.0)
                        .color(egui::Color32::from_rgb(125, 211, 252)),
                    );
                    ui.separator();
                    ui.label(
                        egui::RichText::new(format!("Salto: {}", self.config.newline_mode.label()))
                            .size(12.0)
                            .color(egui::Color32::from_rgb(148, 163, 184)),
                    );
                });
            });

        ui.add_space(8.0);

        // Progress bar and controls
        let progress = self.typer.state().progress_fraction();
        let progress_label = match self.typer.state() {
            TyperState::Idle => {
                "Listo. Ubicá el cursor en la ventana destino y presioná el atajo global."
                    .to_string()
            }
            TyperState::Countdown {
                remaining_ms,
                total_ms,
            } => format!(
                "Soltá las teclas del atajo... iniciando en {:.1} s / {:.1} s",
                *remaining_ms as f32 / 1000.0,
                *total_ms as f32 / 1000.0
            ),
            TyperState::Typing {
                typed_chars,
                total_chars,
            } => {
                let pct = if *total_chars == 0 {
                    0.0
                } else {
                    (*typed_chars as f32 * 100.0) / (*total_chars as f32)
                };
                format!("Escribiendo... {typed_chars}/{total_chars} caracteres ({pct:.0}%)")
            }
            TyperState::Aborted {
                typed_chars,
                total_chars,
                ..
            } => format!("Abortado ({typed_chars}/{total_chars} caracteres)"),
        };

        ui.add(
            egui::ProgressBar::new(progress)
                .text(progress_label)
                .desired_height(20.0),
        );

        ui.add_space(8.0);

        ui.horizontal(|ui| {
            let start_enabled = !is_active && !self.text_buffer.is_empty();
            if ui
                .add_enabled(start_enabled, egui::Button::new("Iniciar con delay"))
                .on_hover_text(
                    "Inicia la cuenta regresiva configurada para que puedas cambiar el foco",
                )
                .clicked()
            {
                self.start_typing();
            }

            let cancel_btn =
                egui::Button::new(egui::RichText::new("Cancelar").color(if is_active {
                    egui::Color32::WHITE
                } else {
                    egui::Color32::from_rgb(148, 163, 184)
                }))
                .fill(if is_active {
                    egui::Color32::from_rgb(185, 28, 28)
                } else {
                    egui::Color32::from_rgb(30, 41, 59)
                });

            if ui.add_enabled(is_active, cancel_btn).clicked() {
                self.cancel_typing();
            }

            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(
                    egui::RichText::new("Sin lectura automática del portapapeles")
                        .size(11.0)
                        .color(egui::Color32::from_rgb(100, 116, 139)),
                );
            });
        });
    }

    fn render_settings_tab(&mut self, ui: &mut egui::Ui) {
        let mut changed = false;

        egui::ScrollArea::vertical()
            .id_salt("settings_scroll")
            .show(ui, |ui| {
                Self::settings_card(ui, "Velocidad y Humanización", |ui| {
                    ui.horizontal(|ui| {
                        ui.label("Velocidad base (WPM):");
                        changed |= ui
                            .add(egui::Slider::new(&mut self.config.wpm, MIN_WPM..=MAX_WPM).suffix(" WPM"))
                            .changed();
                    });
                    ui.horizontal(|ui| {
                        ui.label("Variabilidad / Jitter:");
                        changed |= ui
                            .add(
                                egui::Slider::new(
                                    &mut self.config.variability,
                                    MIN_VARIABILITY..=MAX_VARIABILITY,
                                )
                                .custom_formatter(|v, _| format!("{:.0}%", v * 100.0)),
                            )
                            .changed();
                    });
                    ui.horizontal(|ui| {
                        ui.label("Delay inicial (Countdown):");
                        changed |= ui
                            .add(
                                egui::Slider::new(
                                    &mut self.config.initial_delay_ms,
                                    MIN_INITIAL_DELAY_MS..=MAX_INITIAL_DELAY_MS,
                                )
                                .suffix(" ms"),
                            )
                            .changed();
                    });
                    ui.add_space(4.0);
                    changed |= ui
                        .checkbox(
                            &mut self.config.thinking_pause_enabled,
                            "Micro-pausas esporádicas de pensamiento",
                        )
                        .changed();
                    ui.add_enabled_ui(self.config.thinking_pause_enabled, |ui| {
                        ui.horizontal(|ui| {
                            ui.label("Frecuencia aprox. (cada N palabras):");
                            changed |= ui
                                .add(egui::Slider::new(
                                    &mut self.config.thinking_pause_every_words,
                                    MIN_THINKING_PAUSE_WORDS..=MAX_THINKING_PAUSE_WORDS,
                                ))
                                .changed();
                        });
                    });
                    ui.label(
                        egui::RichText::new(
                            "Dwell time (35–115 ms) y flight time log-normal se calculan automáticamente a partir de WPM.",
                        )
                        .size(11.0)
                        .color(egui::Color32::from_rgb(148, 163, 184)),
                    );
                });

                ui.add_space(8.0);

                Self::settings_card(ui, "Saltos de línea", |ui| {
                    ui.horizontal(|ui| {
                        changed |= ui
                            .radio_value(
                                &mut self.config.newline_mode,
                                NewlineMode::Enter,
                                "Enter (editores y formularios)",
                            )
                            .changed();
                        changed |= ui
                            .radio_value(
                                &mut self.config.newline_mode,
                                NewlineMode::ShiftEnter,
                                "Shift + Enter (chats)",
                            )
                            .changed();
                    });
                    ui.label(
                        egui::RichText::new(
                            "Los saltos \\r\\n y \\r se normalizan a \\n antes de escribir para evitar dobles líneas en Windows.",
                        )
                        .size(11.0)
                        .color(egui::Color32::from_rgb(148, 163, 184)),
                    );
                });

                ui.add_space(8.0);

                Self::settings_card(ui, "Errores de tipeo simulados (QWERTY español)", |ui| {
                    changed |= ui
                        .checkbox(
                            &mut self.config.enable_typos,
                            "Activar errores ocasionales con detección y Backspace",
                        )
                        .changed();
                    ui.add_enabled_ui(self.config.enable_typos, |ui| {
                        ui.horizontal(|ui| {
                            ui.label("Probabilidad por letra ASCII:");
                            changed |= ui
                                .add(
                                    egui::Slider::new(
                                        &mut self.config.typo_rate_percent,
                                        MIN_TYPO_RATE_PERCENT..=MAX_TYPO_RATE_PERCENT,
                                    )
                                    .step_by(0.1)
                                    .suffix("%"),
                                )
                                .changed();
                        });
                    });
                    ui.label(
                        egui::RichText::new(
                            "Solo se aplica a letras ASCII simples (a-z, A-Z); nunca sobre comandos ni saltos de línea.",
                        )
                        .size(11.0)
                        .color(egui::Color32::from_rgb(148, 163, 184)),
                    );
                });

                ui.add_space(8.0);

                Self::settings_card(ui, "Atajos globales y Kill-Switch", |ui| {
                    ui.label("Atajo global para iniciar escritura:");
                    ui.horizontal(|ui| {
                        ui.add(
                            egui::TextEdit::singleline(&mut self.trigger_draft)
                                .desired_width(190.0),
                        );
                        if ui.button("Aplicar").clicked() {
                            self.apply_trigger_draft();
                        }
                    });
                    ui.horizontal_wrapped(|ui| {
                        for &preset in PRESET_TRIGGER_HOTKEYS {
                            if ui.small_button(preset).clicked() {
                                self.trigger_draft = preset.to_string();
                                self.apply_trigger_draft();
                            }
                        }
                    });

                    ui.add_space(8.0);
                    ui.label("Tecla Kill-Switch de emergencia:");
                    ui.horizontal(|ui| {
                        ui.add(
                            egui::TextEdit::singleline(&mut self.kill_switch_draft)
                                .desired_width(190.0),
                        );
                        if ui.button("Aplicar").clicked() {
                            self.apply_kill_switch_draft();
                        }
                    });
                    ui.horizontal_wrapped(|ui| {
                        for &preset in PRESET_KILL_SWITCH_KEYS {
                            if ui.small_button(preset).clicked() {
                                self.kill_switch_draft = preset.to_string();
                                self.apply_kill_switch_draft();
                            }
                        }
                    });
                    ui.label(
                        egui::RichText::new(
                            "Seguridad: la tecla Kill-Switch NO se secuestra ni bloquea mientras la app está en estado Idle.",
                        )
                        .size(11.0)
                        .color(egui::Color32::from_rgb(125, 211, 252)),
                    );
                });

                ui.add_space(8.0);

                Self::settings_card(ui, "Comportamiento y persistencia", |ui| {
                    changed |= ui
                        .checkbox(
                            &mut self.config.minimize_to_tray_on_close,
                            "Minimizar a la bandeja del sistema al cerrar la ventana",
                        )
                        .changed();
                    ui.add_space(4.0);
                    ui.label(
                        egui::RichText::new(format!("Archivo de configuración: {}", self.config_path_display))
                            .size(11.0)
                            .color(egui::Color32::from_rgb(148, 163, 184)),
                    );
                    ui.add_space(4.0);
                    if ui.button("Restaurar valores por defecto").clicked() {
                        self.config = AppConfig::default();
                        self.trigger_draft = self.config.trigger_hotkey.clone();
                        self.kill_switch_draft = self.config.kill_switch_key.clone();
                        if let Ok(hk) = self.config.parse_kill_switch() {
                            self.disarm_kill_switch();
                            self.parsed_kill_switch = hk;
                        }
                        self.register_trigger_hotkey_from_config();
                        self.sync_kill_switch_registration();
                        changed = true;
                    }
                });
            });

        if changed {
            self.config.sanitize();
            self.persist_config();
        }
    }

    fn settings_card(ui: &mut egui::Ui, title: &str, contents: impl FnOnce(&mut egui::Ui)) {
        egui::Frame::new()
            .fill(egui::Color32::from_rgb(20, 29, 47))
            .stroke(egui::Stroke::new(1.0, egui::Color32::from_rgb(30, 41, 59)))
            .corner_radius(egui::CornerRadius::same(8))
            .inner_margin(egui::Margin::same(12))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(
                    egui::RichText::new(title)
                        .strong()
                        .size(13.5)
                        .color(egui::Color32::from_rgb(226, 232, 240)),
                );
                ui.add_space(6.0);
                contents(ui);
            });
    }
}

impl eframe::App for FalseCtrlVApp {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.process_background_events(ctx);
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.render_header(ui);

        egui::CentralPanel::default()
            .frame(
                egui::Frame::new()
                    .fill(egui::Color32::from_rgb(15, 23, 42))
                    .inner_margin(egui::Margin::same(14)),
            )
            .show(ui, |ui| {
                self.render_banners(ui);
                match self.active_tab {
                    ActiveTab::Main => self.render_main_tab(ui),
                    ActiveTab::Settings => self.render_settings_tab(ui),
                }
            });
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.typer.cancel();
        self.disarm_kill_switch();
        if let (Some(mgr), Some(trigger)) = (&self.hotkey_manager, self.registered_trigger.take()) {
            let _ = mgr.unregister(trigger);
        }
    }
}

impl Drop for FalseCtrlVApp {
    fn drop(&mut self) {
        self.disarm_kill_switch();
        if let (Some(mgr), Some(trigger)) = (&self.hotkey_manager, self.registered_trigger.take()) {
            let _ = mgr.unregister(trigger);
        }
    }
}
