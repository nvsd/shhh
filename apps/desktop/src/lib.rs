//! Shhh: one feed that grows out of the MacBook notch (`notch`), over every way
//! you communicate, backed by the local sync engine.
//!
//! `cargo run -p shhh-app` opens Shhh on your real accounts (the backend in `live`).
//! `cargo run -p shhh-app -- --demo` opens it on sample data instead.
//! `cargo run -p shhh-app -- --snap target/notch.png --scene feed` renders one state
//! headless; `--list-scenes` names the scenes.

#![forbid(unsafe_code)]

use rune::{Key, KeyEvent};

pub mod backend;
pub mod browser;
pub mod browser_agent;
pub mod choices;
pub mod connectors;
pub mod directory;
pub mod harness;
pub mod discord_md;
pub mod later;
pub mod live;
pub mod logs;
pub mod mcp;
pub mod model;
pub mod notch;
pub mod ops;
pub mod plain;
pub mod plugins;
pub mod prepare;
pub mod presence;
pub mod privacy;
pub mod problems;
pub mod rank;
pub mod related;
pub mod sample;
pub mod sandbox;
pub mod single;
pub mod talk;
pub mod ui;
pub mod updater;
pub use shhh_sync::web_window;

/// Ctrl+N (`1`) or Ctrl+P (`-1`), the Emacs list keys. On macOS only, where Ctrl is not the
/// shortcut key; elsewhere Ctrl+N stays New message.
pub fn ctrl_np(ev: &KeyEvent) -> Option<i32> {
    if !cfg!(target_os = "macos") || !ev.mods.ctrl || ev.mods.cmd || ev.mods.alt || ev.mods.shift {
        return None;
    }
    let c = match &ev.key {
        Key::Command(c) => c.to_ascii_lowercase(),
        Key::Text(t) if t.chars().count() == 1 => t.chars().next()?.to_ascii_lowercase(),
        _ => return None,
    };
    match c {
        'n' | '\u{e}' => Some(1),
        'p' | '\u{10}' => Some(-1),
        _ => None,
    }
}
