//! # windows_native: schnellui's Windows integration on one page
//!
//! Windows only. See `native.rs` for the tour; other targets build a stub
//! that says so and exits.

// A release build is a GUI program: started from Explorer or the Start menu
// it opens no console window. `platform::attach_parent_console` then borrows
// the console of a terminal that started it, so `--help` and errors still
// print there. Debug builds keep the console subsystem.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

#[cfg(windows)]
mod native;

#[cfg(windows)]
fn main() -> std::process::ExitCode {
    native::main()
}

#[cfg(not(windows))]
fn main() -> std::process::ExitCode {
    eprintln!("windows_native shows schnellui's Windows integration and runs on Windows only");
    std::process::ExitCode::FAILURE
}
