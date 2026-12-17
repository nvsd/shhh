//! Bakes the Google sign-in client into the build from `.env.google` at the repo root (git
//! ignores it), so `cargo build` / `cargo run` need no exported variables. Variables already set
//! in the environment win. Lines look like `SHHH_GOOGLE_CLIENT_ID=…`, optionally with `export`
//! and quotes.

use std::path::PathBuf;

const KEYS: [&str; 3] = [
    "SHHH_GOOGLE_CLIENT_ID",
    "SHHH_GOOGLE_CLIENT_SECRET",
    "SHHH_GOOGLE_PROJECT",
];

fn main() {
    let manifest = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    let file = manifest.join("../../.env.google");
    println!("cargo:rerun-if-changed={}", file.display());
    for k in KEYS {
        println!("cargo:rerun-if-env-changed={k}");
    }
    let Ok(text) = std::fs::read_to_string(&file) else {
        return;
    };
    for line in text.lines() {
        let line = line.trim();
        let line = line.strip_prefix("export ").unwrap_or(line);
        let Some((k, v)) = line.split_once('=') else {
            continue;
        };
        let k = k.trim();
        let v = v.trim().trim_matches('"').trim_matches('\'');
        if KEYS.contains(&k) && !v.is_empty() && std::env::var_os(k).is_none() {
            println!("cargo:rustc-env={k}={v}");
        }
    }
}
