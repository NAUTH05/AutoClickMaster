//! Deterministic observation backend. Never touches the system keyboard or mouse.
use super::{
    action::*,
    engine::{BackendError, FocusStatus, Input, InputBackend, InputKind},
};
use std::{
    sync::{Arc, Mutex},
    time::Instant,
};

pub struct Observation {
    pub inputs: Vec<(Instant, Input)>,
    pub cleanups: u64,
    pub failure: Option<String>,
    pub focus: FocusStatus,
    pub mouse_foreground: bool,
    pub keyboard_foreground: bool,
    /// If `Some(n)`, `attempt_refocus` returns `Ok(true)` and sets `focus = Focused` on the `n`th attempt (1-based).
    /// If `None`, `attempt_refocus` always returns `Ok(false)` (Windows refused activation).
    pub refocus_succeeds_on: Option<u32>,
    pub refocus_attempts: u32,
    pub activate_calls: u32,
    pub restore_minimized_seen: bool,
    pub physical_gen: u64,
    pub foreground_id: isize,
    /// Drop focus automatically after emitting the Nth input (1-based).
    pub lose_focus_after_emit: Option<usize>,
    pub validate_kinds: Vec<InputKind>,
}
impl Default for Observation {
    fn default() -> Self {
        Self {
            inputs: Vec::new(),
            cleanups: 0,
            failure: None,
            focus: FocusStatus::Focused,
            mouse_foreground: false,
            keyboard_foreground: false,
            refocus_succeeds_on: None,
            refocus_attempts: 0,
            activate_calls: 0,
            restore_minimized_seen: false,
            physical_gen: 0,
            foreground_id: 0,
            lose_focus_after_emit: None,
            validate_kinds: Vec::new(),
        }
    }
}
pub struct FakeInput {
    pub observation: Arc<Mutex<Observation>>,
}
impl FakeInput {
    pub fn new() -> (Self, Arc<Mutex<Observation>>) {
        let observation = Arc::new(Mutex::new(Observation::default()));
        (
            Self {
                observation: observation.clone(),
            },
            observation,
        )
    }
    fn requires_focus(obs: &Observation, kind: InputKind) -> bool {
        match kind {
            InputKind::Mouse => obs.mouse_foreground,
            InputKind::Keyboard => obs.keyboard_foreground,
            InputKind::Any => obs.mouse_foreground && obs.keyboard_foreground,
        }
    }
}
impl InputBackend for FakeInput {
    fn validate(&mut self) -> AppResult<()> {
        self.validate_for(InputKind::Any)
            .map_err(BackendError::into_string)
    }
    fn validate_for(&mut self, kind: InputKind) -> Result<(), BackendError> {
        let mut obs = self.observation.lock().unwrap();
        obs.validate_kinds.push(kind);
        if let Some(e) = &obs.failure {
            return Err(BackendError::Fatal(e.clone()));
        }
        match obs.focus {
            FocusStatus::Unavailable => {
                return Err(BackendError::TargetUnavailable(
                    "Target closed or unavailable".into(),
                ));
            }
            FocusStatus::Minimized => {
                return Err(BackendError::TargetMinimized("Target is minimized".into()));
            }
            FocusStatus::Unfocused if Self::requires_focus(&obs, kind) => {
                return Err(BackendError::FocusLost(
                    "Target lost focus; foreground automation stopped".into(),
                ));
            }
            _ => {}
        }
        Ok(())
    }
    fn emit(&mut self, input: Input) -> AppResult<()> {
        self.emit_checked(input).map_err(BackendError::into_string)
    }
    fn emit_checked(&mut self, input: Input) -> Result<(), BackendError> {
        let kind = input.kind();
        self.validate_for(kind)?;
        let mut obs = self.observation.lock().unwrap();
        obs.inputs.push((Instant::now(), input));
        if obs.lose_focus_after_emit == Some(obs.inputs.len()) {
            obs.focus = FocusStatus::Unfocused;
            obs.lose_focus_after_emit = None;
        }
        Ok(())
    }
    fn release_all(&mut self) {
        self.observation.lock().unwrap().cleanups += 1;
    }
    fn focus_status(&self, kind: InputKind) -> FocusStatus {
        let obs = self.observation.lock().unwrap();
        if !Self::requires_focus(&obs, kind)
            && !matches!(obs.focus, FocusStatus::Unavailable | FocusStatus::Minimized)
        {
            return FocusStatus::NotRequired;
        }
        obs.focus
    }
    fn requires_foreground_for(&self, kind: InputKind) -> bool {
        let obs = self.observation.lock().unwrap();
        Self::requires_focus(&obs, kind)
    }
    fn foreground_window_id(&self) -> isize {
        self.observation.lock().unwrap().foreground_id
    }
    fn activate_target(
        &mut self,
        cfg: &FocusConfig,
        is_cancelled: &dyn Fn() -> bool,
    ) -> Result<bool, BackendError> {
        self.observation.lock().unwrap().activate_calls += 1;
        let started = Instant::now();
        let timeout = std::time::Duration::from_millis(cfg.timeout_ms.max(200));
        let cooldown = std::time::Duration::from_millis(cfg.cooldown_ms.clamp(10, 5_000));
        let max_attempts = cfg.max_attempts.max(1);
        for _ in 0..max_attempts {
            if is_cancelled() {
                return Ok(false);
            }
            if self.attempt_refocus(cfg.restore_minimized)? {
                if cfg.stabilize_ms > 0 {
                    let until = Instant::now() + std::time::Duration::from_millis(cfg.stabilize_ms);
                    while Instant::now() < until {
                        if is_cancelled() {
                            return Ok(false);
                        }
                        std::thread::sleep(std::time::Duration::from_millis(10));
                    }
                }
                return Ok(true);
            }
            if started.elapsed() >= timeout {
                break;
            }
            let wait_until = (Instant::now() + cooldown).min(started + timeout);
            while Instant::now() < wait_until {
                if is_cancelled() {
                    return Ok(false);
                }
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
        }
        Err(BackendError::ActivationDenied(
            "Windows denied foreground activation. Focus the target window manually.".into(),
        ))
    }
    fn attempt_refocus(&mut self, restore_minimized: bool) -> Result<bool, BackendError> {
        let mut obs = self.observation.lock().unwrap();
        if obs.focus == FocusStatus::Unavailable {
            return Err(BackendError::TargetUnavailable("Target closed".into()));
        }
        if obs.focus == FocusStatus::Minimized && !restore_minimized {
            return Err(BackendError::TargetMinimized("Target is minimized".into()));
        }
        if obs.focus == FocusStatus::Minimized && restore_minimized {
            obs.restore_minimized_seen = true;
        }
        obs.refocus_attempts += 1;
        if obs
            .refocus_succeeds_on
            .is_some_and(|n| obs.refocus_attempts >= n)
        {
            obs.focus = FocusStatus::Focused;
            Ok(true)
        } else {
            Ok(false)
        }
    }
    fn physical_generation(&self) -> u64 {
        self.observation.lock().unwrap().physical_gen
    }
    fn mouse_is_foreground(&self) -> bool {
        self.observation.lock().unwrap().mouse_foreground
    }
}
