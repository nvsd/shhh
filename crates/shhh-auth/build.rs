//! Stamps a build id from this crate's sources, so an app can tell a keeper built from other
//! code (and restart it) from one it can keep talking to.
use std::hash::{Hash, Hasher};

fn main() {
    let mut files: Vec<_> = std::fs::read_dir("src").unwrap().filter_map(|e| e.ok()).map(|e| e.path()).collect();
    files.sort();
    let mut h = std::collections::hash_map::DefaultHasher::new();
    for f in &files {
        println!("cargo:rerun-if-changed={}", f.display());
        std::fs::read(f).unwrap_or_default().hash(&mut h);
    }
    println!("cargo:rustc-env=SHHH_AUTH_BUILD={:016x}", h.finish());
}
