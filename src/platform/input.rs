use super::{Target, button_vk, cursor, on_monitor, physical_down, physical_generation};
use crate::core::{
    action::*,
    engine::{BackendError, FocusStatus, Input, InputBackend, InputKind},
};
use std::{
    collections::HashMap,
    mem::size_of,
    thread,
    time::{Duration, Instant},
};
use windows::Win32::{
    Foundation::*,
    Graphics::Gdi::ScreenToClient,
    UI::{Input::KeyboardAndMouse::*, WindowsAndMessaging::*},
};

pub const INPUT_TAG: usize = 0x4155544f434c4943;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Compatibility {
    Untested,
    DeliveredUnverified,
    Verified,
    Unsupported,
    Failed,
}

/// Convert a physical virtual-desktop screen pixel `(x, y)` into Win32 `MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK`
/// normalized `[0..=65535]` coordinates with nearest-integer rounding so multi-monitor and negative-origin
/// desktops do not drift by 1 pixel.
pub fn normalize_virtual_desktop(
    x: i32,
    y: i32,
    left: i32,
    top: i32,
    width: i32,
    height: i32,
) -> (i32, i32) {
    let w = i64::from((width - 1).max(1));
    let h = i64::from((height - 1).max(1));
    let nx = ((i64::from(x - left) * 65535 + w / 2) / w).clamp(0, 65535) as i32;
    let ny = ((i64::from(y - top) * 65535 + h / 2) / h).clamp(0, 65535) as i32;
    (nx, ny)
}

pub fn within_tolerance(actual: (i32, i32), expected: (i32, i32), tolerance_px: i32) -> bool {
    let tol = tolerance_px.max(0);
    (actual.0 - expected.0).abs() <= tol && (actual.1 - expected.1).abs() <= tol
}

pub struct WinInput {
    target: Target,
    default_target: Target,
    mouse: Backend,
    keyboard: Backend,
    click: ClickConfig,
    order: Vec<Key>,
    keys: HashMap<Key, HWND>,
    buttons: HashMap<Button, (Position, HWND)>,
    restore: bool,
    original: (i32, i32),
    generation: u64,
    last_cursor: Option<(i32, i32)>,
    mouse_child: Option<HWND>,
    last_ping: Option<Instant>,
    suspended: Vec<Input>,
    bound_targets: Vec<Target>,
}

// HWND is only used by the single worker. Win32 window messaging is cross-thread by design.
unsafe impl Send for WinInput {}

impl WinInput {
    pub fn bind(&mut self, targets: Vec<Target>) {
        self.bound_targets = targets;
    }

    pub fn with_click_config(mut self, click: ClickConfig) -> Self {
        self.click = click;
        self
    }

    pub fn new(
        target: Target,
        mouse: Backend,
        keyboard: Backend,
        restore: bool,
    ) -> AppResult<Self> {
        let original = if restore || mouse == Backend::Foreground {
            cursor()?
        } else {
            cursor().unwrap_or((0, 0))
        };
        Ok(Self {
            default_target: target.clone(),
            target,
            mouse,
            keyboard,
            click: ClickConfig::default(),
            order: vec![],
            keys: HashMap::new(),
            buttons: HashMap::new(),
            restore,
            original,
            generation: physical_generation(),
            last_cursor: None,
            mouse_child: None,
            last_ping: None,
            suspended: Vec::new(),
            bound_targets: Vec::new(),
        })
    }

    fn requires_foreground(&self, kind: InputKind) -> bool {
        match kind {
            InputKind::Mouse => self.mouse == Backend::Foreground,
            InputKind::Keyboard => self.keyboard == Backend::Foreground,
            InputKind::Any => {
                self.mouse == Backend::Foreground && self.keyboard == Backend::Foreground
            }
        }
    }

    fn requires_background_ping(&self, kind: InputKind) -> bool {
        match kind {
            InputKind::Mouse => self.mouse == Backend::Background,
            InputKind::Keyboard => self.keyboard == Backend::Background,
            InputKind::Any => {
                self.mouse == Backend::Background && self.keyboard == Backend::Background
            }
        }
    }

    fn validate_target_state(&self, require_foreground: bool) -> Result<(), BackendError> {
        if let Err(e) = self.target.validate_identity() {
            return Err(BackendError::TargetUnavailable(e));
        }
        if self.target.is_minimized() {
            return Err(BackendError::TargetMinimized(
                "Target is minimized; restore it or enable minimized recovery.".into(),
            ));
        }
        if require_foreground && !self.target.is_foreground() {
            return Err(BackendError::FocusLost(
                "Target lost focus; foreground automation paused or stopped.".into(),
            ));
        }
        Ok(())
    }

    fn resolve_background_point(&self, p: &Position) -> Result<(POINT, HWND), BackendError> {
        let (c, s) = self
            .target
            .point(p)
            .map_err(BackendError::PositionBlocked)?;
        let mut h = self.mouse_child.unwrap_or(self.target.hwnd());
        if self.mouse_child.is_none() {
            let child = unsafe {
                ChildWindowFromPointEx(
                    h,
                    POINT { x: c.0, y: c.1 },
                    CWP_SKIPDISABLED | CWP_SKIPINVISIBLE | CWP_SKIPTRANSPARENT,
                )
            };
            if !child.0.is_null() {
                h = child;
            }
        }
        let mut pt = POINT { x: s.0, y: s.1 };
        if !unsafe { ScreenToClient(h, &mut pt) }.as_bool() {
            return Err(BackendError::PositionBlocked(
                "Cannot convert child-window position".into(),
            ));
        }
        Ok((pt, h))
    }

    /// Position the cursor for foreground mouse operations with bounded verification,
    /// zero unnecessary moves when already at destination, physical-input conflict detection,
    /// optional settling delay, and pre-click revalidation.
    fn position_foreground(
        &mut self,
        p: &Position,
        for_click: bool,
    ) -> Result<(POINT, (i32, i32), HWND), BackendError> {
        let (c, s) = self
            .target
            .point(p)
            .map_err(BackendError::PositionBlocked)?;
        if !on_monitor(s.0, s.1) {
            return Err(BackendError::PositionBlocked(
                "The click point is off screen. Move the target window onto a visible monitor."
                    .into(),
            ));
        }
        if super::window_at(s.0, s.1) != self.target.handle {
            return Err(BackendError::PositionBlocked(
                "The click point is covered by another window. Bring the target into view.".into(),
            ));
        }
        if p.mode == Coordinates::Cursor {
            return Ok((POINT { x: c.0, y: c.1 }, s, self.target.hwnd()));
        }

        let tol = self.click.position_tolerance_px;
        let already_there = cursor().is_ok_and(|cur| within_tolerance(cur, s, tol));
        let mut moved = false;

        if !already_there {
            let gen_before = physical_generation();
            let timeout = Duration::from_millis(self.click.position_timeout_ms);
            let max_attempts = self.click.max_reposition_attempts.max(1);
            let started = Instant::now();
            let mut positioned = false;

            for attempt in 1..=max_attempts {
                if !self.target.is_foreground() {
                    return Err(BackendError::FocusLost(
                        "Target lost focus while positioning cursor.".into(),
                    ));
                }
                if physical_generation() != gen_before {
                    return Err(BackendError::PhysicalConflict(
                        "Physical input detected while repositioning cursor.".into(),
                    ));
                }
                let left = unsafe { GetSystemMetrics(SM_XVIRTUALSCREEN) };
                let top = unsafe { GetSystemMetrics(SM_YVIRTUALSCREEN) };
                let w = unsafe { GetSystemMetrics(SM_CXVIRTUALSCREEN) };
                let h = unsafe { GetSystemMetrics(SM_CYVIRTUALSCREEN) };
                let (nx, ny) = normalize_virtual_desktop(s.0, s.1, left, top, w, h);
                send_mouse(
                    MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK,
                    nx,
                    ny,
                    0,
                )
                .map_err(BackendError::Fatal)?;
                moved = true;
                self.last_cursor = Some(s);

                // Bounded confirmation check (short non-busy sleeps up to remaining timeout).
                let attempt_deadline =
                    (Instant::now() + Duration::from_millis(25)).min(started + timeout);
                loop {
                    if let Ok(cur) = cursor()
                        && within_tolerance(cur, s, tol)
                    {
                        positioned = true;
                        break;
                    }
                    if physical_generation() != gen_before {
                        return Err(BackendError::PhysicalConflict(
                            "Physical input moved cursor during positioning.".into(),
                        ));
                    }
                    if !self.target.is_foreground() {
                        return Err(BackendError::FocusLost(
                            "Target lost focus before cursor reached destination.".into(),
                        ));
                    }
                    if Instant::now() >= attempt_deadline {
                        break;
                    }
                    thread::sleep(Duration::from_millis(1));
                }
                if positioned || started.elapsed() >= timeout {
                    break;
                }
                if self.click.debug_logging {
                    tracing::debug!(
                        attempt,
                        expected_x = s.0,
                        expected_y = s.1,
                        "retrying cursor positioning"
                    );
                }
            }

            if !positioned {
                let actual = cursor().ok();
                return Err(BackendError::PositionBlocked(format!(
                    "Cursor could not reach ({}, {}) within {} ms (actual: {:?}).",
                    s.0, s.1, self.click.position_timeout_ms, actual
                )));
            }
        }

        if for_click && moved && self.click.settle_delay_ms > 0 {
            let gen_settle = physical_generation();
            let settle_until = Instant::now() + Duration::from_millis(self.click.settle_delay_ms);
            while Instant::now() < settle_until {
                let rem = settle_until.saturating_duration_since(Instant::now());
                thread::sleep(rem.min(Duration::from_millis(4)));
                if !self.target.is_foreground() {
                    return Err(BackendError::FocusLost(
                        "Target lost focus during pre-click settle delay.".into(),
                    ));
                }
                if physical_generation() != gen_settle {
                    return Err(BackendError::PhysicalConflict(
                        "Physical input detected during pre-click settle delay.".into(),
                    ));
                }
            }
        }

        if for_click {
            // Final pre-button-down revalidation: target foreground, occlusion, and cursor placement.
            self.validate_target_state(true)?;
            if super::window_at(s.0, s.1) != self.target.handle {
                return Err(BackendError::PositionBlocked(
                    "Target point became covered before button-down.".into(),
                ));
            }
            if let Ok(cur) = cursor()
                && !within_tolerance(cur, s, tol)
            {
                return Err(BackendError::PhysicalConflict(format!(
                    "Cursor drifted to ({}, {}) before button-down (expected {}, {}).",
                    cur.0, cur.1, s.0, s.1
                )));
            }
        }

        if self.click.debug_logging {
            let actual = cursor().ok();
            tracing::debug!(
                moved,
                for_click,
                expected_x = s.0,
                expected_y = s.1,
                ?actual,
                "foreground pointer positioned"
            );
        }

        Ok((POINT { x: c.0, y: c.1 }, s, self.target.hwnd()))
    }

    fn post_mouse(&self, h: HWND, msg: u32, p: POINT, extra: usize) -> AppResult<()> {
        if h != self.target.hwnd() && !unsafe { IsChild(self.target.hwnd(), h) }.as_bool() {
            return Err("The target control closed. Select the window again.".into());
        }
        if p.x < i16::MIN as i32
            || p.x > i16::MAX as i32
            || p.y < i16::MIN as i32
            || p.y > i16::MAX as i32
        {
            return Err("Window message coordinates exceed signed 16-bit range".into());
        }
        let flags = self.buttons.keys().fold(0usize, |m, b| {
            m | match b {
                Button::Left => 1,
                Button::Right => 2,
                Button::Middle => 16,
            }
        }) | if self.keys.keys().any(|k| matches!(k.vk, 0x10 | 0xa0 | 0xa1)) {
            4
        } else {
            0
        } | if self.keys.keys().any(|k| matches!(k.vk, 0x11 | 0xa2 | 0xa3)) {
            8
        } else {
            0
        };
        post(
            h,
            msg,
            WPARAM(flags | extra),
            LPARAM(((p.x as u16 as u32) | ((p.y as u16 as u32) << 16)) as isize),
        )
    }

    fn key(&self, key: Key, down: bool, h: HWND) -> AppResult<()> {
        if self.keyboard == Backend::Foreground {
            let flags = if down {
                KEYBD_EVENT_FLAGS(0)
            } else {
                KEYEVENTF_KEYUP
            } | if key.extended {
                KEYEVENTF_EXTENDEDKEY
            } else {
                KEYBD_EVENT_FLAGS(0)
            } | if key.scan != 0 {
                KEYEVENTF_SCANCODE
            } else {
                KEYBD_EVENT_FLAGS(0)
            };
            let input = INPUT {
                r#type: INPUT_KEYBOARD,
                Anonymous: INPUT_0 {
                    ki: KEYBDINPUT {
                        wVk: VIRTUAL_KEY(if key.scan != 0 { 0 } else { key.vk }),
                        wScan: key.scan,
                        dwFlags: flags,
                        time: 0,
                        dwExtraInfo: INPUT_TAG,
                    },
                },
            };
            send(input)
        } else {
            let scan = if key.scan == 0 {
                (unsafe { MapVirtualKeyW(u32::from(key.vk), MAPVK_VK_TO_VSC) }) as u16
            } else {
                key.scan
            };
            let bits = 1u32
                | (u32::from(scan) << 16)
                | if key.extended { 1 << 24 } else { 0 }
                | if down { 0 } else { (1 << 30) | (1 << 31) };
            post(
                h,
                if down { WM_KEYDOWN } else { WM_KEYUP },
                WPARAM(key.vk as usize),
                LPARAM(bits as isize),
            )
        }
    }

    fn button(&mut self, b: Button, down: bool, p: &Position) -> Result<(), BackendError> {
        if !down && !self.buttons.contains_key(&b) {
            return Ok(());
        }
        if self.mouse == Backend::Foreground {
            let vk = button_vk(b);
            if down && !self.buttons.contains_key(&b) && unsafe { GetAsyncKeyState(vk.into()) } < 0
            {
                return Err(BackendError::PhysicalConflict(
                    "Release the physical mouse button before clicking.".into(),
                ));
            }
            if !down && physical_down(vk) {
                self.buttons.remove(&b);
                return Ok(());
            }
            if down {
                // Only position the cursor on button-down.
                let (_, screen, h) = self.position_foreground(p, true)?;
                let stored_pos = if p.mode == Coordinates::Cursor {
                    Position {
                        x: f64::from(screen.0),
                        y: f64::from(screen.1),
                        mode: Coordinates::Screen,
                    }
                } else {
                    p.clone()
                };
                send_mouse(
                    match b {
                        Button::Left => MOUSEEVENTF_LEFTDOWN,
                        Button::Right => MOUSEEVENTF_RIGHTDOWN,
                        Button::Middle => MOUSEEVENTF_MIDDLEDOWN,
                    },
                    0,
                    0,
                    0,
                )
                .map_err(BackendError::Fatal)?;
                self.buttons.insert(b, (stored_pos, h));
                self.mouse_child = Some(h);
            } else {
                // CRITICAL FIX: Never call move_to() on button-up in foreground mode!
                // Release the owned button directly at the current cursor position.
                send_mouse(
                    match b {
                        Button::Left => MOUSEEVENTF_LEFTUP,
                        Button::Right => MOUSEEVENTF_RIGHTUP,
                        Button::Middle => MOUSEEVENTF_MIDDLEUP,
                    },
                    0,
                    0,
                    0,
                )
                .map_err(BackendError::Fatal)?;
                self.buttons.remove(&b);
            }
            if self.buttons.is_empty() {
                self.mouse_child = None;
            }
            return Ok(());
        }

        // Background mouse path
        let (pt, h) = self.resolve_background_point(p)?;
        if down {
            self.buttons.insert(b, (p.clone(), h));
            self.mouse_child = Some(h);
        } else {
            self.buttons.remove(&b);
        }
        let delivery = self.post_mouse(
            h,
            match (b, down) {
                (Button::Left, true) => WM_LBUTTONDOWN,
                (Button::Left, false) => WM_LBUTTONUP,
                (Button::Right, true) => WM_RBUTTONDOWN,
                (Button::Right, false) => WM_RBUTTONUP,
                (Button::Middle, true) => WM_MBUTTONDOWN,
                (Button::Middle, false) => WM_MBUTTONUP,
            },
            pt,
            0,
        );
        if let Err(e) = delivery {
            if down {
                self.buttons.remove(&b);
            } else {
                self.buttons.insert(b, (p.clone(), h));
            }
            return Err(BackendError::Fatal(e));
        }
        if self.buttons.is_empty() {
            self.mouse_child = None;
        }
        Ok(())
    }
}

fn post(h: HWND, msg: u32, w: WPARAM, l: LPARAM) -> AppResult<()> {
    unsafe { PostMessageW(Some(h), msg, w, l) }
        .map_err(|e| format!("Window message delivery failed (UIPI/target): {e}"))
}
fn send(input: INPUT) -> AppResult<()> {
    if unsafe { SendInput(&[input], size_of::<INPUT>() as i32) } == 1 {
        Ok(())
    } else {
        Err("SendInput failed; Windows may block input to a higher-integrity target".into())
    }
}
fn send_mouse(flags: MOUSE_EVENT_FLAGS, dx: i32, dy: i32, data: u32) -> AppResult<()> {
    send(INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 {
            mi: MOUSEINPUT {
                dx,
                dy,
                mouseData: data,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: INPUT_TAG,
            },
        },
    })
}

impl InputBackend for WinInput {
    fn set_click_config(&mut self, config: ClickConfig) {
        self.click = config;
    }

    fn mouse_is_foreground(&self) -> bool {
        self.mouse == Backend::Foreground
    }

    fn physical_generation(&self) -> u64 {
        physical_generation()
    }

    fn focus_status(&self, kind: InputKind) -> FocusStatus {
        if self.target.validate_identity().is_err() {
            return FocusStatus::Unavailable;
        }
        if self.target.is_minimized() {
            return FocusStatus::Minimized;
        }
        let need_fg = match kind {
            InputKind::Mouse => self.mouse == Backend::Foreground,
            InputKind::Keyboard => self.keyboard == Backend::Foreground,
            InputKind::Any => {
                self.mouse == Backend::Foreground || self.keyboard == Backend::Foreground
            }
        };
        if !need_fg {
            return FocusStatus::NotRequired;
        }
        if self.target.is_foreground() {
            FocusStatus::Focused
        } else {
            FocusStatus::Unfocused
        }
    }

    fn requires_foreground_for(&self, kind: InputKind) -> bool {
        self.requires_foreground(kind)
    }

    fn foreground_window_id(&self) -> isize {
        super::FocusManager::foreground_root()
    }

    fn activate_target(
        &mut self,
        cfg: &FocusConfig,
        is_cancelled: &dyn Fn() -> bool,
    ) -> Result<bool, BackendError> {
        match super::FocusManager::activate_and_verify(&self.target, cfg, is_cancelled) {
            super::ActivationOutcome::AlreadyFocused
            | super::ActivationOutcome::Activated { .. } => Ok(true),
            super::ActivationOutcome::Cancelled => Ok(false),
            super::ActivationOutcome::MinimizedBlocked => Err(BackendError::TargetMinimized(
                "Target is minimized. Restore it or enable 'Restore minimized window'.".into(),
            )),
            super::ActivationOutcome::TargetUnavailable(e) => {
                Err(BackendError::TargetUnavailable(e))
            }
            super::ActivationOutcome::Denied {
                attempts,
                last_api_ok,
            } => Err(BackendError::ActivationDenied(format!(
                "Windows denied foreground activation after {attempts} attempt(s) (SetForegroundWindow={last_api_ok}). Focus the target window manually."
            ))),
        }
    }

    fn attempt_refocus(&mut self, restore_minimized: bool) -> Result<bool, BackendError> {
        let cfg = FocusConfig {
            restore_minimized,
            max_attempts: 1,
            cooldown_ms: 150,
            timeout_ms: 300,
            stabilize_ms: 0,
            ..FocusConfig::default()
        };
        match super::FocusManager::activate_and_verify(&self.target, &cfg, &|| false) {
            super::ActivationOutcome::AlreadyFocused
            | super::ActivationOutcome::Activated { .. } => Ok(true),
            super::ActivationOutcome::Denied { .. } | super::ActivationOutcome::Cancelled => {
                Ok(false)
            }
            super::ActivationOutcome::MinimizedBlocked => Err(BackendError::TargetMinimized(
                "Target is minimized; restore it or enable minimized recovery.".into(),
            )),
            super::ActivationOutcome::TargetUnavailable(e) => {
                Err(BackendError::TargetUnavailable(e))
            }
        }
    }

    fn select_target(&mut self, identity: Option<&TargetIdentity>) -> AppResult<()> {
        self.select_target_checked(identity)
            .map_err(BackendError::into_string)
    }

    fn select_target_checked(
        &mut self,
        identity: Option<&TargetIdentity>,
    ) -> Result<(), BackendError> {
        let wanted = identity
            .cloned()
            .unwrap_or_else(|| self.default_target.identity());
        if self.target.identity() == wanted {
            return Ok(());
        }
        if identity.is_none() {
            self.default_target
                .validate_identity()
                .map_err(BackendError::TargetUnavailable)?;
            self.release_all();
            self.target = self.default_target.clone();
            return self.validate_for(InputKind::Any);
        }
        if let Some(cached) = self
            .bound_targets
            .iter()
            .find(|t| t.identity() == wanted)
            .cloned()
        {
            cached
                .validate_identity()
                .map_err(BackendError::TargetUnavailable)?;
            self.release_all();
            self.target = cached;
            return self.validate_for(InputKind::Any);
        }
        let matches = super::targets()
            .into_iter()
            .filter(|t| t.identity() == wanted)
            .collect::<Vec<_>>();
        if matches.len() != 1 {
            return Err(BackendError::TargetUnavailable(
                "Action target is closed or ambiguous; select and bind it again".into(),
            ));
        }
        self.release_all();
        self.target = matches[0].clone();
        self.bound_targets.push(self.target.clone());
        self.validate_for(InputKind::Any)
    }

    fn validate_for(&mut self, kind: InputKind) -> Result<(), BackendError> {
        self.validate_target_state(self.requires_foreground(kind))?;
        if self.requires_background_ping(kind)
            && self
                .last_ping
                .is_none_or(|t| t.elapsed() >= Duration::from_millis(200))
        {
            let mut out = 0usize;
            let r = unsafe {
                SendMessageTimeoutW(
                    self.target.hwnd(),
                    WM_NULL,
                    WPARAM(0),
                    LPARAM(0),
                    SMTO_ABORTIFHUNG | SMTO_BLOCK,
                    250,
                    Some(&mut out),
                )
            };
            if r.0 == 0 {
                return Err(BackendError::Fatal(
                    "Target is not responding; background delivery stopped".into(),
                ));
            }
            self.last_ping = Some(Instant::now());
        }
        Ok(())
    }

    fn validate(&mut self) -> AppResult<()> {
        self.validate_for(InputKind::Any)
            .map_err(BackendError::into_string)
    }

    fn emit(&mut self, input: Input) -> AppResult<()> {
        self.emit_checked(input).map_err(BackendError::into_string)
    }

    fn emit_checked(&mut self, input: Input) -> Result<(), BackendError> {
        let kind = input.kind();
        self.validate_for(kind)?;
        match input {
            Input::Key(k, down) => {
                if !down && !self.keys.contains_key(&k) {
                    return Ok(());
                }
                let h = self.keys.get(&k).copied().unwrap_or(self.target.hwnd());
                if down
                    && self.keyboard == Backend::Foreground
                    && !self.keys.contains_key(&k)
                    && unsafe { GetAsyncKeyState(k.vk.into()) } < 0
                {
                    return Err(BackendError::PhysicalConflict(format!(
                        "Release {} before playing this action.",
                        key_name(k)
                    )));
                }
                if down || self.keyboard != Backend::Foreground || !physical_down(k.vk) {
                    self.key(k, down, h).map_err(BackendError::Fatal)?;
                }
                if down {
                    if self.keys.insert(k, h).is_none() {
                        self.order.push(k);
                    }
                } else {
                    self.keys.remove(&k);
                    self.order.retain(|held| held != &k);
                }
                Ok(())
            }
            Input::Move(p) => {
                if self.mouse == Backend::Foreground {
                    let _ = self.position_foreground(&p, false)?;
                } else {
                    let (pt, h) = self.resolve_background_point(&p)?;
                    self.post_mouse(h, WM_MOUSEMOVE, pt, 0)
                        .map_err(BackendError::Fatal)?;
                }
                Ok(())
            }
            Input::Button(b, down, p) => self.button(b, down, &p),
            Input::Scroll(p, v, horizontal) => {
                let h = if self.mouse == Backend::Foreground {
                    self.position_foreground(&p, false)?.2
                } else {
                    self.resolve_background_point(&p)?.1
                };
                for (delta, horiz) in [(v, false), (horizontal, true)] {
                    if delta == 0 {
                        continue;
                    }
                    if self.mouse == Backend::Foreground {
                        send_mouse(
                            if horiz {
                                MOUSEEVENTF_HWHEEL
                            } else {
                                MOUSEEVENTF_WHEEL
                            },
                            0,
                            0,
                            delta as u32,
                        )
                        .map_err(BackendError::Fatal)?;
                    } else {
                        let (_, s) = self
                            .target
                            .point(&p)
                            .map_err(BackendError::PositionBlocked)?;
                        self.post_mouse(
                            h,
                            if horiz { WM_MOUSEHWHEEL } else { WM_MOUSEWHEEL },
                            POINT { x: s.0, y: s.1 },
                            (delta as u16 as usize) << 16,
                        )
                        .map_err(BackendError::Fatal)?;
                    }
                }
                Ok(())
            }
        }
    }

    fn release_all(&mut self) {
        self.suspended.clear();
        let mut keys = std::mem::take(&mut self.keys);
        for k in std::mem::take(&mut self.order).into_iter().rev() {
            let Some(h) = keys.remove(&k) else { continue };
            if self.keyboard == Backend::Foreground && physical_down(k.vk) {
                continue;
            }
            if self.keyboard == Backend::Foreground || self.target.validate_identity().is_ok() {
                let _ = self.key(k, false, h);
            }
        }
        let buttons = std::mem::take(&mut self.buttons);
        for (b, (p, h)) in buttons {
            if self.mouse == Backend::Foreground {
                if physical_down(button_vk(b)) {
                    continue;
                }
                let _ = send_mouse(
                    match b {
                        Button::Left => MOUSEEVENTF_LEFTUP,
                        Button::Right => MOUSEEVENTF_RIGHTUP,
                        Button::Middle => MOUSEEVENTF_MIDDLEUP,
                    },
                    0,
                    0,
                    0,
                );
            } else if self.target.validate_identity().is_ok() {
                let mut c = POINT::default();
                if let Ok((_, screen)) = self.target.point(&p) {
                    c = POINT {
                        x: screen.0,
                        y: screen.1,
                    };
                    if !unsafe { ScreenToClient(h, &mut c) }.as_bool() {
                        c = POINT::default();
                    }
                }
                let _ = self.post_mouse(
                    h,
                    match b {
                        Button::Left => WM_LBUTTONUP,
                        Button::Right => WM_RBUTTONUP,
                        Button::Middle => WM_MBUTTONUP,
                    },
                    c,
                    0,
                );
            }
        }
        self.mouse_child = None;
        if self.restore
            && physical_generation() == self.generation
            && let Some(last) = self.last_cursor
            && cursor()
                .is_ok_and(|cur| within_tolerance(cur, last, self.click.position_tolerance_px))
        {
            unsafe {
                let _ = SetCursorPos(self.original.0, self.original.1);
            }
        }
        self.last_cursor = None;
    }

    fn pause(&mut self) {
        let mut held = self
            .order
            .iter()
            .map(|k| Input::Key(*k, true))
            .collect::<Vec<_>>();
        held.extend(
            self.buttons
                .iter()
                .map(|(b, (p, _))| Input::Button(*b, true, p.clone())),
        );
        self.release_all();
        self.suspended = held;
    }

    fn resume(&mut self) -> AppResult<()> {
        self.validate()?;
        for input in std::mem::take(&mut self.suspended) {
            self.emit(input)?;
        }
        Ok(())
    }
}

impl Drop for WinInput {
    fn drop(&mut self) {
        self.release_all();
    }
}
