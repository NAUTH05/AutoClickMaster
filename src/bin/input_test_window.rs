#![windows_subsystem = "windows"]
fn main() {
    if let Err(e) = auto_click::platform::test_window::run() {
        eprintln!("{e}");
    }
}
