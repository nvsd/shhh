//! Logs for debugging: always to `<data dir>/logs/shhh.log`, and to stderr too when
//! `SHHH_LOG` is set. It also sets the filter: a bare level (`SHHH_LOG=debug`) applies to
//! Shhh's own crates only, with everything else (h2, hyper, rustls, …) kept at info; any
//! directive (`SHHH_LOG=shhh_discord=debug,info`, or `SHHH_LOG=debug,h2=debug` for the
//! frames too) is used as written. Logs never hold message text or secrets.

use std::fs::{File, OpenOptions};
use std::path::PathBuf;
use std::sync::Mutex;

use tracing_subscriber::EnvFilter;
use tracing_subscriber::filter::LevelFilter;
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::util::SubscriberInitExt;

const MAX_BYTES: u64 = 5 * 1024 * 1024;

pub fn path() -> PathBuf {
    crate::backend::data_dir().join("logs").join("shhh.log")
}

/// Starts logging. `stderr` adds a copy on stderr when `SHHH_LOG` is set; the MCP server
/// passes false because its stdio is the protocol.
pub fn init(stderr: bool) {
    let spec = directives(std::env::var("SHHH_LOG").ok().as_deref());
    let filter = || EnvFilter::try_new(&spec).unwrap_or_else(|_| EnvFilter::new("info"));
    let file = open();
    let file_layer = file.map(|f| {
        tracing_subscriber::fmt::layer()
            .with_ansi(false)
            .with_writer(Mutex::new(f))
            .with_filter(filter())
    });
    let err_layer = (stderr && std::env::var_os("SHHH_LOG").is_some())
        .then(|| tracing_subscriber::fmt::layer().with_writer(std::io::stderr).with_filter(filter()));
    let _ = tracing_subscriber::registry().with(file_layer).with(err_layer).with(crate::problems::Catch).try_init();
    install_panic_hook();
}

/// Writes any panic on any thread (UI or background Tokio worker) into `shhh.log`.
fn install_panic_hook() {
    let prev = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let thread = std::thread::current().name().unwrap_or("unnamed").to_owned();
        let loc = info
            .location()
            .map(|l| format!("{}:{}:{}", l.file(), l.line(), l.column()))
            .unwrap_or_else(|| "unknown".into());
        let msg = info
            .payload()
            .downcast_ref::<&str>()
            .copied()
            .or_else(|| info.payload().downcast_ref::<String>().map(String::as_str))
            .unwrap_or("<non-string panic>");
        tracing::error!(%thread, %loc, %msg, "PANIC");
        prev(info);
    }));
}

/// The filter `SHHH_LOG` asks for. A bare level is for Shhh's crates (every target starting
/// with `shhh`); other crates stay at info, or go quieter if the level is.
pub fn directives(var: Option<&str>) -> String {
    let v = var.map(str::trim).unwrap_or("");
    if v.is_empty() {
        return "info".into();
    }
    match v.parse::<LevelFilter>() {
        Ok(level) if !v.contains('=') => {
            let rest = if level > LevelFilter::INFO { LevelFilter::INFO } else { level };
            format!("{rest},shhh={level}").to_lowercase()
        }
        _ => v.to_owned(),
    }
}

fn open() -> Option<File> {
    let p = path();
    std::fs::create_dir_all(p.parent()?).ok()?;
    // One old file is kept beside the current one.
    if std::fs::metadata(&p).map(|m| m.len() > MAX_BYTES).unwrap_or(false) {
        let _ = std::fs::rename(&p, p.with_extension("log.1"));
    }
    OpenOptions::new().create(true).append(true).open(&p).ok()
}

/// The last `n` lines of the log.
pub fn tail(n: usize) -> String {
    let text = std::fs::read_to_string(path()).unwrap_or_default();
    let lines: Vec<&str> = text.lines().collect();
    lines[lines.len().saturating_sub(n)..].join("\n")
}

use tracing_subscriber::Layer as _;

#[cfg(test)]
mod tests {
    use super::directives;

    #[test]
    fn a_bare_level_is_for_shhh_only() {
        assert_eq!(directives(None), "info");
        assert_eq!(directives(Some("debug")), "info,shhh=debug");
        assert_eq!(directives(Some("TRACE")), "info,shhh=trace");
        assert_eq!(directives(Some("warn")), "warn,shhh=warn");
        assert_eq!(directives(Some("shhh_discord=debug,info")), "shhh_discord=debug,info");
        assert_eq!(directives(Some("debug,h2=debug")), "debug,h2=debug");
    }
}
