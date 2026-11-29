// No console window next to the app on Windows in release builds.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    // Started by ssh to ask the running app a question.
    if let Some(code) = urdr_studio_desktop::askpass() {
        std::process::exit(code);
    }
    urdr_studio_desktop::run();
}
