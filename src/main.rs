#![windows_subsystem = "windows"]
mod app;
slint::include_modules!();
fn main() {
    auto_click::platform::initialize_dpi();
    if let Err(e) = app::run() {
        auto_click::platform::error_dialog(&e.to_string());
    }
}
