//! Shhh Browser: CEF in a frameless window that drops out of the MacBook's notch, at half, most
//! or all of the screen. Shhh starts it when you browse and drives it over stdin
//! ([`wire`]); put away for a while, it quits.
//!
//! macOS only for now: the window is AppKit's.

#![cfg_attr(not(target_os = "macos"), allow(dead_code))]

mod layout;
mod machine;
mod wire;

#[cfg(target_os = "macos")]
mod engine;
#[cfg(target_os = "macos")]
mod mac;

fn main() {
    #[cfg(target_os = "macos")]
    mac::main();
    #[cfg(not(target_os = "macos"))]
    {
        eprintln!("Shhh Browser runs on macOS only, for now.");
        std::process::exit(1);
    }
}
