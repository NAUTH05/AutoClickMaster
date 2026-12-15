//! Centralized, documented-API-only Windows foreground focus manager.
//!
//! Uses only documented Win32 APIs (`IsWindow`, `GetWindowThreadProcessId`, `IsIconic`,
//! `ShowWindowAsync`, `SetForegroundWindow`, `GetForegroundWindow`, `GetAncestor`).
//! Never uses undocumented APIs, simulated Alt-key tricks, `AttachThreadInput` hacks,
//! or permanent topmost windows to bypass Windows foreground restrictions.

use super::Target;
use crate::core::action::FocusConfig;
use std::{
    thread,
    time::{Duration, Instant},
};
use windows::Win32::UI::WindowsAndMessaging::*;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ActivationOutcome {
    AlreadyFocused,
    Activated { attempts: u32, elapsed_ms: u64 },
    Denied { attempts: u32, last_api_ok: bool },
    MinimizedBlocked,
    TargetUnavailable(String),
    Cancelled,
}

pub struct FocusManager;

impl FocusManager {
    /// Returns true if `target` (or a child/owned window whose root is `target`) is currently foreground.
    pub fn is_target_focused(target: &Target) -> bool {
        unsafe {
            let fg = GetForegroundWindow();
            if fg.0.is_null() {
                return false;
            }
            let h = target.hwnd();
            fg == h || GetAncestor(fg, GA_ROOT) == h
        }
    }

    /// Returns the root HWND of the current foreground window (0 if none).
    pub fn foreground_root() -> isize {
        unsafe {
            let fg = GetForegroundWindow();
            if fg.0.is_null() {
                0
            } else {
                let root = GetAncestor(fg, GA_ROOT);
                if root.0.is_null() {
                    fg.0 as isize
                } else {
                    root.0 as isize
                }
            }
        }
    }

    /// Non-blocking activation hint issued on the UI/caller thread during an explicit user-initiated
    /// Start or Resume action, while the application holds Windows foreground activation privileges.
    ///
    /// Never sleeps or blocks the UI thread. Returns `true` if `SetForegroundWindow` accepted the request.
    pub fn request_activation_hint(target: &Target, restore_minimized: bool) -> bool {
        if target.validate_identity().is_err() {
            return false;
        }
        if Self::is_target_focused(target) {
            return true;
        }
        let h = target.hwnd();
        unsafe {
            if IsIconic(h).as_bool() {
                if !restore_minimized {
                    return false;
                }
                let _ = ShowWindowAsync(h, SW_RESTORE);
            }
            let ok = SetForegroundWindow(h).as_bool();
            tracing::debug!(
                target_pid = target.pid,
                target_hwnd = target.handle,
                restore_minimized,
                set_fg_ok = ok,
                "issued non-blocking startup activation hint"
            );
            ok
        }
    }

    /// Worker-thread activation and asynchronous foreground verification with bounded retries,
    /// configurable timeout/cooldown/stabilization, and immediate cancellation support.
    pub fn activate_and_verify(
        target: &Target,
        cfg: &FocusConfig,
        is_cancelled: &dyn Fn() -> bool,
    ) -> ActivationOutcome {
        if is_cancelled() {
            return ActivationOutcome::Cancelled;
        }
        if let Err(e) = target.validate_identity() {
            return ActivationOutcome::TargetUnavailable(e);
        }
        if Self::is_target_focused(target) && !target.is_minimized() {
            return ActivationOutcome::AlreadyFocused;
        }

        let started = Instant::now();
        let timeout = Duration::from_millis(cfg.timeout_ms.max(200));
        let retry_interval = Duration::from_millis(cfg.cooldown_ms.clamp(50, 5_000));
        let max_attempts = cfg.max_attempts.max(1);
        let h = target.hwnd();
        let mut last_api_ok = false;

        for attempt in 1..=max_attempts {
            if is_cancelled() {
                return ActivationOutcome::Cancelled;
            }
            if let Err(e) = target.validate_identity() {
                return ActivationOutcome::TargetUnavailable(e);
            }

            let minimized = unsafe { IsIconic(h).as_bool() };
            if minimized {
                if !cfg.restore_minimized {
                    tracing::warn!(
                        target_pid = target.pid,
                        target_hwnd = target.handle,
                        "activation blocked because target is minimized and restore_minimized=false"
                    );
                    return ActivationOutcome::MinimizedBlocked;
                }
                let _ = unsafe { ShowWindowAsync(h, SW_RESTORE) };
                // Brief non-busy wait for Windows to un-minimize before requesting foreground.
                let unmin_deadline =
                    (Instant::now() + Duration::from_millis(120)).min(started + timeout);
                while unsafe { IsIconic(h).as_bool() } && Instant::now() < unmin_deadline {
                    if is_cancelled() {
                        return ActivationOutcome::Cancelled;
                    }
                    thread::sleep(Duration::from_millis(15));
                }
            }

            last_api_ok = unsafe { SetForegroundWindow(h).as_bool() };
            tracing::debug!(
                attempt,
                max_attempts,
                target_pid = target.pid,
                target_hwnd = target.handle,
                set_fg_ok = last_api_ok,
                "requested foreground activation"
            );

            // Asynchronously verify that Windows actually promoted the target to foreground.
            let verify_deadline = (Instant::now() + retry_interval).min(started + timeout);
            loop {
                if is_cancelled() {
                    return ActivationOutcome::Cancelled;
                }
                if let Err(e) = target.validate_identity() {
                    return ActivationOutcome::TargetUnavailable(e);
                }
                if Self::is_target_focused(target) && !unsafe { IsIconic(h).as_bool() } {
                    // Target is foreground — run stabilization wait and verify focus holds.
                    if cfg.stabilize_ms > 0 {
                        let stab_end = Instant::now() + Duration::from_millis(cfg.stabilize_ms);
                        while Instant::now() < stab_end {
                            if is_cancelled() {
                                return ActivationOutcome::Cancelled;
                            }
                            let rem = stab_end.saturating_duration_since(Instant::now());
                            thread::sleep(rem.min(Duration::from_millis(15)));
                        }
                    }
                    if Self::is_target_focused(target) && !unsafe { IsIconic(h).as_bool() } {
                        let elapsed_ms = started.elapsed().as_millis() as u64;
                        tracing::info!(
                            attempt,
                            elapsed_ms,
                            target_pid = target.pid,
                            target_hwnd = target.handle,
                            "target foreground activation verified"
                        );
                        return ActivationOutcome::Activated {
                            attempts: attempt,
                            elapsed_ms,
                        };
                    }
                    // Lost focus during stabilization; continue retry loop.
                    break;
                }
                if Instant::now() >= verify_deadline {
                    break;
                }
                thread::sleep(Duration::from_millis(15));
            }

            if started.elapsed() >= timeout {
                tracing::warn!(
                    attempt,
                    last_api_ok,
                    target_pid = target.pid,
                    target_hwnd = target.handle,
                    "foreground activation timed out / denied by Windows"
                );
                return ActivationOutcome::Denied {
                    attempts: attempt,
                    last_api_ok,
                };
            }
        }

        tracing::warn!(
            attempts = max_attempts,
            last_api_ok,
            target_pid = target.pid,
            target_hwnd = target.handle,
            "foreground activation denied after bounded attempts"
        );
        ActivationOutcome::Denied {
            attempts: max_attempts,
            last_api_ok,
        }
    }
}
