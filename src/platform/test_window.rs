//! Cooperative receiver: counts actual received messages, separately from API success.
use super::wide;
use std::sync::atomic::{AtomicU64, Ordering};
use windows::{
    Win32::{
        Foundation::*, Graphics::Gdi::*, System::LibraryLoader::GetModuleHandleW,
        UI::WindowsAndMessaging::*,
    },
    core::{PCWSTR, w},
};
static MOUSE: AtomicU64 = AtomicU64::new(0);
static KEY: AtomicU64 = AtomicU64::new(0);
static MOVES: AtomicU64 = AtomicU64::new(0);
static DOWNS: AtomicU64 = AtomicU64::new(0);
static UPS: AtomicU64 = AtomicU64::new(0);
static COMPLETED_CLICKS: AtomicU64 = AtomicU64::new(0);
static LAST_DOWN_XY: AtomicU64 = AtomicU64::new(0);
static LAST_UP_XY: AtomicU64 = AtomicU64::new(0);
static LAST_HOLD_US: AtomicU64 = AtomicU64::new(0);
static LAST_MOVE_TO_DOWN_US: AtomicU64 = AtomicU64::new(0);
static DOWN_ACTIVE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static LAST_MOVE_AT: std::sync::Mutex<Option<std::time::Instant>> = std::sync::Mutex::new(None);
static LAST_DOWN_AT: std::sync::Mutex<Option<std::time::Instant>> = std::sync::Mutex::new(None);
static LAST_UI_UPDATE: std::sync::Mutex<Option<std::time::Instant>> = std::sync::Mutex::new(None);

fn should_refresh_ui() -> bool {
    let mut guard = LAST_UI_UPDATE.lock().unwrap();
    let now = std::time::Instant::now();
    if guard.is_none_or(|t| now.duration_since(t) >= std::time::Duration::from_millis(50)) {
        *guard = Some(now);
        true
    } else {
        false
    }
}

const QUERY_MOUSE: u32 = WM_APP + 40;
const QUERY_KEY: u32 = WM_APP + 41;
const QUERY_MOVES: u32 = WM_APP + 42;
const QUERY_DOWNS: u32 = WM_APP + 43;
const QUERY_UPS: u32 = WM_APP + 44;
const QUERY_COMPLETED: u32 = WM_APP + 45;
const QUERY_LAST_DOWN_XY: u32 = WM_APP + 46;
const QUERY_LAST_UP_XY: u32 = WM_APP + 47;
const QUERY_LAST_HOLD_US: u32 = WM_APP + 48;
const QUERY_LAST_MOVE_TO_DOWN_US: u32 = WM_APP + 49;
const RESET_DIAG: u32 = WM_APP + 50;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ReceiverDiagnostics {
    pub mouse_messages: u64,
    pub key_messages: u64,
    pub moves: u64,
    pub downs: u64,
    pub ups: u64,
    pub completed_clicks: u64,
    pub last_down_xy: (i32, i32),
    pub last_up_xy: (i32, i32),
    pub last_hold_us: u64,
    pub last_move_to_down_us: u64,
}

fn pack_xy(x: i16, y: i16) -> u64 {
    ((x as u16 as u64) & 0xffff) | (((y as u16 as u64) & 0xffff) << 16)
}

fn unpack_xy(v: usize) -> (i32, i32) {
    let x = (v & 0xffff) as u16 as i16 as i32;
    let y = ((v >> 16) & 0xffff) as u16 as i16 as i32;
    (x, y)
}

fn query_u64(hwnd: HWND, msg: u32) -> Option<usize> {
    let mut out = 0usize;
    let ok = unsafe {
        SendMessageTimeoutW(
            hwnd,
            msg,
            WPARAM(0),
            LPARAM(0),
            SMTO_ABORTIFHUNG,
            100,
            Some(&mut out),
        )
    };
    (ok.0 != 0).then_some(out)
}

pub fn reset_diagnostics(target: &super::Target) -> Result<(), String> {
    if counters(target).is_none() {
        return Err("This operation requires the cooperative receiver".into());
    }
    query_u64(target.hwnd(), RESET_DIAG)
        .map(|_| ())
        .ok_or_else(|| "Failed to reset receiver diagnostics".into())
}

pub fn diagnostics(target: &super::Target) -> Option<ReceiverDiagnostics> {
    let (mouse_messages, key_messages) = counters(target)?;
    let h = target.hwnd();
    Some(ReceiverDiagnostics {
        mouse_messages,
        key_messages,
        moves: query_u64(h, QUERY_MOVES)? as u64,
        downs: query_u64(h, QUERY_DOWNS)? as u64,
        ups: query_u64(h, QUERY_UPS)? as u64,
        completed_clicks: query_u64(h, QUERY_COMPLETED)? as u64,
        last_down_xy: unpack_xy(query_u64(h, QUERY_LAST_DOWN_XY)?),
        last_up_xy: unpack_xy(query_u64(h, QUERY_LAST_UP_XY)?),
        last_hold_us: query_u64(h, QUERY_LAST_HOLD_US)? as u64,
        last_move_to_down_us: query_u64(h, QUERY_LAST_MOVE_TO_DOWN_US)? as u64,
    })
}
pub fn counters(target: &super::Target) -> Option<(u64, u64)> {
    unsafe {
        let mut b = [0u16; 128];
        let n = GetClassNameW(target.hwnd(), &mut b);
        if String::from_utf16_lossy(&b[..n as usize]) != "AUTO_CLICK_TEST_RECEIVER" {
            return None;
        }
        let mut m = 0;
        let mut k = 0;
        if SendMessageTimeoutW(
            target.hwnd(),
            QUERY_MOUSE,
            WPARAM(0),
            LPARAM(0),
            SMTO_ABORTIFHUNG,
            100,
            Some(&mut m),
        )
        .0 == 0
            || SendMessageTimeoutW(
                target.hwnd(),
                QUERY_KEY,
                WPARAM(0),
                LPARAM(0),
                SMTO_ABORTIFHUNG,
                100,
                Some(&mut k),
            )
            .0 == 0
        {
            return None;
        }
        Some((m as u64, k as u64))
    }
}
/// Controls only the cooperative fixture, never arbitrary user windows.
pub fn configure_receiver(
    target: &super::Target,
    minimized: bool,
    geometry: Option<(i32, i32, i32, i32)>,
) -> Result<(), String> {
    if counters(target).is_none() {
        return Err("This operation requires the cooperative receiver".into());
    }
    unsafe {
        let _ = ShowWindow(
            target.hwnd(),
            if minimized {
                SW_MINIMIZE
            } else {
                SW_SHOWNOACTIVATE
            },
        );
        if let Some((x, y, w, h)) = geometry {
            SetWindowPos(
                target.hwnd(),
                None,
                x,
                y,
                w,
                h,
                SWP_NOACTIVATE | SWP_NOZORDER,
            )
            .map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}
pub fn run() -> Result<(), String> {
    super::initialize_dpi();
    unsafe {
        let module = GetModuleHandleW(None).map_err(|e| e.to_string())?;
        let class = WNDCLASSW {
            lpfnWndProc: Some(proc),
            hInstance: HINSTANCE(module.0),
            lpszClassName: w!("AUTO_CLICK_TEST_RECEIVER"),
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            hbrBackground: HBRUSH((COLOR_WINDOW.0 + 1) as *mut _),
            ..Default::default()
        };
        RegisterClassW(&class);
        let h = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            class.lpszClassName,
            w!("AUTO_CLICK · Input test receiver"),
            WS_OVERLAPPEDWINDOW | WS_VISIBLE,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            700,
            440,
            None,
            None,
            Some(HINSTANCE(module.0)),
            None,
        )
        .map_err(|e| e.to_string())?;
        let _ = ShowWindow(h, SW_SHOW);
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        Ok(())
    }
}
unsafe extern "system" fn proc(h: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            QUERY_MOUSE => return LRESULT(MOUSE.load(Ordering::Relaxed) as isize),
            QUERY_KEY => return LRESULT(KEY.load(Ordering::Relaxed) as isize),
            QUERY_MOVES => return LRESULT(MOVES.load(Ordering::Relaxed) as isize),
            QUERY_DOWNS => return LRESULT(DOWNS.load(Ordering::Relaxed) as isize),
            QUERY_UPS => return LRESULT(UPS.load(Ordering::Relaxed) as isize),
            QUERY_COMPLETED => return LRESULT(COMPLETED_CLICKS.load(Ordering::Relaxed) as isize),
            QUERY_LAST_DOWN_XY => return LRESULT(LAST_DOWN_XY.load(Ordering::Relaxed) as isize),
            QUERY_LAST_UP_XY => return LRESULT(LAST_UP_XY.load(Ordering::Relaxed) as isize),
            QUERY_LAST_HOLD_US => return LRESULT(LAST_HOLD_US.load(Ordering::Relaxed) as isize),
            QUERY_LAST_MOVE_TO_DOWN_US => {
                return LRESULT(LAST_MOVE_TO_DOWN_US.load(Ordering::Relaxed) as isize);
            }
            RESET_DIAG => {
                MOUSE.store(0, Ordering::Relaxed);
                KEY.store(0, Ordering::Relaxed);
                MOVES.store(0, Ordering::Relaxed);
                DOWNS.store(0, Ordering::Relaxed);
                UPS.store(0, Ordering::Relaxed);
                COMPLETED_CLICKS.store(0, Ordering::Relaxed);
                LAST_DOWN_XY.store(0, Ordering::Relaxed);
                LAST_UP_XY.store(0, Ordering::Relaxed);
                LAST_HOLD_US.store(0, Ordering::Relaxed);
                LAST_MOVE_TO_DOWN_US.store(0, Ordering::Relaxed);
                DOWN_ACTIVE.store(false, Ordering::Relaxed);
                *LAST_MOVE_AT.lock().unwrap() = None;
                *LAST_DOWN_AT.lock().unwrap() = None;
                let _ = InvalidateRect(Some(h), None, true);
                return LRESULT(1);
            }
            WM_MOUSEMOVE => {
                MOVES.fetch_add(1, Ordering::Relaxed);
                *LAST_MOVE_AT.lock().unwrap() = Some(std::time::Instant::now());
            }
            WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_MBUTTONDOWN => {
                let x = l.0 as u16 as i16;
                let y = (l.0 >> 16) as u16 as i16;
                MOUSE.fetch_add(1, Ordering::Relaxed);
                DOWNS.fetch_add(1, Ordering::Relaxed);
                LAST_DOWN_XY.store(pack_xy(x, y), Ordering::Relaxed);
                DOWN_ACTIVE.store(true, Ordering::Relaxed);
                let now = std::time::Instant::now();
                if let Some(mv) = *LAST_MOVE_AT.lock().unwrap() {
                    LAST_MOVE_TO_DOWN_US.store(
                        now.saturating_duration_since(mv).as_micros() as u64,
                        Ordering::Relaxed,
                    );
                }
                *LAST_DOWN_AT.lock().unwrap() = Some(now);
                if should_refresh_ui() {
                    let text = wide(&format!(
                        "AUTO_CLICK receiver · clicks {} · mouse {} · keyboard {} · down ({x}, {y})",
                        COMPLETED_CLICKS.load(Ordering::Relaxed),
                        MOUSE.load(Ordering::Relaxed),
                        KEY.load(Ordering::Relaxed),
                    ));
                    let _ = SetWindowTextW(h, PCWSTR(text.as_ptr()));
                    let _ = InvalidateRect(Some(h), None, true);
                }
            }
            WM_LBUTTONUP | WM_RBUTTONUP | WM_MBUTTONUP => {
                let x = l.0 as u16 as i16;
                let y = (l.0 >> 16) as u16 as i16;
                MOUSE.fetch_add(1, Ordering::Relaxed);
                UPS.fetch_add(1, Ordering::Relaxed);
                LAST_UP_XY.store(pack_xy(x, y), Ordering::Relaxed);
                if DOWN_ACTIVE.swap(false, Ordering::Relaxed) {
                    COMPLETED_CLICKS.fetch_add(1, Ordering::Relaxed);
                }
                if let Some(dn) = *LAST_DOWN_AT.lock().unwrap() {
                    LAST_HOLD_US.store(
                        std::time::Instant::now()
                            .saturating_duration_since(dn)
                            .as_micros() as u64,
                        Ordering::Relaxed,
                    );
                }
                if should_refresh_ui() {
                    let text = wide(&format!(
                        "AUTO_CLICK receiver · clicks {} · mouse {} · keyboard {} · up ({x}, {y})",
                        COMPLETED_CLICKS.load(Ordering::Relaxed),
                        MOUSE.load(Ordering::Relaxed),
                        KEY.load(Ordering::Relaxed),
                    ));
                    let _ = SetWindowTextW(h, PCWSTR(text.as_ptr()));
                    let _ = InvalidateRect(Some(h), None, true);
                }
            }
            WM_MOUSEWHEEL | WM_MOUSEHWHEEL => {
                MOUSE.fetch_add(1, Ordering::Relaxed);
                let text = wide(&format!(
                    "AUTO_CLICK receiver · mouse {} · keyboard {} · last 0x{msg:X} ({}, {})",
                    MOUSE.load(Ordering::Relaxed),
                    KEY.load(Ordering::Relaxed),
                    l.0 as u16 as i16,
                    (l.0 >> 16) as u16 as i16
                ));
                let _ = SetWindowTextW(h, PCWSTR(text.as_ptr()));
                let _ = InvalidateRect(Some(h), None, true);
            }
            WM_KEYDOWN | WM_KEYUP | WM_SYSKEYDOWN | WM_SYSKEYUP => {
                KEY.fetch_add(1, Ordering::Relaxed);
                let _ = InvalidateRect(Some(h), None, true);
            }
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                let dc = BeginPaint(h, &mut ps);
                let mut r = RECT {
                    left: 28,
                    top: 30,
                    right: 660,
                    bottom: 360,
                };
                let mut text = wide(&format!(
                    "AUTO_CLICK INPUT RECEIVER\n\nMouse messages received: {}\nKeyboard messages received: {}\n\nSelect this window in AUTO_CLICK. Add a client point (100, 150).\nRun the background mouse / keyboard probe.\nCounters prove receipt by this cooperative window only.\nThey do not prove Roblox compatibility.",
                    MOUSE.load(Ordering::Relaxed),
                    KEY.load(Ordering::Relaxed)
                ));
                DrawTextW(dc, &mut text, &mut r, DT_LEFT | DT_WORDBREAK);
                let _ = EndPaint(h, &ps);
                return LRESULT(0);
            }
            WM_DESTROY => {
                PostQuitMessage(0);
                return LRESULT(0);
            }
            _ => {}
        }
        DefWindowProcW(h, msg, w, l)
    }
}
