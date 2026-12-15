use serde::{Deserialize, Serialize};
use std::time::{SystemTime, UNIX_EPOCH};

pub type AppResult<T> = Result<T, String>;
pub fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}
pub fn id() -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(1);
    format!(
        "{}-{}",
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    )
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum Backend {
    Foreground,
    #[default]
    Background,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum Coordinates {
    #[default]
    Screen,
    Client,
    Normalized,
    Cursor,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
pub enum Button {
    #[default]
    Left,
    Right,
    Middle,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct Position {
    pub x: f64,
    pub y: f64,
    pub mode: Coordinates,
}
impl Position {
    pub fn client(&self, origin: (i32, i32), size: (i32, i32)) -> AppResult<(i32, i32)> {
        if !self.x.is_finite() || !self.y.is_finite() || size.0 <= 0 || size.1 <= 0 {
            return Err("Invalid position or empty client area".into());
        }
        let (x, y) = match self.mode {
            Coordinates::Cursor => return Err("Resolve live cursor before mapping".into()),
            Coordinates::Screen => (self.x - f64::from(origin.0), self.y - f64::from(origin.1)),
            Coordinates::Client => (self.x, self.y),
            Coordinates::Normalized => (
                self.x * f64::from(size.0 - 1),
                self.y * f64::from(size.1 - 1),
            ),
        };
        if x < 0.0 || y < 0.0 || x.round() >= f64::from(size.0) || y.round() >= f64::from(size.1) {
            return Err("Point is outside the selected target client area".into());
        }
        Ok((x.round() as i32, y.round() as i32))
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Key {
    pub vk: u16,
    pub scan: u16,
    pub extended: bool,
}
impl Key {
    pub fn vk(vk: u16) -> Self {
        Self {
            vk,
            scan: 0,
            extended: false,
        }
    }
}
pub fn parse_key(text: &str) -> AppResult<Key> {
    let t = text.trim().to_uppercase();
    let vk = match t.as_str() {
        "LCTRL" => 0xa2,
        "RCTRL" => 0xa3,
        "LSHIFT" => 0xa0,
        "RSHIFT" => 0xa1,
        "LALT" => 0xa4,
        "RALT" => 0xa5,
        "CAPSLOCK" => 0x14,
        "SPACE" => 0x20,
        "ENTER" => 0x0d,
        "TAB" => 9,
        "ESC" | "ESCAPE" => 0x1b,
        "SHIFT" => 0x10,
        "CTRL" | "CONTROL" => 0x11,
        "ALT" => 0x12,
        "LEFT" => 0x25,
        "UP" => 0x26,
        "RIGHT" => 0x27,
        "DOWN" => 0x28,
        "BACKSPACE" => 8,
        "DELETE" => 0x2e,
        "HOME" => 0x24,
        "END" => 0x23,
        "INSERT" => 0x2d,
        "PAGEUP" => 0x21,
        "PAGEDOWN" => 0x22,
        _ if t.len() == 1 && t.as_bytes()[0].is_ascii_alphanumeric() => u16::from(t.as_bytes()[0]),
        _ if t.starts_with('F') => t[1..]
            .parse::<u16>()
            .ok()
            .filter(|n| (1..=24).contains(n))
            .map(|n| 0x6f + n)
            .ok_or("Use F1 through F24")?,
        _ if t.starts_with("0X") => {
            u16::from_str_radix(&t[2..], 16).map_err(|_| "Invalid hexadecimal virtual key")?
        }
        _ => return Err("Key: A–Z, 0–9, F1–F24, SPACE, CTRL, SHIFT, ALT, arrows, or 0xVK".into()),
    };
    if vk == 0 || vk > 254 {
        return Err("Virtual key is out of range".into());
    }
    Ok(Key {
        vk,
        scan: 0,
        extended: matches!(vk, 0x21..=0x28 | 0x2d | 0x2e | 0xa3 | 0xa5),
    })
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum Action {
    KeyDown {
        key: Key,
    },
    KeyUp {
        key: Key,
    },
    Tap {
        key: Key,
        hold_ms: u64,
    },
    Combo {
        keys: Vec<Key>,
        hold_ms: u64,
    },
    Move {
        position: Position,
    },
    Button {
        button: Button,
        down: bool,
        position: Position,
    },
    Click {
        position: Position,
        button: Button,
        count: u32,
        hold_ms: u64,
        interval_ms: u64,
    },
    Scroll {
        position: Position,
        vertical: i32,
        horizontal: i32,
    },
    Wait {
        ms: u64,
    },
    Repeat {
        count: u32,
        interval_ms: u64,
        actions: Vec<Step>,
    },
    Stop,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Step {
    pub id: String,
    pub name: String,
    pub enabled: bool,
    pub before_ms: u64,
    pub after_ms: u64,
    #[serde(default)]
    pub target: Option<TargetIdentity>,
    pub action: Action,
}
impl Step {
    pub fn new(name: impl Into<String>, action: Action) -> Self {
        Self {
            id: id(),
            name: name.into(),
            enabled: true,
            before_ms: 0,
            after_ms: 0,
            target: None,
            action,
        }
    }
    pub fn summary(&self) -> String {
        format!(
            "{}{}  ·  {:?}",
            if self.enabled { "" } else { "[off] " },
            self.name,
            self.action
        )
    }
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct TargetIdentity {
    pub process: String,
    pub title: String,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum FocusPolicy {
    #[default]
    StopOnFocusLoss,
    PauseUntilFocused,
    AutoRefocus,
}

fn default_true() -> bool {
    true
}
fn default_stabilize_ms() -> u64 {
    120
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct FocusConfig {
    /// Automatically activate the selected target window when starting or resuming foreground playback.
    #[serde(default = "default_true")]
    pub auto_focus_on_start: bool,
    pub policy: FocusPolicy,
    /// Stabilization wait (ms) after the target receives foreground focus before dispatching input.
    #[serde(default = "default_stabilize_ms")]
    pub stabilize_ms: u64,
    pub timeout_ms: u64,
    pub max_attempts: u32,
    pub cooldown_ms: u64,
    pub resume_on_recover: bool,
    pub restore_minimized: bool,
    pub pause_on_user_switch: bool,
}
impl Default for FocusConfig {
    fn default() -> Self {
        Self {
            auto_focus_on_start: true,
            policy: FocusPolicy::StopOnFocusLoss,
            stabilize_ms: default_stabilize_ms(),
            timeout_ms: 10_000,
            max_attempts: 3,
            cooldown_ms: 350,
            resume_on_recover: true,
            restore_minimized: false,
            pause_on_user_switch: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ClickConfig {
    pub position_tolerance_px: i32,
    pub settle_delay_ms: u64,
    pub min_hold_ms: u64,
    pub position_timeout_ms: u64,
    pub max_reposition_attempts: u32,
    pub debug_logging: bool,
}
impl Default for ClickConfig {
    fn default() -> Self {
        Self {
            position_tolerance_px: 1,
            settle_delay_ms: 8,
            min_hold_ms: 20,
            position_timeout_ms: 150,
            max_reposition_attempts: 3,
            debug_logging: false,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TimingPreset {
    Fast,
    Balanced,
    Reliable,
}
impl TimingPreset {
    pub fn click_config(self) -> ClickConfig {
        match self {
            Self::Fast => ClickConfig {
                position_tolerance_px: 2,
                settle_delay_ms: 2,
                min_hold_ms: 12,
                position_timeout_ms: 80,
                max_reposition_attempts: 2,
                debug_logging: false,
            },
            Self::Balanced => ClickConfig::default(),
            Self::Reliable => ClickConfig {
                position_tolerance_px: 1,
                settle_delay_ms: 18,
                min_hold_ms: 35,
                position_timeout_ms: 250,
                max_reposition_attempts: 4,
                debug_logging: false,
            },
        }
    }
    pub fn default_hold_ms(self) -> u64 {
        match self {
            Self::Fast => 15,
            Self::Balanced => 30,
            Self::Reliable => 45,
        }
    }
    pub fn default_interval_ms(self) -> u64 {
        match self {
            Self::Fast => 25,
            Self::Balanced => 80,
            Self::Reliable => 150,
        }
    }
    pub fn default_loop_delay_ms(self) -> u64 {
        match self {
            Self::Fast => 25,
            Self::Balanced => 100,
            Self::Reliable => 200,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Playback {
    pub speed: f64,
    pub repeats: u32,
    pub loop_delay_ms: u64,
    pub countdown_ms: u64,
    pub min_interval_ms: u64,
    pub max_actions_per_second: u32,
    pub restore_cursor: bool,
    pub pause_on_input: bool,
    #[serde(default)]
    pub focus: FocusConfig,
    #[serde(default)]
    pub click: ClickConfig,
}
impl Default for Playback {
    fn default() -> Self {
        Self {
            speed: 1.0,
            repeats: 1,
            loop_delay_ms: 250,
            countdown_ms: 3000,
            min_interval_ms: 5,
            max_actions_per_second: 200,
            restore_cursor: false,
            pause_on_input: false,
            focus: FocusConfig::default(),
            click: ClickConfig::default(),
        }
    }
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Profile {
    pub version: u32,
    pub id: String,
    pub name: String,
    pub description: String,
    pub created: u64,
    pub modified: u64,
    pub target: TargetIdentity,
    pub mouse_backend: Backend,
    pub keyboard_backend: Backend,
    pub playback: Playback,
    #[serde(default)]
    pub single: Option<Step>,
    #[serde(default)]
    pub favorite: bool,
    pub points: Vec<Step>,
    pub actions: Vec<Step>,
    pub recording: Vec<Step>,
    pub source: usize,
    #[serde(default = "default_hotkeys")]
    pub hotkeys: Vec<String>,
}
pub fn default_hotkeys() -> Vec<String> {
    ["F5", "F6", "F7", "F8", "F9", "CTRL+SHIFT+ESC", "SHIFT+F5"]
        .map(str::to_string)
        .to_vec()
}
impl Default for Profile {
    fn default() -> Self {
        Self {
            version: 1,
            id: id(),
            name: "Untitled profile".into(),
            description: String::new(),
            created: now(),
            modified: now(),
            target: TargetIdentity::default(),
            mouse_backend: Backend::Foreground,
            keyboard_backend: Backend::Foreground,
            playback: Playback::default(),
            single: None,
            favorite: false,
            points: vec![],
            actions: vec![],
            recording: vec![],
            source: 0,
            hotkeys: default_hotkeys(),
        }
    }
}
impl Profile {
    pub fn steps(&self) -> &[Step] {
        match self.source {
            1 => &self.actions,
            2 => &self.recording,
            3 => self.single.as_slice(),
            _ => &self.points,
        }
    }
    pub fn validate(&self, forbidden: &[u16]) -> AppResult<()> {
        if self.version != 1 {
            return Err(format!(
                "Unsupported profile schema {}; expected 1",
                self.version
            ));
        }
        if self.name.is_empty()
            || self.name.len() > 256
            || self.description.len() > 16384
            || self.source > 3
            || !(6..=7).contains(&self.hotkeys.len())
            || self.hotkeys.iter().any(|k| k.len() > 128)
        {
            return Err("Invalid profile metadata".into());
        }
        let p = &self.playback;
        if !p.speed.is_finite()
            || !(0.05..=20.0).contains(&p.speed)
            || p.repeats > 1_000_000
            || p.countdown_ms > 3_600_000
            || p.loop_delay_ms > 86_400_000
            || !(1..=1000).contains(&p.max_actions_per_second)
            || !(1..=60_000).contains(&p.min_interval_ms)
            || p.focus.stabilize_ms > 5_000
            || !(500..=300_000).contains(&p.focus.timeout_ms)
            || !(1..=20).contains(&p.focus.max_attempts)
            || !(50..=10_000).contains(&p.focus.cooldown_ms)
            || !(0..=16).contains(&p.click.position_tolerance_px)
            || p.click.settle_delay_ms > 500
            || p.click.min_hold_ms > 500
            || !(10..=5_000).contains(&p.click.position_timeout_ms)
            || !(1..=10).contains(&p.click.max_reposition_attempts)
        {
            return Err("Invalid playback settings".into());
        }
        let mut total = 0;
        for steps in [
            self.points.as_slice(),
            &self.actions,
            &self.recording,
            self.single.as_slice(),
        ] {
            validate_steps(steps, 0, &mut total, forbidden)?;
        }
        Ok(())
    }
}
pub fn validate_steps(
    steps: &[Step],
    depth: usize,
    total: &mut usize,
    forbidden: &[u16],
) -> AppResult<()> {
    if depth > 8 {
        return Err("Repeat nesting is limited to 8 levels".into());
    }
    for s in steps {
        *total += 1;
        if *total > 100_000 {
            return Err("Profile exceeds 100,000 actions".into());
        }
        if s.before_ms > 86_400_000 || s.after_ms > 86_400_000 || s.name.len() > 256 {
            return Err("Action metadata or delay exceeds limit".into());
        }
        let key = |k: &Key| -> AppResult<()> {
            if k.vk == 0 || k.vk > 254 || forbidden.contains(&k.vk) {
                Err("Action uses an invalid key or an application control hotkey".into())
            } else {
                Ok(())
            }
        };
        let pos = |p: &Position| -> AppResult<()> {
            if !p.x.is_finite()
                || !p.y.is_finite()
                || p.x.abs() > 1_000_000.0
                || p.y.abs() > 1_000_000.0
                || (p.mode == Coordinates::Normalized
                    && (!(0.0..=1.0).contains(&p.x) || !(0.0..=1.0).contains(&p.y)))
            {
                Err("Invalid coordinates".into())
            } else {
                Ok(())
            }
        };
        match &s.action {
            Action::KeyDown { key: k } | Action::KeyUp { key: k } => key(k)?,
            Action::Tap { key: k, hold_ms } => {
                key(k)?;
                duration(*hold_ms)?;
            }
            Action::Combo { keys, hold_ms } => {
                if keys.is_empty() || keys.len() > 16 {
                    return Err("Combination needs 1–16 keys".into());
                }
                for k in keys {
                    key(k)?;
                }
                duration(*hold_ms)?;
            }
            Action::Move { position } | Action::Button { position, .. } => pos(position)?,
            Action::Scroll {
                position,
                vertical,
                horizontal,
            } => {
                pos(position)?;
                if vertical.unsigned_abs() > 32767 || horizontal.unsigned_abs() > 32767 {
                    return Err("Scroll delta out of range".into());
                }
            }
            Action::Click {
                position,
                count,
                hold_ms,
                interval_ms,
                ..
            } => {
                pos(position)?;
                if !(1..=100_000).contains(count) {
                    return Err("Click count must be 1–100,000".into());
                }
                duration(*hold_ms)?;
                duration(*interval_ms)?;
            }
            Action::Wait { ms } => duration(*ms)?,
            Action::Repeat {
                count,
                interval_ms,
                actions,
            } => {
                if !(1..=1_000_000).contains(count) || actions.is_empty() {
                    return Err("Repeat needs actions and a count of 1–1,000,000".into());
                }
                duration(*interval_ms)?;
                validate_steps(actions, depth + 1, total, forbidden)?;
            }
            Action::Stop => {}
        }
    }
    Ok(())
}
fn duration(ms: u64) -> AppResult<()> {
    if ms > 86_400_000 {
        Err("Duration exceeds 24 hours".into())
    } else {
        Ok(())
    }
}

pub fn key_name(key: Key) -> String {
    match key.vk {
        0x30..=0x39 | 0x41..=0x5a => (key.vk as u8 as char).to_string(),
        0x70..=0x87 => format!("F{}", key.vk - 0x6f),
        vk => [
            "Space",
            "Enter",
            "Tab",
            "Esc",
            "Shift",
            "Ctrl",
            "Alt",
            "Left",
            "Up",
            "Right",
            "Down",
            "Backspace",
            "Delete",
            "Home",
            "End",
            "Insert",
            "PageUp",
            "PageDown",
            "LCtrl",
            "RCtrl",
            "LShift",
            "RShift",
            "LAlt",
            "RAlt",
            "CapsLock",
        ]
        .into_iter()
        .find(|s| parse_key(s).is_ok_and(|k| k.vk == vk))
        .map(str::to_owned)
        .unwrap_or_else(|| format!("0x{vk:X}")),
    }
}
impl Profile {
    pub fn fresh() -> Self {
        let mut p = Self {
            source: 3,
            single: Some(default_click(Coordinates::Cursor)),
            ..Self::default()
        };
        p.playback.loop_delay_ms = 100;
        p
    }
    pub fn prepare(&mut self) {
        if self.hotkeys.len() == 6 {
            let used: Vec<_> = self
                .hotkeys
                .iter()
                .filter_map(|s| crate::platform::parse_hotkey(s).ok())
                .collect();
            for n in (5..=11).chain(1..5) {
                let k = format!("SHIFT+F{n}");
                if !used.contains(&crate::platform::parse_hotkey(&k).unwrap()) {
                    self.hotkeys.push(k);
                    break;
                }
            }
        }
        let mut seen = std::collections::HashSet::new();
        fn unique(steps: &mut [Step], seen: &mut std::collections::HashSet<String>) {
            for s in steps {
                if s.id.is_empty() || !seen.insert(s.id.clone()) {
                    s.id = id();
                    seen.insert(s.id.clone());
                }
                if let Action::Repeat { actions, .. } = &mut s.action {
                    unique(actions, seen);
                }
            }
        }
        for steps in [&mut self.points, &mut self.actions, &mut self.recording] {
            unique(steps, &mut seen);
        }
        unique(self.single.as_mut_slice(), &mut seen);
    }
}
pub fn default_click(mode: Coordinates) -> Step {
    Step::new(
        "Click",
        Action::Click {
            position: Position { x: 0., y: 0., mode },
            button: Button::Left,
            count: 1,
            hold_ms: 30,
            interval_ms: 100,
        },
    )
}

/// Estimated single-cycle duration in milliseconds (never presented as measured execution time).
pub fn estimate_sequence_ms(steps: &[Step], playback: &Playback) -> u64 {
    fn step_ms(s: &Step, click: &ClickConfig) -> u64 {
        let body = match &s.action {
            Action::Tap { hold_ms, .. } | Action::Combo { hold_ms, .. } => *hold_ms,
            Action::Click {
                count,
                hold_ms,
                interval_ms,
                ..
            } => {
                let eff_hold = (*hold_ms).max(click.min_hold_ms);
                let per_click = click.settle_delay_ms.saturating_add(eff_hold);
                u64::from(*count)
                    .saturating_mul(per_click)
                    .saturating_add(u64::from(count.saturating_sub(1)).saturating_mul(*interval_ms))
            }
            Action::Wait { ms } => *ms,
            Action::Repeat {
                count,
                interval_ms,
                actions,
            } => {
                let inner: u64 = actions
                    .iter()
                    .filter(|a| a.enabled)
                    .map(|a| step_ms(a, click))
                    .fold(0u64, u64::saturating_add);
                u64::from(*count)
                    .saturating_mul(inner)
                    .saturating_add(u64::from(count.saturating_sub(1)).saturating_mul(*interval_ms))
            }
            _ => 0,
        };
        s.before_ms.saturating_add(body).saturating_add(s.after_ms)
    }
    let raw: u64 = steps
        .iter()
        .filter(|s| s.enabled)
        .map(|s| step_ms(s, &playback.click))
        .fold(0u64, u64::saturating_add);
    let speed = playback.speed.clamp(0.05, 20.0);
    (raw as f64 / speed).round() as u64
}
