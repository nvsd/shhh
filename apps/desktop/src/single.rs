//! One Shhh per data folder. Two apps on the same folder would each run the whole sync engine:
//! two Google Messages helpers on one pairing, every Gmail and agent read done twice.
//!
//! The app holds an OS lock on `app.lock` in the data folder for as long as it runs (the OS
//! drops it when the process ends, crash or not). A second launch finds the lock taken, asks the
//! running app to bring its window forward through `show.sock`, and exits.

use std::fs::{File, OpenOptions, TryLockError};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::Duration;

static LOCK: OnceLock<File> = OnceLock::new();

fn show_path(dir: &Path) -> PathBuf {
    dir.join("show.sock")
}

/// Takes the data folder for this process. `false` means another Shhh already has it.
pub fn claim(dir: &Path) -> bool {
    let _ = std::fs::create_dir_all(dir);
    let file = match OpenOptions::new().create(true).truncate(false).read(true).write(true).open(dir.join("app.lock")) {
        Ok(f) => f,
        // Can't even make the file: don't stop the app over it.
        Err(e) => {
            tracing::warn!(error = %e, "couldn't open app.lock; not checking for another Shhh");
            return true;
        }
    };
    match file.try_lock() {
        Ok(()) => {
            let _ = file.set_len(0);
            let _ = writeln!(&file, "{}", std::process::id());
            let _ = LOCK.set(file);
            true
        }
        Err(TryLockError::WouldBlock) => false,
        Err(TryLockError::Error(e)) => {
            tracing::warn!(error = %e, "couldn't lock app.lock; not checking for another Shhh");
            true
        }
    }
}

/// Asks the running app to come forward. It may still be starting, so this tries for a few
/// seconds before giving up.
#[cfg(unix)]
pub fn hand_off(dir: &Path) {
    let path = show_path(dir);
    for _ in 0..30 {
        if let Ok(mut s) = std::os::unix::net::UnixStream::connect(&path) {
            let _ = s.write_all(b"show\n");
            return;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

#[cfg(not(unix))]
pub fn hand_off(_dir: &Path) {}

/// Run by the app that holds the lock: calls `show` whenever a second launch knocks.
#[cfg(unix)]
pub fn listen(dir: &Path, show: impl Fn() + Send + 'static) {
    let path = show_path(dir);
    // Only the lock holder gets here, so anything at this path is left over from a crash.
    let _ = std::fs::remove_file(&path);
    let listener = match tokio::net::UnixListener::bind(&path) {
        Ok(l) => l,
        Err(e) => {
            tracing::warn!(error = %e, path = %path.display(), "couldn't listen for second launches");
            return;
        }
    };
    tokio::spawn(async move {
        loop {
            match listener.accept().await {
                Ok(_) => show(),
                Err(_) => tokio::time::sleep(Duration::from_secs(1)).await,
            }
        }
    });
}

#[cfg(not(unix))]
pub fn listen(_dir: &Path, _show: impl Fn() + Send + 'static) {}
