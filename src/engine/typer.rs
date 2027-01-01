use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use crossbeam_channel::{Receiver, Sender, unbounded};
use global_hotkey::hotkey::HotKey;

use crate::config::{AppConfig, NewlineMode};
use crate::engine::humanizer::Humanizer;
use crate::engine::normalize_newlines;
use crate::platform::{self, ControlKey, InputBackend};

const SLEEP_SLICE: Duration = Duration::from_millis(8);
const MODIFIER_WAIT_TIMEOUT: Duration = Duration::from_secs(3);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AbortReason {
    KillSwitch,
    UserCancelled,
    ModifiersHeld,
    Error(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TyperState {
    Idle,
    Countdown {
        remaining_ms: u64,
        total_ms: u64,
    },
    Typing {
        typed_chars: usize,
        total_chars: usize,
    },
    Aborted {
        typed_chars: usize,
        total_chars: usize,
        reason: AbortReason,
    },
}

impl TyperState {
    pub fn is_active(&self) -> bool {
        matches!(self, Self::Countdown { .. } | Self::Typing { .. })
    }

    pub fn progress_fraction(&self) -> f32 {
        match *self {
            Self::Idle => 0.0,
            Self::Countdown {
                remaining_ms,
                total_ms,
            } => {
                if total_ms == 0 {
                    1.0
                } else {
                    1.0 - (remaining_ms as f32 / total_ms as f64 as f32).clamp(0.0, 1.0)
                }
            }
            Self::Typing {
                typed_chars,
                total_chars,
            }
            | Self::Aborted {
                typed_chars,
                total_chars,
                ..
            } => {
                if total_chars == 0 {
                    0.0
                } else {
                    (typed_chars as f32 / total_chars as f32).clamp(0.0, 1.0)
                }
            }
        }
    }
}

#[derive(Debug, Clone)]
pub enum TyperEvent {
    StateChanged(TyperState),
    Completed {
        typed_chars: usize,
        total_chars: usize,
    },
}

pub struct SessionControl<'a> {
    pub cancel_flag: &'a AtomicBool,
    pub kill_switch_flag: &'a AtomicBool,
    pub kill_switch: &'a HotKey,
}

enum SleepOutcome {
    Finished,
    Cancelled,
    KillSwitch,
}

fn abort_reason_from_flags(control: &SessionControl<'_>) -> Option<AbortReason> {
    if control.kill_switch_flag.load(Ordering::SeqCst) {
        Some(AbortReason::KillSwitch)
    } else if control.cancel_flag.load(Ordering::SeqCst) {
        Some(AbortReason::UserCancelled)
    } else {
        None
    }
}

fn sleep_interruptible(
    duration: Duration,
    control: &SessionControl<'_>,
    backend: &dyn InputBackend,
    kill_switch_armed: &mut bool,
) -> SleepOutcome {
    if control.kill_switch_flag.load(Ordering::SeqCst) {
        return SleepOutcome::KillSwitch;
    }
    if control.cancel_flag.load(Ordering::SeqCst) {
        return SleepOutcome::Cancelled;
    }

    let check_ks = |armed: &mut bool| -> bool {
        let down = backend.is_kill_switch_pressed(control.kill_switch);
        if !*armed {
            if !down {
                *armed = true;
            }
            return false;
        }
        down
    };

    if check_ks(kill_switch_armed) {
        control.kill_switch_flag.store(true, Ordering::SeqCst);
        control.cancel_flag.store(true, Ordering::SeqCst);
        return SleepOutcome::KillSwitch;
    }

    let start = Instant::now();
    loop {
        let elapsed = start.elapsed();
        if elapsed >= duration {
            return SleepOutcome::Finished;
        }
        let remaining = duration - elapsed;
        thread::sleep(remaining.min(SLEEP_SLICE));

        if control.kill_switch_flag.load(Ordering::SeqCst) {
            return SleepOutcome::KillSwitch;
        }
        if control.cancel_flag.load(Ordering::SeqCst) {
            return SleepOutcome::Cancelled;
        }
        if check_ks(kill_switch_armed) {
            control.kill_switch_flag.store(true, Ordering::SeqCst);
            control.cancel_flag.store(true, Ordering::SeqCst);
            return SleepOutcome::KillSwitch;
        }
    }
}

/// Core typing session runner, decoupled from thread spawning so it can be unit-tested
/// with a mock `InputBackend`.
pub fn run_typing_session(
    backend: &mut dyn InputBackend,
    control: &SessionControl<'_>,
    cfg: &AppConfig,
    raw_text: &str,
    rng: &mut impl rand::RngExt,
    mut on_event: impl FnMut(TyperEvent),
) {
    let normalized = normalize_newlines(raw_text);
    let chars: Vec<char> = normalized.chars().collect();
    let total_chars = chars.len();

    if total_chars == 0 {
        on_event(TyperEvent::StateChanged(TyperState::Idle));
        return;
    }

    let mut kill_switch_armed = !backend.is_kill_switch_pressed(control.kill_switch);
    let mut dirty_modifiers = false;

    let abort_session = |backend: &mut dyn InputBackend,
                         typed_chars: usize,
                         reason: AbortReason,
                         on_event: &mut dyn FnMut(TyperEvent)| {
        // Always release modifiers defensively on abort so Shift/Ctrl/Alt never stay stuck.
        let _ = backend.release_all_modifiers();
        on_event(TyperEvent::StateChanged(TyperState::Aborted {
            typed_chars,
            total_chars,
            reason,
        }));
    };

    // Phase 1: Countdown so the user can release the trigger hotkey and keep focus stable.
    let total_delay_ms = cfg.initial_delay_ms;
    let countdown_start = Instant::now();
    let mut last_reported_ms = u64::MAX;
    loop {
        let elapsed_ms = countdown_start.elapsed().as_millis() as u64;
        if elapsed_ms >= total_delay_ms {
            break;
        }
        let remaining_ms = total_delay_ms - elapsed_ms;
        if last_reported_ms == u64::MAX || last_reported_ms.saturating_sub(remaining_ms) >= 40 {
            last_reported_ms = remaining_ms;
            on_event(TyperEvent::StateChanged(TyperState::Countdown {
                remaining_ms,
                total_ms: total_delay_ms,
            }));
        }

        let step = Duration::from_millis(remaining_ms.min(40));
        match sleep_interruptible(step, control, backend, &mut kill_switch_armed) {
            SleepOutcome::Finished => {}
            SleepOutcome::Cancelled => {
                abort_session(backend, 0, AbortReason::UserCancelled, &mut on_event);
                return;
            }
            SleepOutcome::KillSwitch => {
                abort_session(backend, 0, AbortReason::KillSwitch, &mut on_event);
                return;
            }
        }
    }

    // Phase 2: Ensure physical modifiers from the trigger hotkey are released before typing.
    let mod_wait_start = Instant::now();
    while backend.is_any_modifier_pressed() {
        if mod_wait_start.elapsed() >= MODIFIER_WAIT_TIMEOUT {
            abort_session(backend, 0, AbortReason::ModifiersHeld, &mut on_event);
            return;
        }
        match sleep_interruptible(
            Duration::from_millis(12),
            control,
            backend,
            &mut kill_switch_armed,
        ) {
            SleepOutcome::Finished => {}
            SleepOutcome::Cancelled => {
                abort_session(backend, 0, AbortReason::UserCancelled, &mut on_event);
                return;
            }
            SleepOutcome::KillSwitch => {
                abort_session(backend, 0, AbortReason::KillSwitch, &mut on_event);
                return;
            }
        }
    }

    // Phase 3: Humanized typing loop.
    let mut humanizer = Humanizer::from_config(cfg, rng);

    on_event(TyperEvent::StateChanged(TyperState::Typing {
        typed_chars: 0,
        total_chars,
    }));

    for (idx, &ch) in chars.iter().enumerate() {
        if let Some(reason) = abort_reason_from_flags(control) {
            abort_session(backend, idx, reason, &mut on_event);
            return;
        }
        if kill_switch_armed && backend.is_kill_switch_pressed(control.kill_switch) {
            control.kill_switch_flag.store(true, Ordering::SeqCst);
            control.cancel_flag.store(true, Ordering::SeqCst);
            abort_session(backend, idx, AbortReason::KillSwitch, &mut on_event);
            return;
        }

        // Optional adjacent-key typo + detection pause + backspace recovery.
        if let Some(typo) = humanizer.maybe_plan_typo(ch, rng) {
            if let Err(err) = send_char_stroke(
                backend,
                typo.wrong_char,
                typo.wrong_dwell,
                control,
                &mut kill_switch_armed,
            ) {
                let reason = match err {
                    StrokeOutcome::Cancelled => AbortReason::UserCancelled,
                    StrokeOutcome::KillSwitch => AbortReason::KillSwitch,
                    StrokeOutcome::Backend(e) => AbortReason::Error(e.to_string()),
                };
                abort_session(backend, idx, reason, &mut on_event);
                return;
            }

            match sleep_interruptible(
                typo.detection_pause,
                control,
                backend,
                &mut kill_switch_armed,
            ) {
                SleepOutcome::Finished => {}
                SleepOutcome::Cancelled => {
                    abort_session(backend, idx, AbortReason::UserCancelled, &mut on_event);
                    return;
                }
                SleepOutcome::KillSwitch => {
                    abort_session(backend, idx, AbortReason::KillSwitch, &mut on_event);
                    return;
                }
            }

            if let Err(err) = send_control_stroke(
                backend,
                ControlKey::Backspace,
                typo.backspace_dwell,
                control,
                &mut kill_switch_armed,
            ) {
                let reason = match err {
                    StrokeOutcome::Cancelled => AbortReason::UserCancelled,
                    StrokeOutcome::KillSwitch => AbortReason::KillSwitch,
                    StrokeOutcome::Backend(e) => AbortReason::Error(e.to_string()),
                };
                abort_session(backend, idx, reason, &mut on_event);
                return;
            }

            match sleep_interruptible(
                typo.post_backspace_pause,
                control,
                backend,
                &mut kill_switch_armed,
            ) {
                SleepOutcome::Finished => {}
                SleepOutcome::Cancelled => {
                    abort_session(backend, idx, AbortReason::UserCancelled, &mut on_event);
                    return;
                }
                SleepOutcome::KillSwitch => {
                    abort_session(backend, idx, AbortReason::KillSwitch, &mut on_event);
                    return;
                }
            }
        }

        // Send the intended character or control sequence.
        let dwell = humanizer.sample_dwell_time(rng);
        let stroke_result = match ch {
            '\n' => match cfg.newline_mode {
                NewlineMode::Enter => send_control_stroke(
                    backend,
                    ControlKey::Enter,
                    dwell,
                    control,
                    &mut kill_switch_armed,
                ),
                NewlineMode::ShiftEnter => {
                    dirty_modifiers = true;
                    let pre_delay = humanizer.sample_modifier_transition_delay(rng);
                    let post_delay = humanizer.sample_modifier_transition_delay(rng);
                    let res = send_shift_enter(
                        backend,
                        pre_delay,
                        dwell,
                        post_delay,
                        control,
                        &mut kill_switch_armed,
                    );
                    if res.is_ok() {
                        dirty_modifiers = false;
                    }
                    res
                }
            },
            '\t' => send_control_stroke(
                backend,
                ControlKey::Tab,
                dwell,
                control,
                &mut kill_switch_armed,
            ),
            other => send_char_stroke(backend, other, dwell, control, &mut kill_switch_armed),
        };

        if let Err(err) = stroke_result {
            let reason = match err {
                StrokeOutcome::Cancelled => AbortReason::UserCancelled,
                StrokeOutcome::KillSwitch => AbortReason::KillSwitch,
                StrokeOutcome::Backend(e) => AbortReason::Error(e.to_string()),
            };
            abort_session(backend, idx, reason, &mut on_event);
            return;
        }

        let typed_chars = idx + 1;
        on_event(TyperEvent::StateChanged(TyperState::Typing {
            typed_chars,
            total_chars,
        }));

        if let Some(&next_ch) = chars.get(idx + 1) {
            let flight = humanizer.sample_flight_time(Some(ch), next_ch, rng);
            match sleep_interruptible(flight, control, backend, &mut kill_switch_armed) {
                SleepOutcome::Finished => {}
                SleepOutcome::Cancelled => {
                    abort_session(
                        backend,
                        typed_chars,
                        AbortReason::UserCancelled,
                        &mut on_event,
                    );
                    return;
                }
                SleepOutcome::KillSwitch => {
                    abort_session(backend, typed_chars, AbortReason::KillSwitch, &mut on_event);
                    return;
                }
            }
        }
    }

    if dirty_modifiers {
        let _ = backend.release_all_modifiers();
    }

    on_event(TyperEvent::Completed {
        typed_chars: total_chars,
        total_chars,
    });
    on_event(TyperEvent::StateChanged(TyperState::Idle));
}

enum StrokeOutcome {
    Cancelled,
    KillSwitch,
    Backend(platform::PlatformError),
}

fn send_char_stroke(
    backend: &mut dyn InputBackend,
    ch: char,
    dwell: Duration,
    control: &SessionControl<'_>,
    kill_switch_armed: &mut bool,
) -> Result<(), StrokeOutcome> {
    backend.key_down_char(ch).map_err(StrokeOutcome::Backend)?;
    let sleep_res = sleep_interruptible(dwell, control, backend, kill_switch_armed);
    // Always send KeyUp to avoid stuck keys even if cancelled mid-press.
    let up_res = backend.key_up_char(ch);
    match sleep_res {
        SleepOutcome::Cancelled => return Err(StrokeOutcome::Cancelled),
        SleepOutcome::KillSwitch => return Err(StrokeOutcome::KillSwitch),
        SleepOutcome::Finished => {}
    }
    up_res.map_err(StrokeOutcome::Backend)
}

fn send_control_stroke(
    backend: &mut dyn InputBackend,
    key: ControlKey,
    dwell: Duration,
    control: &SessionControl<'_>,
    kill_switch_armed: &mut bool,
) -> Result<(), StrokeOutcome> {
    backend
        .key_down_control(key)
        .map_err(StrokeOutcome::Backend)?;
    let sleep_res = sleep_interruptible(dwell, control, backend, kill_switch_armed);
    let up_res = backend.key_up_control(key);
    match sleep_res {
        SleepOutcome::Cancelled => return Err(StrokeOutcome::Cancelled),
        SleepOutcome::KillSwitch => return Err(StrokeOutcome::KillSwitch),
        SleepOutcome::Finished => {}
    }
    up_res.map_err(StrokeOutcome::Backend)
}

fn send_shift_enter(
    backend: &mut dyn InputBackend,
    pre_delay: Duration,
    enter_dwell: Duration,
    post_delay: Duration,
    control: &SessionControl<'_>,
    kill_switch_armed: &mut bool,
) -> Result<(), StrokeOutcome> {
    backend
        .key_down_control(ControlKey::Shift)
        .map_err(StrokeOutcome::Backend)?;

    let finish_with_shift_up =
        |backend: &mut dyn InputBackend, outcome: StrokeOutcome| -> Result<(), StrokeOutcome> {
            let _ = backend.key_up_control(ControlKey::Shift);
            Err(outcome)
        };

    match sleep_interruptible(pre_delay, control, backend, kill_switch_armed) {
        SleepOutcome::Cancelled => return finish_with_shift_up(backend, StrokeOutcome::Cancelled),
        SleepOutcome::KillSwitch => {
            return finish_with_shift_up(backend, StrokeOutcome::KillSwitch);
        }
        SleepOutcome::Finished => {}
    }

    if let Err(outcome) = send_control_stroke(
        backend,
        ControlKey::Enter,
        enter_dwell,
        control,
        kill_switch_armed,
    ) {
        return finish_with_shift_up(backend, outcome);
    }

    match sleep_interruptible(post_delay, control, backend, kill_switch_armed) {
        SleepOutcome::Cancelled => return finish_with_shift_up(backend, StrokeOutcome::Cancelled),
        SleepOutcome::KillSwitch => {
            return finish_with_shift_up(backend, StrokeOutcome::KillSwitch);
        }
        SleepOutcome::Finished => {}
    }

    backend
        .key_up_control(ControlKey::Shift)
        .map_err(StrokeOutcome::Backend)
}

/// Manages a background worker thread executing one typing session at a time.
pub struct TyperController {
    cancel_flag: Arc<AtomicBool>,
    kill_switch_flag: Arc<AtomicBool>,
    event_rx: Receiver<TyperEvent>,
    event_tx: Sender<TyperEvent>,
    worker: Option<JoinHandle<()>>,
    state: TyperState,
    repaint: Arc<dyn Fn() + Send + Sync>,
}

impl TyperController {
    pub fn new(repaint: Arc<dyn Fn() + Send + Sync>) -> Self {
        let (event_tx, event_rx) = unbounded();
        Self {
            cancel_flag: Arc::new(AtomicBool::new(false)),
            kill_switch_flag: Arc::new(AtomicBool::new(false)),
            event_rx,
            event_tx,
            worker: None,
            state: TyperState::Idle,
            repaint,
        }
    }

    pub fn cancel_flag(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.cancel_flag)
    }

    pub fn kill_switch_flag(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.kill_switch_flag)
    }

    pub fn state(&self) -> &TyperState {
        &self.state
    }

    pub fn is_active(&self) -> bool {
        self.state.is_active()
    }

    pub fn start(
        &mut self,
        cfg: AppConfig,
        kill_switch: HotKey,
        text: String,
    ) -> Result<(), String> {
        self.reap_finished_worker();
        if self.state.is_active() {
            return Ok(());
        }

        let normalized = normalize_newlines(&text);
        if normalized.is_empty() {
            return Err("No hay texto cargado para escribir.".to_string());
        }

        let mut backend = platform::create_backend().map_err(|err| err.to_string())?;
        self.cancel_flag.store(false, Ordering::SeqCst);
        self.kill_switch_flag.store(false, Ordering::SeqCst);

        let cancel_flag = Arc::clone(&self.cancel_flag);
        let kill_switch_flag = Arc::clone(&self.kill_switch_flag);
        let tx = self.event_tx.clone();
        let repaint = Arc::clone(&self.repaint);
        let total_chars = normalized.chars().count();

        self.state = TyperState::Countdown {
            remaining_ms: cfg.initial_delay_ms,
            total_ms: cfg.initial_delay_ms,
        };
        (self.repaint)();

        let handle = thread::Builder::new()
            .name("false-ctrl-v-typer".to_string())
            .spawn(move || {
                let mut rng = rand::rng();
                let control = SessionControl {
                    cancel_flag: &cancel_flag,
                    kill_switch_flag: &kill_switch_flag,
                    kill_switch: &kill_switch,
                };
                run_typing_session(
                    backend.as_mut(),
                    &control,
                    &cfg,
                    &normalized,
                    &mut rng,
                    |event| {
                        let _ = tx.send(event);
                        repaint();
                    },
                );
            })
            .map_err(|err| {
                format!("No se pudo iniciar el hilo de escritura ({total_chars} chars): {err}")
            })?;

        self.worker = Some(handle);
        Ok(())
    }

    pub fn cancel(&self) {
        self.cancel_flag.store(true, Ordering::SeqCst);
        (self.repaint)();
    }

    /// Drains all pending worker events and returns any completion/abort status message.
    pub fn poll_events(&mut self) -> (bool, Option<String>) {
        let mut state_changed = false;
        let mut message = None;

        while let Ok(event) = self.event_rx.try_recv() {
            match event {
                TyperEvent::StateChanged(new_state) => {
                    if let TyperState::Aborted {
                        typed_chars,
                        total_chars,
                        ref reason,
                    } = new_state
                    {
                        message = Some(match reason {
                            AbortReason::KillSwitch => format!(
                                "Escritura abortada por Kill-Switch ({typed_chars}/{total_chars} caracteres)."
                            ),
                            AbortReason::UserCancelled => format!(
                                "Escritura cancelada ({typed_chars}/{total_chars} caracteres)."
                            ),
                            AbortReason::ModifiersHeld => {
                                "Se canceló porque seguía presionada una tecla modificadora (Ctrl/Alt/Shift/Win)."
                                    .to_string()
                            }
                            AbortReason::Error(err) => format!("Error al escribir: {err}"),
                        });
                    }
                    self.state = new_state;
                    state_changed = true;
                }
                TyperEvent::Completed {
                    typed_chars,
                    total_chars,
                } => {
                    message = Some(format!(
                        "Escritura completada ({typed_chars}/{total_chars} caracteres)."
                    ));
                }
            }
        }

        self.reap_finished_worker();
        (state_changed, message)
    }

    fn reap_finished_worker(&mut self) {
        let finished = self.worker.as_ref().is_some_and(JoinHandle::is_finished);
        if finished && let Some(handle) = self.worker.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for TyperController {
    fn drop(&mut self) {
        self.cancel_flag.store(true, Ordering::SeqCst);
        if let Some(handle) = self.worker.take() {
            let _ = handle.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::AtomicUsize;

    use global_hotkey::hotkey::Code;
    use rand::SeedableRng;
    use rand::rngs::SmallRng;

    use super::*;
    use crate::platform::PlatformError;

    struct MockBackend {
        output: String,
        events: Vec<String>,
        shift_held: bool,
        modifiers_released_count: usize,
        kill_switch_after_chars: Option<usize>,
        typed_down_count: usize,
        external_cancel: Option<(Arc<AtomicBool>, usize)>,
        held_char: Option<char>,
        total_events: Arc<AtomicUsize>,
    }

    impl MockBackend {
        fn new() -> Self {
            Self {
                output: String::new(),
                events: Vec::new(),
                shift_held: false,
                modifiers_released_count: 0,
                kill_switch_after_chars: None,
                typed_down_count: 0,
                external_cancel: None,
                held_char: None,
                total_events: Arc::new(AtomicUsize::new(0)),
            }
        }
    }

    impl InputBackend for MockBackend {
        fn key_down_char(&mut self, ch: char) -> Result<(), PlatformError> {
            self.held_char = Some(ch);
            self.typed_down_count += 1;
            self.events.push(format!("down:{ch}"));
            self.total_events.fetch_add(1, Ordering::SeqCst);
            if let Some((flag, limit)) = &self.external_cancel
                && self.typed_down_count >= *limit
            {
                flag.store(true, Ordering::SeqCst);
            }
            Ok(())
        }

        fn key_up_char(&mut self, ch: char) -> Result<(), PlatformError> {
            assert_eq!(
                self.held_char.take(),
                Some(ch),
                "key_up sin key_down previo"
            );
            self.output.push(ch);
            self.events.push(format!("up:{ch}"));
            Ok(())
        }

        fn key_down_control(&mut self, key: ControlKey) -> Result<(), PlatformError> {
            match key {
                ControlKey::Shift => {
                    self.shift_held = true;
                    self.events.push("down:Shift".to_string());
                }
                ControlKey::Enter => {
                    self.events.push(if self.shift_held {
                        "down:Shift+Enter".to_string()
                    } else {
                        "down:Enter".to_string()
                    });
                }
                ControlKey::Backspace => {
                    self.events.push("down:Backspace".to_string());
                }
                ControlKey::Tab => {
                    self.events.push("down:Tab".to_string());
                }
            }
            Ok(())
        }

        fn key_up_control(&mut self, key: ControlKey) -> Result<(), PlatformError> {
            match key {
                ControlKey::Shift => {
                    self.shift_held = false;
                    self.events.push("up:Shift".to_string());
                }
                ControlKey::Enter => {
                    self.output.push('\n');
                    self.events.push("up:Enter".to_string());
                }
                ControlKey::Backspace => {
                    self.output.pop();
                    self.events.push("up:Backspace".to_string());
                }
                ControlKey::Tab => {
                    self.output.push('\t');
                    self.events.push("up:Tab".to_string());
                }
            }
            Ok(())
        }

        fn is_any_modifier_pressed(&self) -> bool {
            false
        }

        fn release_all_modifiers(&mut self) -> Result<(), PlatformError> {
            self.shift_held = false;
            self.modifiers_released_count += 1;
            Ok(())
        }

        fn is_kill_switch_pressed(&self, _key: &HotKey) -> bool {
            self.kill_switch_after_chars
                .is_some_and(|limit| self.typed_down_count >= limit)
        }
    }

    #[test]
    fn session_completes_spanish_text_with_shift_enter_and_clean_shift_release() {
        let mut backend = MockBackend::new();
        let cancel_flag = AtomicBool::new(false);
        let kill_switch_flag = AtomicBool::new(false);
        let cfg = AppConfig {
            wpm: 140.0,
            variability: 0.0,
            initial_delay_ms: 0,
            newline_mode: NewlineMode::ShiftEnter,
            enable_typos: false,
            thinking_pause_enabled: false,
            ..AppConfig::default()
        };
        let ks = HotKey::new(None, Code::Escape);
        let control = SessionControl {
            cancel_flag: &cancel_flag,
            kill_switch_flag: &kill_switch_flag,
            kill_switch: &ks,
        };
        let mut rng = SmallRng::seed_from_u64(7);
        let mut states = Vec::new();
        let mut completed = false;

        run_typing_session(
            &mut backend,
            &control,
            &cfg,
            "¡Hola\r\nñandú!",
            &mut rng,
            |ev| match ev {
                TyperEvent::StateChanged(s) => states.push(s),
                TyperEvent::Completed { .. } => completed = true,
            },
        );

        assert!(completed);
        assert_eq!(backend.output, "¡Hola\nñandú!");
        assert!(!backend.shift_held);
        assert!(backend.events.iter().any(|e| e == "down:Shift+Enter"));
        assert_eq!(states.last(), Some(&TyperState::Idle));
    }

    #[test]
    fn kill_switch_aborts_immediately_and_releases_modifiers() {
        let mut backend = MockBackend::new();
        backend.kill_switch_after_chars = Some(3);
        let cancel_flag = AtomicBool::new(false);
        let kill_switch_flag = AtomicBool::new(false);
        let cfg = AppConfig {
            wpm: 140.0,
            variability: 0.0,
            initial_delay_ms: 0,
            newline_mode: NewlineMode::Enter,
            enable_typos: false,
            thinking_pause_enabled: false,
            ..AppConfig::default()
        };
        let ks = HotKey::new(None, Code::Escape);
        let control = SessionControl {
            cancel_flag: &cancel_flag,
            kill_switch_flag: &kill_switch_flag,
            kill_switch: &ks,
        };
        let mut rng = SmallRng::seed_from_u64(11);
        let mut last_state = TyperState::Idle;

        run_typing_session(
            &mut backend,
            &control,
            &cfg,
            "Este texto es suficientemente largo para abortarse.",
            &mut rng,
            |ev| {
                if let TyperEvent::StateChanged(s) = ev {
                    last_state = s;
                }
            },
        );

        assert!(cancel_flag.load(Ordering::SeqCst));
        assert!(backend.modifiers_released_count >= 1);
        assert!(!backend.shift_held);
        assert!(backend.held_char.is_none());
        assert!(matches!(
            last_state,
            TyperState::Aborted {
                reason: AbortReason::KillSwitch,
                ..
            }
        ));
        assert!(backend.output.chars().count() < 10);
    }

    #[test]
    fn external_cancel_flag_aborts_mid_session_and_releases_modifiers() {
        let cancel_flag = Arc::new(AtomicBool::new(false));
        let kill_switch_flag = AtomicBool::new(false);
        let mut backend = MockBackend::new();
        backend.external_cancel = Some((Arc::clone(&cancel_flag), 2));
        let cfg = AppConfig {
            wpm: 140.0,
            variability: 0.0,
            initial_delay_ms: 0,
            newline_mode: NewlineMode::ShiftEnter,
            enable_typos: false,
            thinking_pause_enabled: false,
            ..AppConfig::default()
        };
        let ks = HotKey::new(None, Code::Escape);
        let control = SessionControl {
            cancel_flag: &cancel_flag,
            kill_switch_flag: &kill_switch_flag,
            kill_switch: &ks,
        };
        let mut rng = SmallRng::seed_from_u64(21);
        let mut last_state = TyperState::Idle;

        run_typing_session(
            &mut backend,
            &control,
            &cfg,
            "Ab\ncdefghij",
            &mut rng,
            |ev| {
                if let TyperEvent::StateChanged(s) = ev {
                    last_state = s;
                }
            },
        );

        assert!(backend.modifiers_released_count >= 1);
        assert!(!backend.shift_held);
        assert!(backend.held_char.is_none());
        assert!(matches!(
            last_state,
            TyperState::Aborted {
                reason: AbortReason::UserCancelled,
                ..
            }
        ));
    }
}
