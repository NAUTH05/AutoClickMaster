use super::{action::*, engine::Input};
use std::time::Instant;
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecordScope {
    Target,
    Global,
}
#[derive(Debug, Clone)]
pub struct RecordOptions {
    pub scope: RecordScope,
    pub mouse: bool,
    pub keyboard: bool,
    pub movement: bool,
}
impl Default for RecordOptions {
    fn default() -> Self {
        Self {
            scope: RecordScope::Target,
            mouse: true,
            keyboard: true,
            movement: false,
        }
    }
}
pub struct Recorder {
    pub options: RecordOptions,
    pub steps: Vec<Step>,
    pub started: Instant,
    last: Instant,
    pub overflow: bool,
    paused: Option<Instant>,
}
impl Recorder {
    pub fn new(options: RecordOptions) -> Self {
        Self {
            options,
            steps: vec![],
            started: Instant::now(),
            last: Instant::now(),
            overflow: false,
            paused: None,
        }
    }
    pub fn paused(&self) -> bool {
        self.paused.is_some()
    }
    pub fn toggle_pause(&mut self, now: Instant) {
        if let Some(start) = self.paused.take() {
            let delay = now.saturating_duration_since(start);
            self.started += delay;
            self.last += delay
        } else {
            self.paused = Some(now)
        }
    }
    pub fn elapsed(&self) -> u64 {
        self.paused
            .unwrap_or_else(Instant::now)
            .saturating_duration_since(self.started)
            .as_secs()
    }
    pub fn push(&mut self, input: Input, time: Instant) {
        if self.paused() || time < self.started {
            return;
        }
        if self.steps.len() >= 100_000 {
            self.overflow = true;
            return;
        }
        if matches!(input, Input::Key(..)) && !self.options.keyboard {
            return;
        }
        if !matches!(input, Input::Key(..)) && !self.options.mouse {
            return;
        }
        if matches!(input, Input::Move(..))
            && (!self.options.movement
                || time.saturating_duration_since(self.last).as_millis() < 10)
        {
            return;
        }
        let action = match input {
            Input::Key(key, true) => Action::KeyDown { key },
            Input::Key(key, false) => Action::KeyUp { key },
            Input::Move(position) => Action::Move { position },
            Input::Button(button, down, position) => Action::Button {
                button,
                down,
                position,
            },
            Input::Scroll(position, vertical, horizontal) => Action::Scroll {
                position,
                vertical,
                horizontal,
            },
        };
        let mut step = Step::new("Recorded", action);
        step.before_ms = time.saturating_duration_since(self.last).as_millis() as u64;
        self.last = time;
        self.steps.push(step);
    }
}

/// Only fold adjacent matching pairs. Interleaved drag and chord events retain exact ordering.
pub fn readable(steps: Vec<Step>) -> Vec<Step> {
    let mut stream = steps.into_iter().peekable();
    let mut out = Vec::new();
    while let Some(mut s) = stream.next() {
        if let Some(up) = stream.peek() {
            let hold_ms = up.before_ms;
            let replacement = match (&s.action, &up.action) {
                (Action::KeyDown { key }, Action::KeyUp { key: k }) if key == k => {
                    Some(Action::Tap { key: *key, hold_ms })
                }
                (
                    Action::Button {
                        button,
                        position,
                        down: true,
                    },
                    Action::Button {
                        button: b,
                        position: p,
                        down: false,
                    },
                ) if button == b && position == p => Some(Action::Click {
                    position: p.clone(),
                    button: *b,
                    count: 1,
                    hold_ms,
                    interval_ms: 0,
                }),
                _ => None,
            };
            if let Some(action) = replacement {
                s.action = action;
                s.after_ms = up.after_ms;
                stream.next();
            }
        }
        out.push(s)
    }
    out
}
