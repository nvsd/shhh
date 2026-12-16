//! Logs for debugging: always to `<data dir>/logs/shhh.log`, and to stderr too when
//! `SHHH_LOG` is set (it also sets the filter, e.g. `SHHH_LOG=debug` or
//! `SHHH_LOG=shhh_discord=debug,info`). Logs never hold message text or secrets.

use std::fs::{File, OpenOptions};
use std::path::PathBuf;
use std::sync::Mutex;

use tracing_subscriber::EnvFilter;
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::util::SubscriberInitExt;

const MAX_BYTES: u64 = 5 * 1024 * 1024;

pub fn path() -> PathBuf {
    crate::backend::data_dir().join("logs").join("shhh.log")
}

/// Starts logging. `stderr` adds a copy on stderr when `SHHH_LOG` is set; the MCP server
/// passes false because its stdio is the protocol.
pub fn init(stderr: bool) {
    let filter = || EnvFilter::try_from_env("SHHH_LOG").unwrap_or_else(|_| EnvFilter::new("info"));
    let file = open();
    let file_layer = file.map(|f| {
        tracing_subscriber::fmt::layer()
            .with_ansi(false)
            .with_writer(Mutex::new(f))
            .with_filter(filter())
    });
    let err_layer = (stderr && std::env::var_os("SHHH_LOG").is_some())
        .then(|| tracing_subscriber::fmt::layer().with_writer(std::io::stderr).with_filter(filter()));
    let _ = tracing_subscriber::registry().with(file_layer).with(err_layer).try_init();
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
