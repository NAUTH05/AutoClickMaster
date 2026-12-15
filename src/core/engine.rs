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
    Stopping,
    Completed,
    Error,
}
impl State {
    pub fn active(self) -> bool {
        matches!(
            self,
            Self::Preparing | Self::Running | Self::Paused | Self::Stopping
        )
    }
}
#[derive(Debug, Clone)]
pub struct Snapshot {
    pub state: State,
    preparing: bool,
    pub current: String,
    pub current_name: String,
    pub actions: u64,
    pub cycles: u64,
    pub elapsed: Duration,
    pub max_late: Duration,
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
            cycles: 0,
            elapsed: Duration::ZERO,
            max_late: Duration::ZERO,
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
        *slot = Some(thread::spawn(move || {
            let mut runner = Runner {
                shared: shared.clone(),
                backend,
                settings,
                deadline: Instant::now(),
                last_emit: None,
                started: Instant::now(),
            };
            let result =
                std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| runner.run(&steps)));
            runner.backend.release_all();
            let mut d = shared.data.lock().unwrap_or_else(|e| e.into_inner());
            d.elapsed = runner.started.elapsed();
            match result {
                Ok(Ok(())) => d.state = State::Completed,
                Ok(Err(e)) if e == "Cancelled" => d.state = State::Idle,
                Ok(Err(e)) => {
                    d.state = State::Error;
                    d.error = e;
                }
                Err(_) => {
                    d.state = State::Error;
                    d.error = "Automation worker panicked; input cleanup attempted".into();
                }
            }
        }));
        Ok(())
    }
    pub fn pause_resume(&self) {
        let mut d = self.shared.data.lock().unwrap();
        match d.state {
            State::Running | State::Preparing => d.state = State::Paused,
            State::Paused => {
                d.state = if d.preparing {
                    State::Preparing
                } else {
                    State::Running
                }
            }
            _ => {}
        }
        self.shared.wake.notify_all();
    }
    pub fn pause(&self) {
        let mut d = self.shared.data.lock().unwrap();
        if matches!(d.state, State::Running | State::Preparing) {
            d.state = State::Paused;
            self.shared.wake.notify_all();
        }
    }
    pub fn stop(&self) {
        self.request_stop();
    }
    pub fn pause_for_input(&self) {
        let mut d = self.shared.data.lock().unwrap();
        if d.state == State::Running {
            d.state = State::Paused;
            self.shared.wake.notify_all();
        }
    }
    fn request_stop(&self) {
        let mut d = self.shared.data.lock().unwrap();
        if d.state.active() {
            d.state = State::Stopping;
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
struct Runner {
    shared: Arc<Shared>,
    backend: Box<dyn InputBackend>,
    settings: Playback,
    deadline: Instant,
    last_emit: Option<Instant>,
    started: Instant,
}
impl Runner {
    fn checkpoint(&mut self) -> AppResult<()> {
        let mut d = self.shared.data.lock().unwrap();
        if d.state == State::Stopping {
            return Err("Cancelled".into());
        }
        if d.state == State::Paused {
            let start = Instant::now();
            drop(d);
            self.backend.pause();
            d = self.shared.data.lock().unwrap();
            while d.state == State::Paused {
                d = self.shared.wake.wait(d).unwrap();
            }
            self.deadline += start.elapsed();
            if d.state == State::Stopping {
                return Err("Cancelled".into());
            }
            drop(d);
            self.backend.resume()?;
            d = self.shared.data.lock().unwrap();
        }
        d.elapsed = self.started.elapsed();
        drop(d);
        self.backend.validate()
    }
    fn wait(&mut self, ms: u64, scaled: bool) -> AppResult<()> {
        let seconds = ms as f64 / 1000.0 / if scaled { self.settings.speed } else { 1.0 };
        self.deadline += Duration::from_secs_f64(seconds);
        loop {
            self.checkpoint()?;
            let now = Instant::now();
            if now >= self.deadline {
                return Ok(());
            }
            let d = self.shared.data.lock().unwrap();
            if d.state == State::Stopping || d.state == State::Paused {
                drop(d);
                continue;
            }
            let _unused = self
                .shared
                .wake
                .wait_timeout(d, (self.deadline - now).min(Duration::from_millis(100)))
                .unwrap();
        }
    }
    fn emit(&mut self, input: Input) -> AppResult<()> {
        self.checkpoint()?;
        let minimum = Duration::from_millis(self.settings.min_interval_ms).max(
            Duration::from_secs_f64(1.0 / f64::from(self.settings.max_actions_per_second)),
        );
        if let Some(last) = self.last_emit {
            let earliest = last + minimum;
            if Instant::now() < earliest {
                let old = self.deadline;
                self.deadline = earliest;
                self.wait(0, false)?;
                self.deadline = old.max(self.deadline);
            }
        }
        self.backend.emit(input)?;
        self.last_emit = Some(Instant::now());
        let mut d = self.shared.data.lock().unwrap();
        d.actions += 1;
        d.max_late = d
            .max_late
            .max(Instant::now().saturating_duration_since(self.deadline));
        Ok(())
    }
    fn hold(&mut self, ms: u64) -> AppResult<()> {
        // A delayed press must not consume the requested hold duration.
        // Other waits retain cumulative deadlines to avoid ordinary timing drift.
        if let Some(pressed) = self.last_emit {
            self.deadline = self.deadline.max(pressed);
        }
        self.wait(ms, true)
    }
    fn run(&mut self, steps: &[Step]) -> AppResult<()> {
        self.wait(self.settings.countdown_ms, false)?;
        {
            let mut d = self.shared.data.lock().unwrap();
            if d.state == State::Stopping {
                return Err("Cancelled".into());
            }
            d.preparing = false;
            if d.state != State::Paused {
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
    fn sequence(&mut self, steps: &[Step]) -> AppResult<bool> {
        for s in steps.iter().filter(|s| s.enabled) {
            self.checkpoint()?;
            {
                let mut d = self.shared.data.lock().unwrap();
                d.current.clone_from(&s.id);
                d.current_name.clone_from(&s.name);
            }
            self.backend.select_target(s.target.as_ref())?;
            self.wait(s.before_ms, true)?;
            match &s.action {
                Action::KeyDown { key } => self.emit(Input::Key(*key, true))?,
                Action::KeyUp { key } => self.emit(Input::Key(*key, false))?,
                Action::Tap { key, hold_ms } => {
                    self.emit(Input::Key(*key, true))?;
                    self.hold(*hold_ms)?;
                    self.emit(Input::Key(*key, false))?;
                }
                Action::Combo { keys, hold_ms } => {
                    for k in keys {
                        self.emit(Input::Key(*k, true))?;
                    }
                    self.hold(*hold_ms)?;
                    for k in keys.iter().rev() {
                        self.emit(Input::Key(*k, false))?;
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
                    for i in 0..*count {
                        self.emit(Input::Button(*button, true, position.clone()))?;
                        self.hold(*hold_ms)?;
                        self.emit(Input::Button(*button, false, position.clone()))?;
                        if i + 1 < *count {
                            self.wait(*interval_ms, true)?;
                        }
                    }
                }
                Action::Scroll {
                    position,
                    vertical,
                    horizontal,
                } => self.emit(Input::Scroll(position.clone(), *vertical, *horizontal))?,
                Action::Wait { ms } => self.wait(*ms, true)?,
                Action::Repeat {
                    count,
                    interval_ms,
                    actions,
                } => {
                    for i in 0..*count {
                        self.checkpoint()?;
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
            self.wait(s.after_ms, true)?;
        }
        Ok(true)
    }
}
