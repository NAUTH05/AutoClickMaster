use super::{INPUT_TAG, Target, cursor, wide};
use crate::core::{
    action::*,
    engine::{Engine, Input},
    recorder::*,
};
use std::{
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering},
        mpsc::{self, Receiver, SyncSender},
    },
    thread::{self, JoinHandle},
    time::Instant,
};
use windows::{
    Win32::{
        Foundation::*,
        Graphics::Gdi::*,
        System::{LibraryLoader::GetModuleHandleW, Threading::GetCurrentThreadId},
        UI::{Input::KeyboardAndMouse::*, Shell::*, WindowsAndMessaging::*},
    },
    core::{PCWSTR, w},
};
const RELOAD: u32 = WM_APP + 1;
const PICK: u32 = WM_APP + 2;
const TRAY: u32 = WM_APP + 3;
static SHARED: OnceLock<Arc<HookShared>> = OnceLock::new();
static PHYSICAL: AtomicU64 = AtomicU64::new(0);
// A physical press that overlaps playback keeps ownership until its real release.
static HELD: [AtomicBool; 256] = [const { AtomicBool::new(false) }; 256];
pub fn physical_down(vk: u16) -> bool {
    let held = |n: u16| {
        HELD.get(n as usize)
            .is_some_and(|v| v.load(Ordering::Acquire))
    };
    held(vk)
        || match vk {
            0x10 => held(0xa0) || held(0xa1),
            0x11 => held(0xa2) || held(0xa3),
            0x12 => held(0xa4) || held(0xa5),
            _ => false,
        }
}
pub fn button_vk(b: Button) -> u16 {
    match b {
        Button::Left => 1,
        Button::Right => 2,
        Button::Middle => 4,
    }
}
fn reserved_keys(keys: &[String]) -> Vec<u16> {
    keys.iter()
        .filter_map(|x| parse_hotkey(x).ok().map(|(_, vk)| vk))
        .collect()
}
pub fn physical_generation() -> u64 {
    PHYSICAL.load(Ordering::Relaxed)
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CaptureIntent {
    AddSinglePoint,
    AddMultiplePoints,
    ReplaceSelectedPoint,
    PickTargetWindow,
    PreviewPoints,
    EditPoints,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EditorPoint {
    pub id: Option<String>,
    pub name: String,
    pub screen: (i32, i32),
}

#[derive(Debug, Clone)]
pub struct CaptureConfig {
    pub intent: CaptureIntent,
    pub label: String,
    pub target_rect: Option<(i32, i32, i32, i32)>,
    pub selected: Option<usize>,
    pub points: Vec<EditorPoint>,
}

#[derive(Debug, Clone)]
pub enum HostEvent {
    Command(usize),
    Captured(i32, i32),
    SingleCaptured {
        intent: CaptureIntent,
        x: i32,
        y: i32,
    },
    PointsCommitted {
        intent: CaptureIntent,
        points: Vec<EditorPoint>,
    },
    KeyCaptured(Key, String),
    PickEnded,
    WindowPicked(isize),
    Warning(String),
    Restore,
    Exit,
}
pub struct RecordingSession {
    pub recorder: Recorder,
    pub target: Option<Target>,
}
#[derive(Default)]
struct PickerState {
    intent: Option<CaptureIntent>,
    label: String,
    target_rect: Option<(i32, i32, i32, i32)>,
    points: Vec<EditorPoint>,
    selected: Option<usize>,
    dragging: Option<usize>,
    undo: Vec<Vec<EditorPoint>>,
    error: String,
    confirm_clear: bool,
    committed: bool,
}
struct HookShared {
    engine: Arc<Engine>,
    sender: SyncSender<HostEvent>,
    hotkeys: Mutex<Vec<String>>,
    reserved: Mutex<Vec<u16>>,
    pub recording: Mutex<Option<RecordingSession>>,
    pause_input: AtomicBool,
    capture_key: AtomicBool,
    pub wake: Box<dyn Fn() + Send + Sync>,
    profile: Mutex<String>,
    picker: Mutex<PickerState>,
    tray: AtomicBool,
    thread: AtomicU32,
}
pub struct HookHost {
    shared: Arc<HookShared>,
    pub events: Receiver<HostEvent>,
    worker: Option<JoinHandle<()>>,
}
impl HookHost {
    pub fn start(
        engine: Arc<Engine>,
        hotkeys: Vec<String>,
        wake: impl Fn() + Send + Sync + 'static,
    ) -> AppResult<Self> {
        let (tx, rx) = mpsc::sync_channel(256);
        let shared = Arc::new(HookShared {
            engine,
            wake: Box::new(wake),
            profile: Mutex::default(),
            picker: Mutex::default(),
            tray: AtomicBool::new(false),
            sender: tx,
            reserved: Mutex::new(reserved_keys(&hotkeys)),
            hotkeys: Mutex::new(hotkeys),
            recording: Mutex::new(None),
            pause_input: AtomicBool::new(false),
            capture_key: AtomicBool::new(false),
            thread: AtomicU32::new(0),
        });
        SHARED
            .set(shared.clone())
            .map_err(|_| "Only one hook host may run")?;
        let s = shared.clone();
        let (ready, wait) = mpsc::sync_channel(1);
        let worker = thread::spawn(move || unsafe { host_loop(s, ready) });
        wait.recv().map_err(|e| e.to_string())??;
        Ok(Self {
            shared,
            events: rx,
            worker: Some(worker),
        })
    }
    pub fn update_hotkeys(&self, keys: Vec<String>) -> AppResult<()> {
        for key in &keys {
            parse_hotkey(key)?;
        }
        *self.shared.reserved.lock().unwrap() = reserved_keys(&keys);
        *self.shared.hotkeys.lock().unwrap() = keys;
        unsafe {
            PostThreadMessageW(
                self.shared.thread.load(Ordering::Acquire),
                RELOAD,
                WPARAM(0),
                LPARAM(0),
            )
        }
        .map_err(|e| e.to_string())
    }
    pub fn forbidden(&self) -> Vec<u16> {
        self.shared
            .hotkeys
            .lock()
            .unwrap()
            .iter()
            .filter_map(|s| parse_hotkey(s).ok().map(|(_, k)| k))
            .collect()
    }
    pub fn record(&self, options: RecordOptions, target: Option<Target>) -> AppResult<()> {
        if options.scope == RecordScope::Target && target.is_none() {
            return Err("Select a target or explicitly choose Global recording".into());
        }
        self.shared.engine.recording(true)?;
        *self.shared.recording.lock().unwrap() = Some(RecordingSession {
            recorder: Recorder::new(options),
            target,
        });
        Ok(())
    }
    pub fn stop_record(&self) -> Option<Recorder> {
        let r = self
            .shared
            .recording
            .lock()
            .unwrap()
            .take()
            .map(|s| s.recorder);
        let _ = self.shared.engine.recording(false);
        r
    }
    pub fn record_info(&self) -> Option<(usize, u64, bool)> {
        self.shared.recording.lock().unwrap().as_ref().map(|s| {
            (
                s.recorder.steps.len(),
                s.recorder.elapsed(),
                s.recorder.overflow,
            )
        })
    }
    pub fn pause_on_input(&self, on: bool) {
        self.shared.pause_input.store(on, Ordering::Relaxed);
    }
    pub fn capture_key(&self) {
        self.shared.capture_key.store(true, Ordering::Relaxed);
    }
    pub fn cancel_capture(&self) {
        self.shared.capture_key.store(false, Ordering::Release)
    }
    pub fn tray_available(&self) -> bool {
        self.shared.tray.load(Ordering::Acquire)
    }
    pub fn profile(&self, name: &str) {
        self.shared
            .profile
            .lock()
            .unwrap()
            .clone_from(&name.to_owned())
    }
    pub fn pause_recording(&self) -> bool {
        if let Some(session) = self.shared.recording.lock().unwrap().as_mut() {
            session.recorder.toggle_pause(Instant::now());
            return session.recorder.paused();
        }
        false
    }
    pub fn start_capture(&self, cfg: CaptureConfig) {
        *self.shared.picker.lock().unwrap() = PickerState {
            intent: Some(cfg.intent),
            label: cfg.label,
            target_rect: cfg.target_rect,
            points: cfg.points,
            selected: cfg.selected,
            dragging: None,
            undo: Vec::new(),
            error: String::new(),
            confirm_clear: false,
            committed: false,
        };
        unsafe {
            let _ = PostThreadMessageW(
                self.shared.thread.load(Ordering::Acquire),
                PICK,
                WPARAM(0),
                LPARAM(0),
            );
        }
    }
}
impl Drop for HookHost {
    fn drop(&mut self) {
        unsafe {
            let _ = PostThreadMessageW(
                self.shared.thread.load(Ordering::Acquire),
                WM_QUIT,
                WPARAM(0),
                LPARAM(0),
            );
        }
        if let Some(w) = self.worker.take() {
            let _ = w.join();
        }
    }
}
pub fn parse_hotkey(text: &str) -> AppResult<(HOT_KEY_MODIFIERS, u16)> {
    let mut mods = MOD_NOREPEAT;
    let mut key = None;
    for part in text.split('+') {
        match part.trim().to_uppercase().as_str() {
            "CTRL" => mods |= MOD_CONTROL,
            "SHIFT" => mods |= MOD_SHIFT,
            "ALT" => mods |= MOD_ALT,
            "WIN" => mods |= MOD_WIN,
            s => {
                if key.is_some() {
                    return Err("Hotkey must contain one key".into());
                }
                key = Some(parse_key(s)?.vk);
            }
        }
    }
    Ok((mods, key.ok_or("Hotkey needs a key")?))
}
fn notify(event: HostEvent) {
    if let Some(s) = SHARED.get()
        && s.sender.try_send(event).is_ok()
    {
        (s.wake)();
    }
}
fn record(input: Input) {
    let Some(s) = SHARED.get() else {
        return;
    };
    if let Ok(mut guard) = s.recording.try_lock()
        && let Some(session) = guard.as_mut()
    {
        if session.recorder.paused() {
            return;
        }
        if session.recorder.options.scope == RecordScope::Global && super::own_foreground() {
            return;
        }
        if session.recorder.options.scope == RecordScope::Target {
            let Some(t) = &session.target else {
                return;
            };
            if super::foreground_handle() != t.handle {
                return;
            }
            let mut input = input;
            let p = match &mut input {
                Input::Move(p) | Input::Button(_, _, p) | Input::Scroll(p, ..) => Some(p),
                _ => None,
            };
            if let Some(p) = p {
                let Ok(mapped) = t.from_screen(p.x as i32, p.y as i32, Coordinates::Client) else {
                    return;
                };
                *p = mapped;
            }
            session.recorder.push(input, Instant::now());
        } else {
            session.recorder.push(input, Instant::now());
        }
    }
}
fn physical() {
    PHYSICAL.fetch_add(1, Ordering::Relaxed);
    if let Some(s) = SHARED.get()
        && s.pause_input.load(Ordering::Relaxed)
    {
        s.engine.pause_for_input();
    }
}
unsafe extern "system" fn keyboard(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    unsafe {
        if code == HC_ACTION as i32 {
            let k = &*(lparam.0 as *const KBDLLHOOKSTRUCT);
            if k.flags.0 & LLKHF_INJECTED.0 == 0 && k.dwExtraInfo != INPUT_TAG {
                let down = wparam.0 as u32 == WM_KEYDOWN || wparam.0 as u32 == WM_SYSKEYDOWN;
                let key = Key {
                    vk: k.vkCode as u16,
                    scan: k.scanCode as u16,
                    extended: k.flags.0 & LLKHF_EXTENDED.0 != 0,
                };
                if let Some(s) = SHARED.get() {
                    if let Some(v) = HELD.get(key.vk as usize) {
                        v.store(down, Ordering::Release);
                    }
                    let forbidden = s.reserved.lock().unwrap().contains(&key.vk);
                    if down
                        && k.vkCode == 0x1b
                        && GetAsyncKeyState(0x11) < 0
                        && GetAsyncKeyState(0x10) < 0
                    {
                        s.engine.stop();
                        notify(HostEvent::Command(5));
                    }
                    if down
                        && !matches!(key.vk,0x10..=0x12|0xa0..=0xa5|0x5b|0x5c)
                        && s.capture_key.load(Ordering::Acquire)
                        && super::own_foreground()
                        && s.capture_key.swap(false, Ordering::AcqRel)
                    {
                        let mut name = String::new();
                        for (vk, prefix) in [
                            (0x11, "Ctrl+"),
                            (0x10, "Shift+"),
                            (0x12, "Alt+"),
                            (0x5b, "Win+"),
                        ] {
                            if GetAsyncKeyState(vk) < 0 {
                                name.push_str(prefix)
                            }
                        }
                        name.push_str(&key_name(key));
                        notify(HostEvent::KeyCaptured(key, name));
                        return LRESULT(1);
                    }
                    if !forbidden {
                        physical();
                        record(Input::Key(key, down));
                    }
                }
            }
        }
        CallNextHookEx(None, code, wparam, lparam)
    }
}
unsafe extern "system" fn mouse(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    unsafe {
        if code == HC_ACTION as i32 {
            let m = &*(lparam.0 as *const MSLLHOOKSTRUCT);
            if m.flags & 3 == 0 && m.dwExtraInfo != INPUT_TAG {
                physical();
                let p = Position {
                    x: f64::from(m.pt.x),
                    y: f64::from(m.pt.y),
                    mode: Coordinates::Screen,
                };
                let input = match wparam.0 as u32 {
                    WM_MOUSEMOVE => Some(Input::Move(p)),
                    WM_LBUTTONDOWN => Some(Input::Button(Button::Left, true, p)),
                    WM_LBUTTONUP => Some(Input::Button(Button::Left, false, p)),
                    WM_RBUTTONDOWN => Some(Input::Button(Button::Right, true, p)),
                    WM_RBUTTONUP => Some(Input::Button(Button::Right, false, p)),
                    WM_MBUTTONDOWN => Some(Input::Button(Button::Middle, true, p)),
                    WM_MBUTTONUP => Some(Input::Button(Button::Middle, false, p)),
                    WM_MOUSEWHEEL => Some(Input::Scroll(p, (m.mouseData >> 16) as i16 as i32, 0)),
                    WM_MOUSEHWHEEL => Some(Input::Scroll(p, 0, (m.mouseData >> 16) as i16 as i32)),
                    _ => None,
                };
                if let Some(i) = input {
                    if let Input::Button(b, down, _) = &i {
                        HELD[button_vk(*b) as usize].store(*down, Ordering::Release);
                    }
                    record(i);
                }
            }
        }
        CallNextHookEx(None, code, wparam, lparam)
    }
}
unsafe fn registrations(s: &HookShared) {
    unsafe {
        for i in 0..7 {
            let _ = UnregisterHotKey(None, i);
        }
        for (i, text) in s.hotkeys.lock().unwrap().iter().enumerate() {
            match parse_hotkey(text).and_then(|(mods, vk)| {
                RegisterHotKey(None, i as i32, mods, u32::from(vk)).map_err(|e| e.to_string())
            }) {
                Ok(()) => {}
                Err(e) => notify(HostEvent::Warning(format!(
                    "Hotkey {text} unavailable: {e}"
                ))),
            }
        }
    }
}
unsafe fn host_loop(s: Arc<HookShared>, ready: SyncSender<AppResult<()>>) {
    unsafe {
        s.thread.store(GetCurrentThreadId(), Ordering::Release);
        let instance = GetModuleHandleW(None).ok().map(|h| HINSTANCE(h.0));
        let kh = SetWindowsHookExW(WH_KEYBOARD_LL, Some(keyboard), instance, 0);
        let mh = SetWindowsHookExW(WH_MOUSE_LL, Some(mouse), instance, 0);
        let (kh, mh) = match (kh, mh) {
            (Ok(k), Ok(m)) => (k, m),
            (k, m) => {
                if let Ok(h) = k {
                    let _ = UnhookWindowsHookEx(h);
                }
                if let Ok(h) = m {
                    let _ = UnhookWindowsHookEx(h);
                }
                let _ = ready.send(Err("Windows refused global input hooks".into()));
                return;
            }
        };
        let class = WNDCLASSW {
            lpfnWndProc: Some(tray_proc),
            hInstance: instance.unwrap_or_default(),
            lpszClassName: w!("AUTO_CLICK_HOST"),
            ..Default::default()
        };
        RegisterClassW(&class);
        let window = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            class.lpszClassName,
            w!("AUTO_CLICK"),
            WINDOW_STYLE(0),
            0,
            0,
            0,
            0,
            None,
            None,
            instance,
            None,
        )
        .ok();
        let mut icon = NOTIFYICONDATAW {
            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: window.unwrap_or_default(),
            uID: 1,
            uFlags: NIF_MESSAGE | NIF_ICON | NIF_TIP,
            uCallbackMessage: TRAY,
            hIcon: LoadIconW(None, IDI_APPLICATION).unwrap_or_default(),
            ..Default::default()
        };
        for (i, ch) in "AutoClickMaster".encode_utf16().enumerate() {
            icon.szTip[i] = ch;
        }
        s.tray.store(
            Shell_NotifyIconW(NIM_ADD, &icon).as_bool(),
            Ordering::Release,
        );
        if !s.tray.load(Ordering::Acquire) {
            notify(HostEvent::Warning(
                "System tray is unavailable; close-to-tray should remain disabled".into(),
            ));
        }
        registrations(&s);
        let _ = ready.send(Ok(()));
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
            match msg.message {
                WM_HOTKEY => {
                    let id = msg.wParam.0;
                    if id == 3 || id == 5 {
                        s.engine.stop();
                    }
                    if id == 2 {
                        if s.engine.snapshot().state == crate::core::engine::State::Recording {
                            notify(HostEvent::Command(2));
                        } else {
                            s.engine.pause_resume();
                        }
                    }
                    if id == 4 {
                        if let Ok((x, y)) = cursor() {
                            notify(HostEvent::Captured(x, y));
                        }
                    } else if id != 2 {
                        notify(HostEvent::Command(id));
                    }
                }
                RELOAD => registrations(&s),
                PICK => show_picker(instance),
                _ => {
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            }
        }
        let _ = s.engine.recording(false);
        s.engine.stop();
        for i in 0..7 {
            let _ = UnregisterHotKey(None, i);
        }
        let _ = UnhookWindowsHookEx(kh);
        let _ = UnhookWindowsHookEx(mh);
        let _ = Shell_NotifyIconW(NIM_DELETE, &icon);
        if let Some(h) = window {
            let _ = DestroyWindow(h);
        }
    }
}
unsafe extern "system" fn tray_proc(h: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    unsafe {
        if msg == TRAY {
            match l.0 as u32 {
                WM_LBUTTONDBLCLK => notify(HostEvent::Restore),
                WM_RBUTTONUP => {
                    if let Ok(menu) = CreatePopupMenu() {
                        if let Some(s) = SHARED.get() {
                            let label = wide(&s.profile.lock().unwrap());
                            let _ = AppendMenuW(
                                menu,
                                MF_STRING | MF_GRAYED,
                                100,
                                PCWSTR(label.as_ptr()),
                            );
                        }
                        for (id, name) in [
                            (101, "Open AutoClickMaster"),
                            (102, "Start"),
                            (103, "Pause / resume"),
                            (104, "Stop"),
                            (105, "Exit"),
                        ] {
                            let text = wide(name);
                            let _ = AppendMenuW(menu, MF_STRING, id, PCWSTR(text.as_ptr()));
                        }
                        if let Ok((x, y)) = cursor() {
                            let _ = SetForegroundWindow(h);
                            let selected = TrackPopupMenu(menu, TPM_RETURNCMD, x, y, None, h, None);
                            match selected.0 {
                                101 => notify(HostEvent::Restore),
                                102 => notify(HostEvent::Command(1)),
                                103 => {
                                    if let Some(s) = SHARED.get() {
                                        if s.engine.snapshot().state
                                            == crate::core::engine::State::Recording
                                        {
                                            notify(HostEvent::Command(2))
                                        } else {
                                            s.engine.pause_resume();
                                        }
                                    }
                                }
                                104 => {
                                    if let Some(s) = SHARED.get() {
                                        s.engine.stop();
                                        notify(HostEvent::Command(3));
                                    }
                                }
                                105 => notify(HostEvent::Exit),
                                _ => {}
                            }
                        }
                        let _ = DestroyMenu(menu);
                    }
                }
                _ => {}
            }
            return LRESULT(0);
        }
        DefWindowProcW(h, msg, w, l)
    }
}
fn in_target_rect(rect: Option<(i32, i32, i32, i32)>, x: i32, y: i32) -> bool {
    match rect {
        Some((l, t, r, b)) => x >= l && x < r && y >= t && y < b,
        None => true,
    }
}

fn hit_marker(points: &[EditorPoint], x: i32, y: i32) -> Option<usize> {
    const RADIUS_SQ: i64 = 18 * 18;
    points
        .iter()
        .enumerate()
        .rev()
        .find(|(_, p)| {
            let dx = i64::from(p.screen.0 - x);
            let dy = i64::from(p.screen.1 - y);
            dx * dx + dy * dy <= RADIUS_SQ
        })
        .map(|(i, _)| i)
}

unsafe fn show_picker(instance: Option<HINSTANCE>) {
    unsafe {
        let class = WNDCLASSW {
            lpfnWndProc: Some(picker_proc),
            hInstance: instance.unwrap_or_default(),
            lpszClassName: w!("AUTO_CLICK_PICKER"),
            hCursor: LoadCursorW(None, IDC_CROSS).unwrap_or_default(),
            hbrBackground: HBRUSH(GetStockObject(BLACK_BRUSH).0),
            ..Default::default()
        };
        RegisterClassW(&class);
        if let Ok(h) = CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
            class.lpszClassName,
            w!("Visual Point Editor · Enter to save · Esc to cancel"),
            WS_POPUP | WS_VISIBLE,
            GetSystemMetrics(SM_XVIRTUALSCREEN),
            GetSystemMetrics(SM_YVIRTUALSCREEN),
            GetSystemMetrics(SM_CXVIRTUALSCREEN),
            GetSystemMetrics(SM_CYVIRTUALSCREEN),
            None,
            None,
            instance,
            None,
        ) {
            let _ = SetLayeredWindowAttributes(h, COLORREF(0), 155, LWA_ALPHA);
            let _ = SetForegroundWindow(h);
            SetTimer(Some(h), 1, 180_000, None);
        } else {
            notify(HostEvent::PickEnded);
            notify(HostEvent::Warning(
                "Cannot open the visual point editor".into(),
            ));
        }
    }
}

unsafe extern "system" fn picker_proc(h: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            WM_MOUSEMOVE => {
                if let Some(s) = SHARED.get()
                    && let Ok((x, y)) = cursor()
                {
                    let mut st = s.picker.lock().unwrap();
                    if let Some(idx) = st.dragging {
                        if in_target_rect(st.target_rect, x, y) {
                            if let Some(pt) = st.points.get_mut(idx) {
                                pt.screen = (x, y);
                            }
                            st.error.clear();
                        } else {
                            st.error =
                                "Keep markers inside the highlighted target client area.".into();
                        }
                    }
                }
                let _ = InvalidateRect(Some(h), None, true);
                LRESULT(0)
            }
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                let dc = BeginPaint(h, &mut ps);
                if let Some(s) = SHARED.get()
                    && let Ok((x, y)) = cursor()
                {
                    let st = s.picker.lock().unwrap();
                    let left = GetSystemMetrics(SM_XVIRTUALSCREEN);
                    let top = GetSystemMetrics(SM_YVIRTUALSCREEN);
                    let mut rect = RECT::default();
                    let _ = GetClientRect(h, &mut rect);

                    // 1. Target client-area boundary frame
                    if let Some((tl, tt, tr, tb)) = st.target_rect {
                        let pen = CreatePen(PS_SOLID, 2, COLORREF(0xebb650)); // accent blue-ish BGR
                        let null_brush = GetStockObject(NULL_BRUSH);
                        let old_pen = SelectObject(dc, pen.into());
                        let old_brush = SelectObject(dc, null_brush);
                        let _ = Rectangle(dc, tl - left, tt - top, tr - left, tb - top);
                        SelectObject(dc, old_pen);
                        SelectObject(dc, old_brush);
                        let _ = DeleteObject(pen.into());
                    }

                    // 2. Dashed connecting lines between sequence points (1 -> 2 -> 3 ...)
                    if st.points.len() >= 2 {
                        let pen = CreatePen(PS_DASH, 1, COLORREF(0xd8b490));
                        let old_pen = SelectObject(dc, pen.into());
                        let _ = SetBkMode(dc, TRANSPARENT);
                        for pair in st.points.windows(2) {
                            let _ =
                                MoveToEx(dc, pair[0].screen.0 - left, pair[0].screen.1 - top, None);
                            let _ = LineTo(dc, pair[1].screen.0 - left, pair[1].screen.1 - top);
                        }
                        SelectObject(dc, old_pen);
                        let _ = DeleteObject(pen.into());
                    }

                    // 3. Numbered circular markers with selected amber highlight
                    for (i, pt) in st.points.iter().enumerate() {
                        let is_sel = st.selected == Some(i);
                        let r = if is_sel { 16 } else { 13 };
                        let cx = pt.screen.0 - left;
                        let cy = pt.screen.1 - top;
                        let fill = CreateSolidBrush(if is_sel {
                            COLORREF(0x1295f3) // amber/orange in BGR
                        } else {
                            COLORREF(0xeb6b50) // brand blue in BGR
                        });
                        let border = CreatePen(PS_SOLID, 2, COLORREF(0xffffff));
                        let old_b = SelectObject(dc, fill.into());
                        let old_p = SelectObject(dc, border.into());
                        let _ = Ellipse(dc, cx - r, cy - r, cx + r, cy + r);
                        SelectObject(dc, old_b);
                        SelectObject(dc, old_p);
                        let _ = DeleteObject(fill.into());
                        let _ = DeleteObject(border.into());

                        let _ = SetBkMode(dc, TRANSPARENT);
                        SetTextColor(dc, COLORREF(0xffffff));
                        let num = format!("{}", i + 1);
                        let num_w: Vec<u16> = num.encode_utf16().collect();
                        let _ = TextOutW(dc, cx - (num.len() as i32 * 4), cy - 8, &num_w);

                        if !pt.name.is_empty() {
                            SetBkColor(dc, COLORREF(0x28201c));
                            let _ = SetBkMode(dc, OPAQUE);
                            let tag = format!(" {} ", pt.name);
                            let tag_w: Vec<u16> = tag.encode_utf16().take(32).collect();
                            let _ = TextOutW(dc, cx + r + 5, cy - 8, &tag_w);
                        }
                    }

                    // 4. Floating HUD near cursor with coordinates & contextual controls
                    let dx = (x - left + 20).min(rect.right - 520).max(8);
                    let dy = (y - top + 24).min(rect.bottom - 92).max(8);
                    let _ = SetBkMode(dc, OPAQUE);
                    SetBkColor(dc, COLORREF(0x3a261c));
                    SetTextColor(dc, COLORREF(0xffffff));
                    let client_str = if let Some((tl, tt, _, _)) = st.target_rect {
                        format!("Client ({}, {})  •  Screen ({x}, {y})", x - tl, y - tt)
                    } else {
                        format!("Screen ({x}, {y})")
                    };
                    let header = format!(
                        "  {}  •  {}  •  {} pts  ",
                        st.label,
                        client_str,
                        st.points.len()
                    );
                    let _ = TextOutW(
                        dc,
                        dx,
                        dy,
                        &header.encode_utf16().take(90).collect::<Vec<_>>(),
                    );
                    let help = match st.intent {
                        Some(CaptureIntent::EditPoints | CaptureIntent::AddMultiplePoints) => {
                            if st.confirm_clear {
                                "  Press C again to clear ALL points  •  Any other key cancels  "
                            } else {
                                "  Click empty: Add  •  Drag marker: Move  •  Del: Delete  •  Ctrl+Z: Undo  •  C: Clear  •  Enter: Save  •  Esc: Cancel  "
                            }
                        }
                        Some(CaptureIntent::ReplaceSelectedPoint) => {
                            "  Click inside target to replace selected point position  •  Esc: Cancel  "
                        }
                        Some(CaptureIntent::AddSinglePoint) => {
                            "  Click inside target to set click point  •  Esc: Cancel  "
                        }
                        Some(CaptureIntent::PickTargetWindow) => {
                            "  Click any window to select it as target  •  Esc: Cancel  "
                        }
                        Some(CaptureIntent::PreviewPoints) | None => {
                            "  Preview mode (read-only)  •  Click or press Esc to close  "
                        }
                    };
                    let _ = TextOutW(dc, dx, dy + 20, &help.encode_utf16().collect::<Vec<_>>());
                    if !st.error.is_empty() {
                        SetBkColor(dc, COLORREF(0x2e2640));
                        SetTextColor(dc, COLORREF(0x9c94ff));
                        let err_line = format!("  {}  ", st.error);
                        let _ = TextOutW(
                            dc,
                            dx,
                            dy + 40,
                            &err_line.encode_utf16().take(96).collect::<Vec<_>>(),
                        );
                    }
                }
                let _ = EndPaint(h, &ps);
                LRESULT(0)
            }
            WM_LBUTTONDOWN => {
                if let Some(s) = SHARED.get()
                    && let Ok((x, y)) = cursor()
                {
                    let mut st = s.picker.lock().unwrap();
                    st.confirm_clear = false;
                    if matches!(
                        st.intent,
                        Some(CaptureIntent::EditPoints | CaptureIntent::AddMultiplePoints)
                    ) && let Some(idx) = hit_marker(&st.points, x, y)
                    {
                        let snap = st.points.clone();
                        st.undo.push(snap);
                        st.selected = Some(idx);
                        st.dragging = Some(idx);
                        st.error.clear();
                        let _ = SetCapture(h);
                        let _ = InvalidateRect(Some(h), None, true);
                    }
                }
                LRESULT(0)
            }
            WM_LBUTTONUP => {
                if let Some(s) = SHARED.get()
                    && let Ok((x, y)) = cursor()
                {
                    let mut st = s.picker.lock().unwrap();
                    if st.dragging.take().is_some() {
                        let _ = ReleaseCapture();
                        let _ = InvalidateRect(Some(h), None, true);
                        return LRESULT(0);
                    }
                    match st.intent {
                        Some(CaptureIntent::PickTargetWindow) => {
                            drop(st);
                            let _ = ShowWindow(h, SW_HIDE);
                            notify(HostEvent::WindowPicked(super::window_at(x, y)));
                            let _ = DestroyWindow(h);
                        }
                        Some(CaptureIntent::PreviewPoints) | None => {
                            drop(st);
                            let _ = DestroyWindow(h);
                        }
                        Some(
                            intent @ (CaptureIntent::AddSinglePoint
                            | CaptureIntent::ReplaceSelectedPoint),
                        ) => {
                            if !in_target_rect(st.target_rect, x, y) {
                                st.error =
                                    "Point is outside the selected target client area.".into();
                                let _ = InvalidateRect(Some(h), None, true);
                                return LRESULT(0);
                            }
                            st.committed = true;
                            drop(st);
                            notify(HostEvent::SingleCaptured { intent, x, y });
                            let _ = DestroyWindow(h);
                        }
                        Some(CaptureIntent::EditPoints | CaptureIntent::AddMultiplePoints) => {
                            if !in_target_rect(st.target_rect, x, y) {
                                st.error =
                                    "Point is outside the selected target client area.".into();
                                let _ = InvalidateRect(Some(h), None, true);
                                return LRESULT(0);
                            }
                            let snap = st.points.clone();
                            st.undo.push(snap);
                            let n = st.points.len() + 1;
                            st.points.push(EditorPoint {
                                id: None,
                                name: format!("Point {n}"),
                                screen: (x, y),
                            });
                            st.selected = Some(st.points.len() - 1);
                            st.error.clear();
                            let _ = InvalidateRect(Some(h), None, true);
                        }
                    }
                }
                LRESULT(0)
            }
            WM_KEYDOWN => {
                let vk = w.0 as u32;
                if let Some(s) = SHARED.get() {
                    let mut st = s.picker.lock().unwrap();
                    let editable = matches!(
                        st.intent,
                        Some(CaptureIntent::EditPoints | CaptureIntent::AddMultiplePoints)
                    );
                    if vk == 13 {
                        // Enter: commit draft
                        if editable && !st.committed {
                            st.committed = true;
                            let intent = st.intent.unwrap();
                            let pts = st.points.clone();
                            drop(st);
                            notify(HostEvent::PointsCommitted {
                                intent,
                                points: pts,
                            });
                        } else {
                            drop(st);
                        }
                        let _ = DestroyWindow(h);
                        return LRESULT(0);
                    }
                    if vk == 27 {
                        // Escape: cancel and discard all uncommitted draft changes
                        drop(st);
                        let _ = DestroyWindow(h);
                        return LRESULT(0);
                    }
                    if editable {
                        if (vk == 0x2e || vk == 0x08)
                            && let Some(idx) = st.selected
                        {
                            // Delete / Backspace
                            if idx < st.points.len() {
                                let snap = st.points.clone();
                                st.undo.push(snap);
                                st.points.remove(idx);
                                st.selected = if st.points.is_empty() {
                                    None
                                } else {
                                    Some(idx.min(st.points.len() - 1))
                                };
                                st.confirm_clear = false;
                                st.error.clear();
                                let _ = InvalidateRect(Some(h), None, true);
                            }
                            return LRESULT(0);
                        }
                        if vk == b'Z' as u32 && GetAsyncKeyState(0x11) < 0 {
                            // Ctrl+Z: undo
                            if let Some(prev) = st.undo.pop() {
                                st.points = prev;
                                st.selected = st.selected.and_then(|i| {
                                    if st.points.is_empty() {
                                        None
                                    } else {
                                        Some(i.min(st.points.len() - 1))
                                    }
                                });
                                st.confirm_clear = false;
                                st.error.clear();
                                let _ = InvalidateRect(Some(h), None, true);
                            }
                            return LRESULT(0);
                        }
                        if vk == b'C' as u32 {
                            // C twice: clear all with confirmation
                            if st.confirm_clear {
                                let snap = st.points.clone();
                                st.undo.push(snap);
                                st.points.clear();
                                st.selected = None;
                                st.confirm_clear = false;
                                st.error.clear();
                            } else if !st.points.is_empty() {
                                st.confirm_clear = true;
                            }
                            let _ = InvalidateRect(Some(h), None, true);
                            return LRESULT(0);
                        }
                        st.confirm_clear = false;
                    }
                }
                LRESULT(0)
            }
            WM_DESTROY => {
                notify(HostEvent::PickEnded);
                LRESULT(0)
            }
            WM_KILLFOCUS if !IsWindowVisible(h).as_bool() => LRESULT(0),
            WM_TIMER | WM_KILLFOCUS => {
                let _ = DestroyWindow(h);
                LRESULT(0)
            }
            _ => DefWindowProcW(h, msg, w, l),
        }
    }
}
