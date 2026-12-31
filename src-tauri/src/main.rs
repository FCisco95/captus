#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    // `captus shot` and the like: answer on the command line instead of starting the app.
    if let Some(code) = captus_lib::agent::command() {
        std::process::exit(code);
    }
    captus_lib::run()
}
