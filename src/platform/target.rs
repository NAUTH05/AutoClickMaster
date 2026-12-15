use crate::core::action::*;
use std::{mem::size_of, time::Instant};
use windows::{
    Win32::{
        Foundation::*,
        Graphics::Gdi::ClientToScreen,
        System::{ProcessStatus::*, Threading::*},
        UI::{HiDpi::*, WindowsAndMessaging::*},
    },
    core::PWSTR,
};
#[derive(Debug, Clone)]
pub struct Target {
    pub handle: isize,
    pub pid: u32,
    pub process: String,
    pub title: String,
    pub minimized: bool,
    pub size: (i32, i32),
    pub dpi: u32,
    pub icon: Option<std::sync::Arc<[u8]>>,
}
impl Target {
    pub fn hwnd(&self) -> HWND {
        HWND(self.handle as *mut _)
    }
    pub fn is_minimized(&self) -> bool {
        unsafe { IsIconic(self.hwnd()).as_bool() }
    }
    pub fn is_foreground(&self) -> bool {
        super::FocusManager::is_target_focused(self)
    }
    /// Attempt to restore foreground focus using documented Win32 APIs only.
    /// Never bypasses Windows focus restrictions, never restores minimized windows
    /// unless `restore_minimized` is explicitly enabled, and never focuses an unrelated process.
    pub fn attempt_refocus(&self, restore_minimized: bool) -> Result<bool, String> {
        let cfg = FocusConfig {
            restore_minimized,
            max_attempts: 1,
            cooldown_ms: 150,
            timeout_ms: 300,
            stabilize_ms: 0,
            ..FocusConfig::default()
        };
        match super::FocusManager::activate_and_verify(self, &cfg, &|| false) {
            super::ActivationOutcome::AlreadyFocused
            | super::ActivationOutcome::Activated { .. } => Ok(true),
            super::ActivationOutcome::Denied { .. } | super::ActivationOutcome::Cancelled => {
                Ok(false)
            }
            super::ActivationOutcome::MinimizedBlocked => {
                Err("Target is minimized; restore it or enable minimized recovery.".into())
            }
            super::ActivationOutcome::TargetUnavailable(e) => Err(e),
        }
    }
    pub fn validate(&self, foreground: bool) -> AppResult<()> {
        self.validate_identity()?;
        unsafe {
            let h = self.hwnd();
            if IsIconic(h).as_bool() {
                return Err("Target is minimized; restore it and start again".into());
            }
            if foreground && !self.is_foreground() {
                return Err("Target lost focus; foreground automation stopped".into());
            }
        }
        Ok(())
    }
    pub fn validate_identity(&self) -> AppResult<()> {
        // HWND can be recycled: compare process identity as well as IsWindow.
        unsafe {
            let h = self.hwnd();
            let mut pid = 0;
            GetWindowThreadProcessId(h, Some(&mut pid));
            if !IsWindow(Some(h)).as_bool() || pid != self.pid || process_name(pid) != self.process
            {
                return Err("Target closed or its handle/process changed; select it again".into());
            }
        }
        Ok(())
    }
    pub fn geometry(&self) -> AppResult<((i32, i32), (i32, i32))> {
        unsafe {
            let mut rect = RECT::default();
            GetClientRect(self.hwnd(), &mut rect).map_err(|e| e.to_string())?;
            let mut origin = POINT::default();
            if !ClientToScreen(self.hwnd(), &mut origin).as_bool() {
                return Err("Cannot map target coordinates".into());
            }
            Ok(((origin.x, origin.y), (rect.right, rect.bottom)))
        }
    }
    pub fn point(&self, p: &Position) -> AppResult<((i32, i32), (i32, i32))> {
        let (origin, size) = self.geometry()?;
        let live;
        let p = if p.mode == Coordinates::Cursor {
            let (x, y) = cursor()?;
            live = Position {
                x: x.into(),
                y: y.into(),
                mode: Coordinates::Screen,
            };
            &live
        } else {
            p
        };
        let c = p.client(origin, size)?;
        Ok((c, (c.0 + origin.0, c.1 + origin.1)))
    }
    pub fn label(&self) -> String {
        format!(
            "{} · {} · PID {} · 0x{:X} · {} · {} DPI",
            self.title,
            self.process,
            self.pid,
            self.handle,
            if self.minimized {
                "minimized"
            } else {
                "visible"
            },
            self.dpi
        )
    }
    pub fn identity(&self) -> TargetIdentity {
        TargetIdentity {
            process: self.process.clone(),
            title: self.title.clone(),
        }
    }
    pub fn from_screen(&self, x: i32, y: i32, mode: Coordinates) -> AppResult<Position> {
        let (o, s) = self.geometry()?;
        let p = Position {
            x: f64::from(x),
            y: f64::from(y),
            mode: Coordinates::Screen,
        };
        let c = p.client(o, s)?;
        Ok(match mode {
            Coordinates::Cursor => return Err("Choose a fixed coordinate system first".into()),
            Coordinates::Screen => p,
            Coordinates::Client => Position {
                x: f64::from(c.0),
                y: f64::from(c.1),
                mode,
            },
            Coordinates::Normalized => Position {
                x: f64::from(c.0) / f64::from((s.0 - 1).max(1)),
                y: f64::from(c.1) / f64::from((s.1 - 1).max(1)),
                mode,
            },
        })
    }
}
fn process_name(pid: u32) -> String {
    unsafe {
        if let Ok(h) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) {
            let mut b = [0u16; 2048];
            let mut n = b.len() as u32;
            let ok =
                QueryFullProcessImageNameW(h, PROCESS_NAME_WIN32, PWSTR(b.as_mut_ptr()), &mut n)
                    .is_ok();
            let _ = CloseHandle(h);
            if ok {
                return String::from_utf16_lossy(&b[..n as usize])
                    .rsplit('\\')
                    .next()
                    .unwrap_or("")
                    .to_string();
            }
        }
        String::new()
    }
}
pub fn targets() -> Vec<Target> {
    unsafe extern "system" fn visit(h: HWND, data: LPARAM) -> windows::core::BOOL {
        unsafe {
            if IsWindowVisible(h).as_bool() && GetWindowTextLengthW(h) > 0 {
                let mut pid = 0;
                GetWindowThreadProcessId(h, Some(&mut pid));
                if pid != std::process::id() {
                    let mut b = [0u16; 1024];
                    let n = GetWindowTextW(h, &mut b);
                    let mut r = RECT::default();
                    let _ = GetClientRect(h, &mut r);
                    let list = &mut *(data.0 as *mut Vec<Target>);
                    list.push(Target {
                        handle: h.0 as isize,
                        pid,
                        process: process_name(pid),
                        title: String::from_utf16_lossy(&b[..n as usize]),
                        minimized: IsIconic(h).as_bool(),
                        size: (r.right, r.bottom),
                        dpi: GetDpiForWindow(h),
                        icon: class_icon(h),
                    });
                }
            }
            windows::core::BOOL(1)
        }
    }
    let mut list: Vec<Target> = vec![];
    unsafe {
        let _ = EnumWindows(Some(visit), LPARAM(&mut list as *mut _ as isize));
    }
    list.sort_by_key(|w| w.title.to_lowercase());
    list
}
/// Copy the borrowed window-class icon on the enumeration worker. Never send a
/// synchronous WM_GETICON request to a potentially hung third-party application.
fn class_icon(hwnd: HWND) -> Option<std::sync::Arc<[u8]>> {
    use windows::Win32::Graphics::Gdi::*;
    unsafe {
        let raw = [GCLP_HICONSM, GCLP_HICON]
            .into_iter()
            .map(|n| GetClassLongPtrW(hwnd, n))
            .find(|h| *h != 0)?;
        let dc = CreateCompatibleDC(None);
        if dc.is_invalid() {
            return None;
        }
        let mut info = BITMAPINFO::default();
        info.bmiHeader.biSize = size_of::<BITMAPINFOHEADER>() as u32;
        info.bmiHeader.biWidth = 32;
        info.bmiHeader.biHeight = -32;
        info.bmiHeader.biPlanes = 1;
        info.bmiHeader.biBitCount = 32;
        let mut bits = std::ptr::null_mut();
        let Ok(bmp) = CreateDIBSection(Some(dc), &info, DIB_RGB_COLORS, &mut bits, None, 0) else {
            let _ = DeleteDC(dc);
            return None;
        };
        let old = SelectObject(dc, bmp.into());
        // The top-down 32-bit DIB owns 32 x 32 BGRA pixels until DeleteObject.
        std::ptr::write_bytes(bits.cast::<u8>(), 0, 4096);
        let ok = DrawIconEx(dc, 0, 0, HICON(raw as *mut _), 32, 32, 0, None, DI_NORMAL).is_ok();
        let _ = GdiFlush();
        let mut rgba = std::slice::from_raw_parts(bits.cast::<u8>(), 4096).to_vec();
        SelectObject(dc, old);
        let _ = DeleteObject(bmp.into());
        let _ = DeleteDC(dc);
        if !ok || rgba.as_chunks::<4>().0.iter().all(|p| p[3] == 0) {
            return None;
        }
        for px in rgba.as_chunks_mut::<4>().0 {
            px.swap(0, 2);
        }
        Some(rgba.into())
    }
}
pub fn cursor() -> AppResult<(i32, i32)> {
    let mut p = POINT::default();
    unsafe { GetCursorPos(&mut p) }.map_err(|e| e.to_string())?;
    Ok((p.x, p.y))
}
pub fn foreground_handle() -> isize {
    unsafe { GetForegroundWindow().0 as isize }
}
pub fn initialize_dpi() {
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
}
pub struct ResourceMeter {
    last: Instant,
    cpu: u64,
}
impl Default for ResourceMeter {
    fn default() -> Self {
        Self {
            last: Instant::now(),
            cpu: cpu_time(),
        }
    }
}
impl ResourceMeter {
    pub fn sample(&mut self) -> (f64, f64) {
        let now = Instant::now();
        let cpu = cpu_time();
        let cores = std::thread::available_parallelism().map_or(1, |n| n.get());
        let percent = (cpu.saturating_sub(self.cpu) as f64 / 10_000_000.0)
            / now.duration_since(self.last).as_secs_f64()
            * 100.0
            / cores as f64;
        self.last = now;
        self.cpu = cpu;
        let mut m = PROCESS_MEMORY_COUNTERS {
            cb: size_of::<PROCESS_MEMORY_COUNTERS>() as u32,
            ..Default::default()
        };
        unsafe {
            let _ = K32GetProcessMemoryInfo(
                GetCurrentProcess(),
                &mut m,
                size_of::<PROCESS_MEMORY_COUNTERS>() as u32,
            );
        }
        (percent, m.WorkingSetSize as f64 / 1048576.0)
    }
}
fn cpu_time() -> u64 {
    unsafe {
        let mut a = FILETIME::default();
        let mut b = a;
        let mut c = a;
        let mut d = a;
        let _ = GetProcessTimes(GetCurrentProcess(), &mut a, &mut b, &mut c, &mut d);
        ((u64::from(c.dwHighDateTime) << 32) | u64::from(c.dwLowDateTime))
            + ((u64::from(d.dwHighDateTime) << 32) | u64::from(d.dwLowDateTime))
    }
}

pub fn own_foreground() -> bool {
    unsafe {
        let mut pid = 0;
        GetWindowThreadProcessId(GetForegroundWindow(), Some(&mut pid));
        pid == std::process::id()
    }
}
pub fn window_at(x: i32, y: i32) -> isize {
    unsafe { GetAncestor(WindowFromPoint(POINT { x, y }), GA_ROOT).0 as isize }
}
pub fn on_monitor(x: i32, y: i32) -> bool {
    use windows::Win32::Graphics::Gdi::*;
    unsafe {
        !MonitorFromPoint(POINT { x, y }, MONITOR_DEFAULTTONULL)
            .0
            .is_null()
    }
}
