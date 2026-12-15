//! All unsafe Win32 interaction lives in this module tree. Handles never enter persisted profiles.
mod focus;
mod hooks;
mod input;
mod target;
pub mod test_window;
use crate::core::action::AppResult;
pub use focus::*;
pub use hooks::*;
pub use input::*;
use std::{os::windows::ffi::OsStrExt, path::Path};
pub use target::*;
use windows::{
    Win32::Storage::FileSystem::{MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH, MoveFileExW},
    core::PCWSTR,
};
pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}
pub fn error_dialog(message: &str) {
    use windows::{
        Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MB_OK, MessageBoxW},
        core::w,
    };
    let text = wide(message);
    unsafe {
        MessageBoxW(
            None,
            PCWSTR(text.as_ptr()),
            w!("AUTO_CLICK"),
            MB_ICONERROR | MB_OK,
        );
    }
}
pub fn replace_file(from: &Path, to: &Path) -> AppResult<()> {
    let a: Vec<u16> = from.as_os_str().encode_wide().chain(Some(0)).collect();
    let b: Vec<u16> = to.as_os_str().encode_wide().chain(Some(0)).collect();
    // Both NUL-terminated buffers outlive this synchronous call.
    unsafe {
        MoveFileExW(
            PCWSTR(a.as_ptr()),
            PCWSTR(b.as_ptr()),
            MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
        )
    }
    .map_err(|e| e.to_string())
}
