#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    if let Err(error) = teamspeak_overlay::run() {
        eprintln!("{error}");
        std::process::exit(1);
    }
}
