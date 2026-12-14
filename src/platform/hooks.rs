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
pub fn physical_generation() -> u64 {
    PHYSICAL.load(Ordering::Relaxed)
}
#[derive(Debug, Clone)]
pub enum HostEvent {
    Command(usize),
    Captured(i32, i32),
    KeyCaptured(Key),
    Warning(String),
    Restore,
    Exit,
}
pub struct RecordingSession {
    pub recorder: Recorder,
    pub target: Option<Target>,
}
struct HookShared {
    engine: Arc<Engine>,
    sender: SyncSender<HostEvent>,
    hotkeys: Mutex<Vec<String>>,
    pub recording: Mutex<Option<RecordingSession>>,
    pause_input: AtomicBool,
    capture_key: AtomicBool,
    thread: AtomicU32,
}
pub struct HookHost {
    shared: Arc<HookShared>,
    pub events: Receiver<HostEvent>,
    worker: Option<JoinHandle<()>>,
}
impl HookHost {
    pub fn start(engine: Arc<Engine>, hotkeys: Vec<String>) -> AppResult<Self> {
        let (tx, rx) = mpsc::sync_channel(256);
        let shared = Arc::new(HookShared {
            engine,
            sender: tx,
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
                s.recorder.started.elapsed().as_secs(),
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
    pub fn pick(&self) {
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
    if let Some(s) = SHARED.get() {
        let _ = s.sender.try_send(event);
    }
}
fn record(input: Input) {
    let Some(s) = SHARED.get() else {
        return;
    };
    if let Ok(mut guard) = s.recording.try_lock()
        && let Some(session) = guard.as_mut()
    {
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
                    let forbidden = s
                        .hotkeys
                        .lock()
                        .unwrap()
                        .iter()
                        .filter_map(|x| parse_hotkey(x).ok())
                        .any(|(_, vk)| u32::from(vk) == k.vkCode);
                    if down
                        && k.vkCode == 0x1b
                        && GetAsyncKeyState(0x11) < 0
                        && GetAsyncKeyState(0x10) < 0
                    {
                        s.engine.stop();
                        notify(HostEvent::Command(5));
                    }
                    if down && s.capture_key.swap(false, Ordering::Relaxed) {
                        notify(HostEvent::KeyCaptured(key));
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
            if m.flags & 1 == 0 && m.dwExtraInfo != INPUT_TAG {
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
                    record(i);
                }
            }
        }
        CallNextHookEx(None, code, wparam, lparam)
    }
}
unsafe fn registrations(s: &HookShared) {
    unsafe {
        for i in 0..6 {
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
        for (i, ch) in "AUTO_CLICK — F8 stops automation"
            .encode_utf16()
            .enumerate()
        {
            icon.szTip[i] = ch;
        }
        if !Shell_NotifyIconW(NIM_ADD, &icon).as_bool() {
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
                        s.engine.pause_resume();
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
        for i in 0..6 {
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
                        for (id, name) in [
                            (101, "Restore"),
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
                                        s.engine.pause_resume();
                                    }
                                }
                                104 => {
                                    if let Some(s) = SHARED.get() {
                                        s.engine.stop();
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
            w!("Click to capture · Escape to cancel"),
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
            let _ = SetLayeredWindowAttributes(h, COLORREF(0), 80, LWA_ALPHA);
            let _ = SetForegroundWindow(h);
            SetTimer(Some(h), 1, 15000, None);
        }
    }
}
unsafe extern "system" fn picker_proc(h: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            WM_LBUTTONUP => {
                if let Ok((x, y)) = cursor() {
                    notify(HostEvent::Captured(x, y));
                }
                let _ = DestroyWindow(h);
                LRESULT(0)
            }
            WM_KEYDOWN if w.0 == 27 => {
                let _ = DestroyWindow(h);
                LRESULT(0)
            }
            WM_TIMER | WM_KILLFOCUS => {
                let _ = DestroyWindow(h);
                LRESULT(0)
            }
            _ => DefWindowProcW(h, msg, w, l),
        }
    }
}
