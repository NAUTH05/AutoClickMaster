use super::{Target, button_vk, cursor, physical_down, physical_generation};
use crate::core::{
    action::*,
    engine::{Input, InputBackend},
};
use std::{collections::HashMap, mem::size_of};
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
pub struct WinInput {
    target: Target,
    default_target: Target,
    mouse: Backend,
    keyboard: Backend,
    order: Vec<Key>,
    keys: HashMap<Key, HWND>,
    buttons: HashMap<Button, (Position, HWND)>,
    restore: bool,
    original: (i32, i32),
    generation: u64,
    last_cursor: Option<(i32, i32)>,
    mouse_child: Option<HWND>,
    armed: bool,
    suspended: Vec<Input>,
    bound_targets: Vec<Target>,
}
// HWND is only used by the single worker. Win32 window messaging is cross-thread by design.
unsafe impl Send for WinInput {}
impl WinInput {
    pub fn bind(&mut self, targets: Vec<Target>) {
        self.bound_targets = targets;
    }
    pub fn new(
        target: Target,
        mouse: Backend,
        keyboard: Backend,
        restore: bool,
    ) -> AppResult<Self> {
        Ok(Self {
            default_target: target.clone(),
            target,
            mouse,
            keyboard,
            order: vec![],
            keys: HashMap::new(),
            buttons: HashMap::new(),
            restore,
            original: cursor()?,
            generation: physical_generation(),
            last_cursor: None,
            mouse_child: None,
            armed: false,
            suspended: Vec::new(),
            bound_targets: Vec::new(),
        })
    }
    fn move_to(&mut self, p: &Position) -> AppResult<(POINT, HWND)> {
        let (c, s) = self.target.point(p)?;
        if self.mouse == Backend::Foreground {
            if super::window_at(s.0, s.1) != self.target.handle {
                return Err(
                    "The click point is covered or off screen. Bring the target into view.".into(),
                );
            }
            if p.mode == Coordinates::Cursor {
                return Ok((POINT { x: c.0, y: c.1 }, self.target.hwnd()));
            }
            let left = unsafe { GetSystemMetrics(SM_XVIRTUALSCREEN) };
            let top = unsafe { GetSystemMetrics(SM_YVIRTUALSCREEN) };
            let w = unsafe { GetSystemMetrics(SM_CXVIRTUALSCREEN) };
            let h = unsafe { GetSystemMetrics(SM_CYVIRTUALSCREEN) };
            send_mouse(
                MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK,
                ((i64::from(s.0 - left) * 65535) / i64::from((w - 1).max(1))) as i32,
                ((i64::from(s.1 - top) * 65535) / i64::from((h - 1).max(1))) as i32,
                0,
            )?;
            self.last_cursor = Some(s);
            Ok((POINT { x: c.0, y: c.1 }, self.target.hwnd()))
        } else {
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
            let mut p = POINT { x: s.0, y: s.1 };
            if !unsafe { ScreenToClient(h, &mut p) }.as_bool() {
                return Err("Cannot convert child-window position".into());
            }
            Ok((p, h))
        }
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
    fn button(&mut self, b: Button, down: bool, p: &Position) -> AppResult<()> {
        if !down && !self.buttons.contains_key(&b) {
            return Ok(());
        }
        if self.mouse == Backend::Foreground {
            let vk = button_vk(b);
            if down && !self.buttons.contains_key(&b) && unsafe { GetAsyncKeyState(vk.into()) } < 0
            {
                return Err("Release the physical mouse button before clicking.".into());
            }
            if !down && physical_down(vk) {
                self.buttons.remove(&b);
                return Ok(());
            }
        }
        let (pt, h) = self.move_to(p)?;
        if self.mouse == Backend::Foreground {
            send_mouse(
                match (b, down) {
                    (Button::Left, true) => MOUSEEVENTF_LEFTDOWN,
                    (Button::Left, false) => MOUSEEVENTF_LEFTUP,
                    (Button::Right, true) => MOUSEEVENTF_RIGHTDOWN,
                    (Button::Right, false) => MOUSEEVENTF_RIGHTUP,
                    (Button::Middle, true) => MOUSEEVENTF_MIDDLEDOWN,
                    (Button::Middle, false) => MOUSEEVENTF_MIDDLEUP,
                },
                0,
                0,
                0,
            )?;
        }
        if down {
            self.buttons.insert(b, (p.clone(), h));
            self.mouse_child = Some(h);
        } else {
            self.buttons.remove(&b);
        }
        if self.mouse == Backend::Background {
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
            if delivery.is_err() {
                if down {
                    self.buttons.remove(&b);
                } else {
                    self.buttons.insert(b, (p.clone(), h));
                }
            }
            delivery?;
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
    fn select_target(&mut self, identity: Option<&TargetIdentity>) -> AppResult<()> {
        let wanted = identity
            .cloned()
            .unwrap_or_else(|| self.default_target.identity());
        if self.target.identity() == wanted {
            return Ok(());
        }
        if identity.is_none() {
            self.default_target.validate(false)?;
            self.release_all();
            self.target = self.default_target.clone();
            return self.validate();
        }
        if let Some(cached) = self
            .bound_targets
            .iter()
            .find(|t| t.identity() == wanted)
            .cloned()
        {
            cached.validate(false)?;
            self.release_all();
            self.target = cached;
            return self.validate();
        }
        let matches = super::targets()
            .into_iter()
            .filter(|t| t.identity() == wanted)
            .collect::<Vec<_>>();
        if matches.len() != 1 {
            return Err("Action target is closed or ambiguous; select and bind it again".into());
        }
        self.release_all();
        self.target = matches[0].clone();
        self.bound_targets.push(self.target.clone());
        self.validate()
    }
    fn validate(&mut self) -> AppResult<()> {
        self.target.validate(
            self.armed
                && (self.mouse == Backend::Foreground || self.keyboard == Backend::Foreground),
        )?;
        if self.mouse == Backend::Background || self.keyboard == Backend::Background {
            let r = unsafe {
                SendMessageTimeoutW(
                    self.target.hwnd(),
                    WM_NULL,
                    WPARAM(0),
                    LPARAM(0),
                    SMTO_ABORTIFHUNG | SMTO_BLOCK,
                    50,
                    None,
                )
            };
            if r.0 == 0 {
                return Err("Target is not responding; background delivery stopped".into());
            }
        }
        Ok(())
    }
    fn emit(&mut self, input: Input) -> AppResult<()> {
        self.armed = true;
        self.validate()?;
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
                    return Err(format!(
                        "Release {} before playing this action.",
                        key_name(k)
                    ));
                }
                if down || self.keyboard != Backend::Foreground || !physical_down(k.vk) {
                    self.key(k, down, h)?;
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
                let (pt, h) = self.move_to(&p)?;
                if self.mouse == Backend::Background {
                    self.post_mouse(h, WM_MOUSEMOVE, pt, 0)?;
                }
                Ok(())
            }
            Input::Button(b, down, p) => self.button(b, down, &p),
            Input::Scroll(p, v, horizontal) => {
                let (_, h) = self.move_to(&p)?;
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
                        )?;
                    } else {
                        let (_, s) = self.target.point(&p)?;
                        self.post_mouse(
                            h,
                            if horiz { WM_MOUSEHWHEEL } else { WM_MOUSEWHEEL },
                            POINT { x: s.0, y: s.1 },
                            (delta as u16 as usize) << 16,
                        )?;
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
            && cursor().ok() == self.last_cursor
            && self.last_cursor.is_some()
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
