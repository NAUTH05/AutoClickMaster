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
const QUERY_MOUSE: u32 = WM_APP + 40;
const QUERY_KEY: u32 = WM_APP + 41;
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
            WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_MBUTTONDOWN | WM_LBUTTONUP | WM_RBUTTONUP
            | WM_MBUTTONUP | WM_MOUSEWHEEL | WM_MOUSEHWHEEL => {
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
