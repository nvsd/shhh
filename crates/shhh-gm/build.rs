//! Builds the Go helper (`bridge/gm`) next to the Rust binaries, so `cargo build` produces a
//! runnable app. Needs Go (1.26+ or a Go that can fetch its toolchain). Without Go, the build
//! still succeeds and Google Messages reports that the helper is missing; set `SHHH_SKIP_GO=1`
//! to skip it on purpose.

use std::path::PathBuf;
use std::process::Command;

fn main() {
    let manifest = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    let src = manifest.join("../../bridge/gm");
    println!("cargo:rerun-if-changed={}", src.join("main.go").display());
    println!("cargo:rerun-if-changed={}", src.join("go.mod").display());
    println!("cargo:rerun-if-env-changed=SHHH_SKIP_GO");
    if std::env::var_os("SHHH_SKIP_GO").is_some_and(|v| !v.is_empty() && v != "0") {
        return;
    }
    // OUT_DIR is target/<profile>/build/shhh-gm-<hash>/out; the binaries sit in target/<profile>.
    let out = PathBuf::from(std::env::var("OUT_DIR").unwrap());
    let Some(bin_dir) = out.ancestors().nth(3) else { return };
    let exe = if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        "shhh-gm.exe"
    } else {
        "shhh-gm"
    };
    let target = bin_dir.join(exe);
    let mut cmd = Command::new("go");
    cmd.current_dir(&src)
        .args(["build", "-trimpath", "-o"])
        .arg(&target)
        .arg(".");
    if let (Ok(os), Ok(arch)) = (std::env::var("CARGO_CFG_TARGET_OS"), std::env::var("CARGO_CFG_TARGET_ARCH")) {
        let goos = match os.as_str() {
            "macos" => "darwin",
            other => other,
        };
        let goarch = match arch.as_str() {
            "x86_64" => "amd64",
            "aarch64" => "arm64",
            other => other,
        };
        cmd.env("GOOS", goos).env("GOARCH", goarch).env("CGO_ENABLED", "0");
    }
    match cmd.status() {
        Ok(s) if s.success() => {}
        Ok(s) => println!("cargo:warning=building the Google Messages helper failed ({s}); Google Messages won't connect"),
        Err(_) => println!("cargo:warning=Go isn't installed, so the Google Messages helper wasn't built"),
    }
}
