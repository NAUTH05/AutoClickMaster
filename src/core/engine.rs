use super::action::*;
use std::{
    sync::{Arc, Condvar, Mutex},
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Idle,
    Recording,
    Preparing,
    Running,
    Paused,
    PausedInput,
    WaitingForFocus,
    RecoveringFocus,
    TargetUnavailable,
    RecoveryFailed,
    Stopping,
    Completed,
    Error,
}
impl State {
    pub fn active(self) -> bool {
        matches!(
            self,
            Self::Preparing
                | Self::Running
                | Self::Paused
                | Self::PausedInput
                | Self::WaitingForFocus
                | Self::RecoveringFocus
                | Self::Stopping
        )
    }
    pub fn paused_like(self) -> bool {
        matches!(
            self,
            Self::Paused | Self::PausedInput | Self::WaitingForFocus | Self::RecoveringFocus
        )
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::Idle => "Ready",
            Self::Recording => "Recording",
            Self::Preparing => "Starting",
            Self::Running => "Running",
            Self::Paused => "Paused by user",
            Self::PausedInput => "Paused (input)",
            Self::WaitingForFocus => "Waiting for focus",
            Self::RecoveringFocus => "Recovering focus",
            Self::TargetUnavailable => "Target unavailable",
            Self::RecoveryFailed => "Recovery failed",
            Self::Stopping => "Stopping",
            Self::Completed => "Completed",
            Self::Error => "Error",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InputKind {
    Mouse,
    Keyboard,
    Any,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FocusStatus {
    Focused,
    Unfocused,
    Minimized,
    Unavailable,
    NotRequired,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BackendError {
    FocusLost(String),
    TargetMinimized(String),
    TargetUnavailable(String),
    PositionBlocked(String),
    PhysicalConflict(String),
    Fatal(String),
}
impl BackendError {
    pub fn message(&self) -> &str {
        match self {
            Self::FocusLost(s)
            | Self::TargetMinimized(s)
            | Self::TargetUnavailable(s)
            | Self::PositionBlocked(s)
            | Self::PhysicalConflict(s)
            | Self::Fatal(s) => s,
        }
    }
    pub fn into_string(self) -> String {
        match self {
            Self::FocusLost(s)
            | Self::TargetMinimized(s)
            | Self::TargetUnavailable(s)
            | Self::PositionBlocked(s)
            | Self::PhysicalConflict(s)
            | Self::Fatal(s) => s,
        }
    }
}

#[derive(Debug, Clone)]
pub struct Snapshot {
    pub state: State,
    preparing: bool,
    pub current: String,
    pub current_name: String,
    /// Low-level input events submitted to the backend.
    pub actions: u64,
    /// Completed logical clicks (full down -> hold -> up without interruption).
    pub logical_clicks: u64,
    pub focus_recoveries: u64,
    pub cycles: u64,
    pub elapsed: Duration,
    pub max_late: Duration,
    pub status_detail: String,
    pub error: String,
}
impl Default for Snapshot {
    fn default() -> Self {
        Self {
            state: State::Idle,
            preparing: false,
            current: String::new(),
            current_name: String::new(),
            actions: 0,
            logical_clicks: 0,
            focus_recoveries: 0,
            cycles: 0,
            elapsed: Duration::ZERO,
            max_late: Duration::ZERO,
            status_detail: String::new(),
            error: String::new(),
        }
    }
}
#[derive(Debug, Clone, PartialEq)]
pub enum Input {
    Key(Key, bool),
    Move(Position),
    Button(Button, bool, Position),
    Scroll(Position, i32, i32),
}
impl Input {
    pub fn kind(&self) -> InputKind {
        match self {
            Self::Key(_, _) => InputKind::Keyboard,
            Self::Move(_) | Self::Button(_, _, _) | Self::Scroll(_, _, _) => InputKind::Mouse,
        }
    }
}
pub trait InputBackend: Send {
    fn validate(&mut self) -> AppResult<()>;
    fn emit(&mut self, input: Input) -> AppResult<()>;
    fn release_all(&mut self);
    fn select_target(&mut self, _target: Option<&TargetIdentity>) -> AppResult<()> {
        Ok(())
    }
    fn pause(&mut self) {
        self.release_all();
    }
    fn resume(&mut self) -> AppResult<()> {
        Ok(())
    }
    fn validate_for(&mut self, _kind: InputKind) -> Result<(), BackendError> {
        self.validate().map_err(BackendError::Fatal)
    }
    fn emit_checked(&mut self, input: Input) -> Result<(), BackendError> {
        self.emit(input).map_err(BackendError::Fatal)
    }
    fn focus_status(&self, _kind: InputKind) -> FocusStatus {
        FocusStatus::Focused
    }
    fn attempt_refocus(&mut self, _restore_minimized: bool) -> Result<bool, BackendError> {
        Ok(false)
    }
    fn physical_generation(&self) -> u64 {
        0
    }
    fn mouse_is_foreground(&self) -> bool {
        false
    }
    fn set_click_config(&mut self, _config: ClickConfig) {}
}
struct Shared {
    data: Mutex<Snapshot>,
    wake: Condvar,
}
pub struct Engine {
    shared: Arc<Shared>,
    worker: Mutex<Option<JoinHandle<()>>>,
}
impl Default for Engine {
    fn default() -> Self {
        Self::new()
    }
}
impl Engine {
    pub fn new() -> Self {
        Self {
            shared: Arc::new(Shared {
                data: Mutex::new(Snapshot::default()),
                wake: Condvar::new(),
            }),
            worker: Mutex::new(None),
        }
    }
    pub fn snapshot(&self) -> Snapshot {
        self.shared
            .data
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }
    pub fn recording(&self, on: bool) -> AppResult<()> {
        let mut d = self.shared.data.lock().unwrap();
        if d.state.active() {
            return Err("Stop playback before recording".into());
        }
        if on && d.state == State::Recording {
            return Err("Recording already started".into());
        }
        *d = Snapshot {
            state: if on { State::Recording } else { State::Idle },
            ..Default::default()
        };
        Ok(())
    }
    pub fn start(
        &self,
        steps: Vec<Step>,
        settings: Playback,
        backend: Box<dyn InputBackend>,
    ) -> AppResult<()> {
        Profile {
            playback: settings.clone(),
            ..Profile::default()
        }
        .validate(&[])?;
        validate_steps(&steps, 0, &mut 0, &[])?;
        if !steps.iter().any(|s| s.enabled) {
            return Err("Add or enable an action first".into());
        }
        let mut slot = self.worker.lock().unwrap();
        {
            let mut d = self.shared.data.lock().unwrap();
            if d.state.active() || d.state == State::Recording {
                return Err("Another job is active".into());
            }
            // Publish the reservation before recording can acquire the lock.
            *d = Snapshot {
                state: State::Preparing,
                preparing: true,
                ..Snapshot::default()
            };
        }
        if let Some(w) = slot.take()
            && w.join().is_err()
        {
            self.shared.data.lock().unwrap().state = State::Error;
            return Err("Previous worker panicked".into());
        }
        let shared = self.shared.clone();
        let default_kind = sequence_input_kind(&steps);
        *slot = Some(thread::spawn(move || {
            let mut runner = Runner {
                shared: shared.clone(),
                backend,
                settings,
                deadline: Instant::now(),
                last_emit: None,
                started: Instant::now(),
                default_kind,
            };
            runner
                .backend
                .set_click_config(runner.settings.click.clone());
            let result =
                std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| runner.run(&steps)));
            runner.backend.release_all();
            let mut d = shared.data.lock().unwrap_or_else(|e| e.into_inner());
            d.elapsed = runner.started.elapsed();
            match result {
                Ok(Ok(())) => {
                    d.state = State::Completed;
                    d.status_detail.clear();
                }
                Ok(Err(RunError::Cancelled)) => {
                    d.state = State::Idle;
                    d.status_detail.clear();
                }
                Ok(Err(RunError::TargetUnavailable(e))) => {
                    d.state = State::TargetUnavailable;
                    d.error = e.clone();
                    d.status_detail = e;
                }
                Ok(Err(RunError::RecoveryFailed(e))) => {
                    d.state = State::RecoveryFailed;
                    d.error = e.clone();
                    d.status_detail = e;
                }
                Ok(Err(RunError::Failed(e))) => {
                    d.state = State::Error;
                    d.error = e.clone();
                    d.status_detail = e;
                }
                Err(_) => {
                    d.state = State::Error;
                    d.error = "Automation worker panicked; input cleanup attempted".into();
                    d.status_detail = d.error.clone();
                }
            }
        }));
        Ok(())
    }
    pub fn pause_resume(&self) {
        let mut d = self.shared.data.lock().unwrap();
        match d.state {
            State::Running | State::Preparing | State::WaitingForFocus | State::RecoveringFocus => {
                d.state = State::Paused;
                d.status_detail = "Paused by user".into();
            }
            State::Paused | State::PausedInput => {
                d.state = if d.preparing {
                    State::Preparing
                } else {
                    State::Running
                };
                d.status_detail.clear();
            }
            _ => {}
        }
        self.shared.wake.notify_all();
    }
    pub fn pause(&self) {
        let mut d = self.shared.data.lock().unwrap();
        if matches!(
            d.state,
            State::Running
                | State::Preparing
                | State::WaitingForFocus
                | State::RecoveringFocus
                | State::PausedInput
        ) {
            d.state = State::Paused;
            d.status_detail = "Paused by user".into();
            self.shared.wake.notify_all();
        }
    }
    pub fn stop(&self) {
        self.request_stop();
    }
    pub fn pause_for_input(&self) {
        let mut d = self.shared.data.lock().unwrap();
        if matches!(
            d.state,
            State::Running | State::WaitingForFocus | State::RecoveringFocus
        ) {
            d.state = State::PausedInput;
            d.status_detail = "Paused due to physical input".into();
            self.shared.wake.notify_all();
        }
    }
    fn request_stop(&self) {
        let mut d = self.shared.data.lock().unwrap();
        if d.state.active() {
            d.state = State::Stopping;
            d.status_detail = "Stopping…".into();
        }
        self.shared.wake.notify_all();
    }
    pub fn shutdown(&self) {
        self.stop();
        if let Some(w) = self.worker.lock().unwrap().take() {
            let _ = w.join();
        }
    }
}
impl Drop for Engine {
    fn drop(&mut self) {
        self.shutdown();
    }
}

enum RunError {
    Cancelled,
    TargetUnavailable(String),
    RecoveryFailed(String),
    Failed(String),
}
impl From<String> for RunError {
    fn from(s: String) -> Self {
        if s == "Cancelled" {
            Self::Cancelled
        } else {
            Self::Failed(s)
        }
    }
}

fn sequence_input_kind(steps: &[Step]) -> InputKind {
    fn scan(steps: &[Step], mouse: &mut bool, key: &mut bool) {
        for s in steps.iter().filter(|s| s.enabled) {
            match &s.action {
                Action::KeyDown { .. }
                | Action::KeyUp { .. }
                | Action::Tap { .. }
                | Action::Combo { .. } => *key = true,
                Action::Move { .. }
                | Action::Button { .. }
                | Action::Click { .. }
                | Action::Scroll { .. } => *mouse = true,
                Action::Repeat { actions, .. } => scan(actions, mouse, key),
                Action::Wait { .. } | Action::Stop => {}
            }
        }
    }
    let (mut mouse, mut key) = (false, false);
    scan(steps, &mut mouse, &mut key);
    match (mouse, key) {
        (true, false) => InputKind::Mouse,
        (false, true) => InputKind::Keyboard,
        _ => InputKind::Any,
    }
}

struct Runner {
    shared: Arc<Shared>,
    backend: Box<dyn InputBackend>,
    settings: Playback,
    deadline: Instant,
    last_emit: Option<Instant>,
    started: Instant,
    default_kind: InputKind,
}

enum CheckpointOutcome {
    Ready,
    Recovered,
}

impl Runner {
    fn sleep_interruptible(&mut self, duration: Duration) -> Result<(), RunError> {
        let until = Instant::now() + duration;
        loop {
            let now = Instant::now();
            if now >= until {
                return Ok(());
            }
            let d = self.shared.data.lock().unwrap();
            if d.state == State::Stopping {
                return Err(RunError::Cancelled);
            }
            if matches!(d.state, State::Paused | State::PausedInput) {
                return Ok(());
            }
            let _unused = self
                .shared
                .wake
                .wait_timeout(d, (until - now).min(Duration::from_millis(50)))
                .unwrap();
        }
    }

    fn wait_while_paused(&mut self) -> Result<bool, RunError> {
        let mut d = self.shared.data.lock().unwrap();
        if !matches!(d.state, State::Paused | State::PausedInput) {
            return Ok(false);
        }
        let start = Instant::now();
        drop(d);
        self.backend.pause();
        d = self.shared.data.lock().unwrap();
        while matches!(d.state, State::Paused | State::PausedInput) {
            d = self.shared.wake.wait(d).unwrap();
        }
        self.deadline += start.elapsed();
        if d.state == State::Stopping {
            return Err(RunError::Cancelled);
        }
        drop(d);
        match self.backend.resume() {
            Ok(()) => Ok(true),
            Err(e) => {
                // If resume validation fails due to focus loss, let the next validation handle recovery.
                if e.contains("focus") || e.contains("minimized") {
                    Ok(true)
                } else {
                    Err(RunError::Failed(e))
                }
            }
        }
    }

    fn handle_focus_issue(
        &mut self,
        kind: InputKind,
        err: BackendError,
    ) -> Result<CheckpointOutcome, RunError> {
        let policy = self.settings.focus.policy;
        let is_minimized = matches!(err, BackendError::TargetMinimized(_));
        if is_minimized
            && !self.settings.focus.restore_minimized
            && policy == FocusPolicy::StopOnFocusLoss
        {
            return Err(RunError::TargetUnavailable(err.into_string()));
        }
        match policy {
            FocusPolicy::StopOnFocusLoss => Err(RunError::Failed(err.into_string())),
            FocusPolicy::PauseUntilFocused => self.wait_for_focus(kind, err.into_string()),
            FocusPolicy::AutoRefocus => self.auto_refocus(kind, err.into_string()),
        }
    }

    fn wait_for_focus(
        &mut self,
        kind: InputKind,
        reason: String,
    ) -> Result<CheckpointOutcome, RunError> {
        let start = Instant::now();
        self.backend.pause();
        {
            let mut d = self.shared.data.lock().unwrap();
            if d.state == State::Stopping {
                return Err(RunError::Cancelled);
            }
            if d.state != State::Paused {
                d.state = State::WaitingForFocus;
                d.status_detail = reason;
            }
        }
        loop {
            {
                let d = self.shared.data.lock().unwrap();
                match d.state {
                    State::Stopping => {
                        self.deadline += start.elapsed();
                        return Err(RunError::Cancelled);
                    }
                    State::Paused | State::PausedInput => {
                        drop(d);
                        self.wait_while_paused()?;
                        self.deadline += start.elapsed();
                        return Ok(CheckpointOutcome::Recovered);
                    }
                    _ => {}
                }
            }
            match self.backend.focus_status(kind) {
                FocusStatus::Focused | FocusStatus::NotRequired => {
                    let mut d = self.shared.data.lock().unwrap();
                    if d.state == State::Stopping {
                        self.deadline += start.elapsed();
                        return Err(RunError::Cancelled);
                    }
                    if d.state == State::Paused {
                        // Manual pause always wins over automatic resume.
                        drop(d);
                        self.wait_while_paused()?;
                        self.deadline += start.elapsed();
                        return Ok(CheckpointOutcome::Recovered);
                    }
                    self.deadline += start.elapsed();
                    if self.settings.focus.resume_on_recover {
                        d.state = if d.preparing {
                            State::Preparing
                        } else {
                            State::Running
                        };
                        d.status_detail.clear();
                        d.focus_recoveries += 1;
                        drop(d);
                        let _ = self.backend.resume();
                        return Ok(CheckpointOutcome::Recovered);
                    } else {
                        d.state = State::Paused;
                        d.status_detail = "Target focused — click Resume to continue".into();
                        drop(d);
                        self.wait_while_paused()?;
                        return Ok(CheckpointOutcome::Recovered);
                    }
                }
                FocusStatus::Unavailable => {
                    self.deadline += start.elapsed();
                    return Err(RunError::TargetUnavailable(
                        "Target closed or handle changed while waiting for focus".into(),
                    ));
                }
                FocusStatus::Unfocused | FocusStatus::Minimized => {
                    let d = self.shared.data.lock().unwrap();
                    if d.state == State::WaitingForFocus {
                        let _unused = self
                            .shared
                            .wake
                            .wait_timeout(d, Duration::from_millis(80))
                            .unwrap();
                    }
                }
            }
        }
    }

    fn auto_refocus(
        &mut self,
        kind: InputKind,
        reason: String,
    ) -> Result<CheckpointOutcome, RunError> {
        let start = Instant::now();
        let gen_before = self.backend.physical_generation();
        self.backend.pause();
        let cfg = self.settings.focus.clone();

        {
            let mut d = self.shared.data.lock().unwrap();
            if d.state == State::Stopping {
                return Err(RunError::Cancelled);
            }
            if d.state == State::Paused {
                drop(d);
                self.wait_while_paused()?;
                self.deadline += start.elapsed();
                return Ok(CheckpointOutcome::Recovered);
            }
            d.state = State::RecoveringFocus;
            d.status_detail = format!("Recovering target focus ({reason})");
        }

        let timeout = Duration::from_millis(cfg.timeout_ms);
        let cooldown = Duration::from_millis(cfg.cooldown_ms);
        let mut attempts = 0u32;

        loop {
            {
                let d = self.shared.data.lock().unwrap();
                match d.state {
                    State::Stopping => {
                        self.deadline += start.elapsed();
                        return Err(RunError::Cancelled);
                    }
                    State::Paused | State::PausedInput => {
                        drop(d);
                        self.wait_while_paused()?;
                        self.deadline += start.elapsed();
                        return Ok(CheckpointOutcome::Recovered);
                    }
                    _ => {}
                }
            }

            if cfg.pause_on_user_switch
                && attempts > 0
                && self.backend.physical_generation() != gen_before
            {
                let mut d = self.shared.data.lock().unwrap();
                if d.state != State::Stopping && d.state != State::Paused {
                    d.state = State::PausedInput;
                    d.status_detail =
                        "Paused: user activity detected while recovering focus".into();
                }
                drop(d);
                self.wait_while_paused()?;
                self.deadline += start.elapsed();
                return Ok(CheckpointOutcome::Recovered);
            }

            match self.backend.focus_status(kind) {
                FocusStatus::Focused | FocusStatus::NotRequired => {
                    // Brief settle for target window readiness.
                    self.sleep_interruptible(cooldown.min(Duration::from_millis(80)))?;
                    let mut d = self.shared.data.lock().unwrap();
                    if d.state == State::Stopping {
                        self.deadline += start.elapsed();
                        return Err(RunError::Cancelled);
                    }
                    if d.state == State::Paused {
                        drop(d);
                        self.wait_while_paused()?;
                        self.deadline += start.elapsed();
                        return Ok(CheckpointOutcome::Recovered);
                    }
                    self.deadline += start.elapsed();
                    d.focus_recoveries += 1;
                    if cfg.resume_on_recover {
                        d.state = if d.preparing {
                            State::Preparing
                        } else {
                            State::Running
                        };
                        d.status_detail.clear();
                        drop(d);
                        let _ = self.backend.resume();
                        return Ok(CheckpointOutcome::Recovered);
                    } else {
                        d.state = State::Paused;
                        d.status_detail = "Focus recovered — click Resume to continue".into();
                        drop(d);
                        self.wait_while_paused()?;
                        return Ok(CheckpointOutcome::Recovered);
                    }
                }
                FocusStatus::Unavailable => {
                    self.deadline += start.elapsed();
                    return Err(RunError::TargetUnavailable(
                        "Target closed or became unavailable during focus recovery".into(),
                    ));
                }
                FocusStatus::Minimized if !cfg.restore_minimized => {
                    self.deadline += start.elapsed();
                    return Err(RunError::RecoveryFailed(
                        "Target is minimized. Restore it or enable 'Restore minimized window'."
                            .into(),
                    ));
                }
                FocusStatus::Unfocused | FocusStatus::Minimized => {
                    if attempts >= cfg.max_attempts || start.elapsed() >= timeout {
                        self.deadline += start.elapsed();
                        return Err(RunError::RecoveryFailed(format!(
                            "Could not restore target focus after {attempts} attempt(s). Focus the window manually."
                        )));
                    }
                    attempts += 1;
                    {
                        let mut d = self.shared.data.lock().unwrap();
                        if d.state == State::RecoveringFocus {
                            d.status_detail = format!(
                                "Recovering focus (attempt {attempts}/{})",
                                cfg.max_attempts
                            );
                        }
                    }
                    match self.backend.attempt_refocus(cfg.restore_minimized) {
                        Ok(true) => {
                            // Next loop iteration will verify FocusStatus::Focused and settle.
                            continue;
                        }
                        Ok(false) => {
                            self.sleep_interruptible(cooldown)?;
                        }
                        Err(BackendError::TargetUnavailable(e)) => {
                            self.deadline += start.elapsed();
                            return Err(RunError::TargetUnavailable(e));
                        }
                        Err(BackendError::TargetMinimized(e)) => {
                            self.deadline += start.elapsed();
                            return Err(RunError::RecoveryFailed(e));
                        }
                        Err(e) => {
                            self.deadline += start.elapsed();
                            return Err(RunError::Failed(e.into_string()));
                        }
                    }
                }
            }
        }
    }

    fn checkpoint_for(&mut self, kind: InputKind) -> Result<CheckpointOutcome, RunError> {
        let mut recovered = false;
        loop {
            {
                let d = self.shared.data.lock().unwrap();
                if d.state == State::Stopping {
                    return Err(RunError::Cancelled);
                }
            }
            if self.wait_while_paused()? {
                recovered = true;
                continue;
            }
            {
                let mut d = self.shared.data.lock().unwrap();
                d.elapsed = self.started.elapsed();
            }
            match self.backend.validate_for(kind) {
                Ok(()) => {
                    return Ok(if recovered {
                        CheckpointOutcome::Recovered
                    } else {
                        CheckpointOutcome::Ready
                    });
                }
                Err(e @ (BackendError::FocusLost(_) | BackendError::TargetMinimized(_))) => {
                    self.handle_focus_issue(kind, e)?;
                    recovered = true;
                }
                Err(BackendError::TargetUnavailable(e)) => {
                    return Err(RunError::TargetUnavailable(e));
                }
                Err(BackendError::PhysicalConflict(e)) => {
                    if self.settings.pause_on_input {
                        {
                            let mut d = self.shared.data.lock().unwrap();
                            if d.state != State::Stopping && d.state != State::Paused {
                                d.state = State::PausedInput;
                                d.status_detail = e;
                            }
                        }
                        self.wait_while_paused()?;
                        recovered = true;
                    } else {
                        return Err(RunError::Failed(e));
                    }
                }
                Err(BackendError::PositionBlocked(e) | BackendError::Fatal(e)) => {
                    return Err(RunError::Failed(e));
                }
            }
        }
    }

    fn wait_for(
        &mut self,
        ms: u64,
        scaled: bool,
        kind: InputKind,
    ) -> Result<CheckpointOutcome, RunError> {
        let seconds = ms as f64 / 1000.0 / if scaled { self.settings.speed } else { 1.0 };
        self.deadline += Duration::from_secs_f64(seconds);
        let mut interrupted = false;
        loop {
            if matches!(self.checkpoint_for(kind)?, CheckpointOutcome::Recovered) {
                interrupted = true;
            }
            let now = Instant::now();
            if now >= self.deadline {
                return Ok(if interrupted {
                    CheckpointOutcome::Recovered
                } else {
                    CheckpointOutcome::Ready
                });
            }
            let d = self.shared.data.lock().unwrap();
            if d.state == State::Stopping || matches!(d.state, State::Paused | State::PausedInput) {
                drop(d);
                continue;
            }
            let _unused = self
                .shared
                .wake
                .wait_timeout(d, (self.deadline - now).min(Duration::from_millis(80)))
                .unwrap();
        }
    }

    fn wait(&mut self, ms: u64, scaled: bool) -> Result<CheckpointOutcome, RunError> {
        self.wait_for(ms, scaled, self.default_kind)
    }

    fn enforce_rate_limit(&mut self, kind: InputKind) -> Result<(), RunError> {
        let minimum = Duration::from_millis(self.settings.min_interval_ms).max(
            Duration::from_secs_f64(1.0 / f64::from(self.settings.max_actions_per_second)),
        );
        if let Some(last) = self.last_emit {
            let earliest = last + minimum;
            if Instant::now() < earliest {
                let old = self.deadline;
                self.deadline = earliest;
                self.wait_for(0, false, kind)?;
                self.deadline = old.max(self.deadline);
            }
        }
        Ok(())
    }

    fn emit(&mut self, input: Input) -> Result<(), RunError> {
        let kind = input.kind();
        loop {
            self.checkpoint_for(kind)?;
            self.enforce_rate_limit(kind)?;
            match self.backend.emit_checked(input.clone()) {
                Ok(()) => {
                    self.last_emit = Some(Instant::now());
                    let mut d = self.shared.data.lock().unwrap();
                    d.actions += 1;
                    d.max_late = d
                        .max_late
                        .max(Instant::now().saturating_duration_since(self.deadline));
                    return Ok(());
                }
                Err(e @ (BackendError::FocusLost(_) | BackendError::TargetMinimized(_))) => {
                    // Input was NOT delivered; recover and retry safely.
                    self.handle_focus_issue(kind, e)?;
                }
                Err(BackendError::TargetUnavailable(e)) => {
                    return Err(RunError::TargetUnavailable(e));
                }
                Err(BackendError::PhysicalConflict(e)) => {
                    if self.settings.pause_on_input {
                        {
                            let mut d = self.shared.data.lock().unwrap();
                            if d.state != State::Stopping && d.state != State::Paused {
                                d.state = State::PausedInput;
                                d.status_detail = e;
                            }
                        }
                        self.wait_while_paused()?;
                    } else {
                        return Err(RunError::Failed(e));
                    }
                }
                Err(BackendError::PositionBlocked(e) | BackendError::Fatal(e)) => {
                    return Err(RunError::Failed(e));
                }
            }
        }
    }

    fn hold(&mut self, ms: u64, kind: InputKind) -> Result<CheckpointOutcome, RunError> {
        // A delayed press must not consume the requested hold duration.
        // Other waits retain cumulative deadlines to avoid ordinary timing drift.
        if let Some(pressed) = self.last_emit {
            self.deadline = self.deadline.max(pressed);
        }
        self.wait_for(ms, true, kind)
    }

    fn run(&mut self, steps: &[Step]) -> Result<(), RunError> {
        self.wait(self.settings.countdown_ms, false)?;
        {
            let mut d = self.shared.data.lock().unwrap();
            if d.state == State::Stopping {
                return Err(RunError::Cancelled);
            }
            d.preparing = false;
            if !d.state.paused_like() {
                d.state = State::Running;
            }
        }
        let mut cycle = 0;
        loop {
            if !self.sequence(steps)? {
                break;
            }
            cycle += 1;
            self.shared.data.lock().unwrap().cycles = cycle;
            if self.settings.repeats != 0 && cycle >= u64::from(self.settings.repeats) {
                break;
            }
            self.wait(
                self.settings
                    .loop_delay_ms
                    .max(u64::from(self.last_emit.is_none())),
                false,
            )?;
        }
        Ok(())
    }

    fn step_kind(action: &Action) -> InputKind {
        match action {
            Action::KeyDown { .. }
            | Action::KeyUp { .. }
            | Action::Tap { .. }
            | Action::Combo { .. } => InputKind::Keyboard,
            Action::Move { .. }
            | Action::Button { .. }
            | Action::Click { .. }
            | Action::Scroll { .. } => InputKind::Mouse,
            Action::Wait { .. } | Action::Repeat { .. } | Action::Stop => InputKind::Any,
        }
    }

    fn sequence(&mut self, steps: &[Step]) -> Result<bool, RunError> {
        for s in steps.iter().filter(|s| s.enabled) {
            let kind = Self::step_kind(&s.action);
            self.checkpoint_for(kind)?;
            {
                let mut d = self.shared.data.lock().unwrap();
                d.current.clone_from(&s.id);
                d.current_name.clone_from(&s.name);
            }
            self.backend
                .select_target(s.target.as_ref())
                .map_err(RunError::Failed)?;
            self.wait_for(s.before_ms, true, kind)?;
            match &s.action {
                Action::KeyDown { key } => self.emit(Input::Key(*key, true))?,
                Action::KeyUp { key } => self.emit(Input::Key(*key, false))?,
                Action::Tap { key, hold_ms } => {
                    self.emit(Input::Key(*key, true))?;
                    let outcome = self.hold(*hold_ms, InputKind::Keyboard)?;
                    if matches!(outcome, CheckpointOutcome::Ready) {
                        self.emit(Input::Key(*key, false))?;
                    } else {
                        // Interruption during hold already released owned keys via backend.pause().
                        // Ensure key-up is not duplicated, and do not replay the tap.
                        let _ = self.emit_release_only(Input::Key(*key, false));
                    }
                }
                Action::Combo { keys, hold_ms } => {
                    for k in keys {
                        self.emit(Input::Key(*k, true))?;
                    }
                    let outcome = self.hold(*hold_ms, InputKind::Keyboard)?;
                    if matches!(outcome, CheckpointOutcome::Ready) {
                        for k in keys.iter().rev() {
                            self.emit(Input::Key(*k, false))?;
                        }
                    } else {
                        for k in keys.iter().rev() {
                            let _ = self.emit_release_only(Input::Key(*k, false));
                        }
                    }
                }
                Action::Move { position } => self.emit(Input::Move(position.clone()))?,
                Action::Button {
                    button,
                    down,
                    position,
                } => self.emit(Input::Button(*button, *down, position.clone()))?,
                Action::Click {
                    position,
                    button,
                    count,
                    hold_ms,
                    interval_ms,
                } => {
                    let eff_hold = if self.backend.mouse_is_foreground() {
                        (*hold_ms).max(self.settings.click.min_hold_ms)
                    } else {
                        *hold_ms
                    };
                    for i in 0..*count {
                        // Phase 1: Button down (retries safely if focus lost before delivery)
                        self.emit(Input::Button(*button, true, position.clone()))?;
                        // Phase 2: Hold duration (if interrupted here, backend.pause() releases the
                        // button cleanly; we MUST NOT replay button-down to avoid duplicate clicks).
                        let hold_outcome = self.hold(eff_hold, InputKind::Mouse)?;
                        if matches!(hold_outcome, CheckpointOutcome::Ready) {
                            // Phase 3: Button up without moving the cursor again
                            match self.emit_release_click(*button, position.clone())? {
                                true => {
                                    self.shared.data.lock().unwrap().logical_clicks += 1;
                                }
                                false => {
                                    // Interrupted right before release; backend cleaned up.
                                    // Do not replay this click.
                                }
                            }
                        } else {
                            // Already released during pause/focus-loss cleanup; do not duplicate.
                            let _ = self.emit_release_only(Input::Button(
                                *button,
                                false,
                                position.clone(),
                            ));
                        }
                        if i + 1 < *count {
                            self.wait_for(*interval_ms, true, InputKind::Mouse)?;
                        }
                    }
                }
                Action::Scroll {
                    position,
                    vertical,
                    horizontal,
                } => self.emit(Input::Scroll(position.clone(), *vertical, *horizontal))?,
                Action::Wait { ms } => {
                    self.wait(*ms, true)?;
                }
                Action::Repeat {
                    count,
                    interval_ms,
                    actions,
                } => {
                    for i in 0..*count {
                        self.checkpoint_for(InputKind::Any)?;
                        if !self.sequence(actions)? {
                            return Ok(false);
                        }
                        if i + 1 < *count {
                            self.wait(*interval_ms, true)?;
                        }
                    }
                }
                Action::Stop => return Ok(false),
            }
            self.wait_for(s.after_ms, true, kind)?;
        }
        Ok(true)
    }

    /// Emits button-up for a click. Returns `Ok(true)` if delivered normally, `Ok(false)` if
    /// focus was lost before release (in which case cleanup released the button and we must not
    /// duplicate the click).
    fn emit_release_click(&mut self, button: Button, position: Position) -> Result<bool, RunError> {
        if matches!(
            self.checkpoint_for(InputKind::Mouse)?,
            CheckpointOutcome::Recovered
        ) {
            return Ok(false);
        }
        self.enforce_rate_limit(InputKind::Mouse)?;
        match self
            .backend
            .emit_checked(Input::Button(button, false, position))
        {
            Ok(()) => {
                self.last_emit = Some(Instant::now());
                let mut d = self.shared.data.lock().unwrap();
                d.actions += 1;
                d.max_late = d
                    .max_late
                    .max(Instant::now().saturating_duration_since(self.deadline));
                Ok(true)
            }
            Err(e @ (BackendError::FocusLost(_) | BackendError::TargetMinimized(_))) => {
                self.handle_focus_issue(InputKind::Mouse, e)?;
                Ok(false)
            }
            Err(BackendError::TargetUnavailable(e)) => Err(RunError::TargetUnavailable(e)),
            Err(
                BackendError::PhysicalConflict(e)
                | BackendError::PositionBlocked(e)
                | BackendError::Fatal(e),
            ) => Err(RunError::Failed(e)),
        }
    }

    fn emit_release_only(&mut self, input: Input) -> Result<(), RunError> {
        // Best-effort release if still held; backend.emit_checked ignores non-held releases.
        let _ = self.backend.emit_checked(input);
        Ok(())
    }
}
