//! Whether the Shhh app is open, so `shhh-cli` can tell the app's live account states from
//! states left over from an earlier run.
//!
//! The app writes `app.json` in the data folder when it starts its accounts and rewrites it every
//! few seconds; it removes it when it stops. A file that hasn't been rewritten for a while means
//! the app quit without cleaning up (a crash, a force quit).

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};

const FILE: &str = "app.json";
/// How often the app rewrites the file.
pub const BEAT: Duration = Duration::from_secs(5);
/// A file older than this is left over from an app that is gone.
pub const STALE_AFTER: u64 = 20;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Presence {
    pub pid: u32,
    pub version: String,
    pub started_at: u64,
    pub updated_at: u64,
    /// The Google Messages helper the app itself uses, which can differ from the CLI's.
    pub gm_helper: Option<String>,
}

fn path(dir: &Path) -> PathBuf {
    dir.join(FILE)
}

/// The running app, if there is one using this data folder. The heartbeat alone isn't enough:
/// macOS App Nap can hold the app's timers for longer than [`STALE_AFTER`]. So the app counts as
/// open when its MCP socket answers or its process is alive, and the heartbeat only decides when
/// neither can be checked.
pub fn read(dir: &Path) -> Option<Presence> {
    let file = std::fs::read(path(dir)).ok().and_then(|raw| serde_json::from_slice::<Presence>(&raw).ok());
    let socket = socket_answers(dir);
    match file {
        Some(p) => match (socket, pid_alive(p.pid)) {
            (true, _) | (_, Some(true)) => Some(p),
            (false, Some(false)) => None,
            (false, None) => fresh(p, shhh_core::now_unix()),
        },
        // An app from before app.json, or one whose file was removed: the socket still says so.
        None if socket => Some(Presence {
            pid: 0,
            version: String::new(),
            started_at: 0,
            updated_at: shhh_core::now_unix(),
            gm_helper: None,
        }),
        None => None,
    }
}

fn fresh(p: Presence, now: u64) -> Option<Presence> {
    (now.saturating_sub(p.updated_at) <= STALE_AFTER).then_some(p)
}

#[cfg(unix)]
fn socket_answers(dir: &Path) -> bool {
    std::os::unix::net::UnixStream::connect(dir.join("mcp.sock")).is_ok()
}

#[cfg(not(unix))]
fn socket_answers(_dir: &Path) -> bool {
    false
}

/// Whether a process with this id exists; `None` where that can't be asked.
#[cfg(unix)]
fn pid_alive(pid: u32) -> Option<bool> {
    let Ok(pid) = i32::try_from(pid) else { return Some(false) };
    if pid <= 0 {
        return Some(false);
    }
    // `kill -0` checks without sending anything (the crate forbids unsafe, so no libc call).
    let out = std::process::Command::new("kill")
        .args(["-0", &pid.to_string()])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .output()
        .ok()?;
    // "Operation not permitted" means it exists but belongs to someone else.
    Some(out.status.success() || String::from_utf8_lossy(&out.stderr).contains("not permitted"))
}

#[cfg(not(unix))]
fn pid_alive(_pid: u32) -> Option<bool> {
    None
}

fn write(dir: &Path, p: &Presence) {
    let tmp = dir.join(format!("{FILE}.tmp"));
    if let Ok(bytes) = serde_json::to_vec_pretty(p)
        && std::fs::write(&tmp, bytes).is_ok()
    {
        let _ = std::fs::rename(&tmp, path(dir));
    }
}

/// Says the app is running until the returned guard is dropped. Call from inside Tokio.
pub fn announce(dir: &Path) -> Guard {
    let started_at = shhh_core::now_unix();
    let base = Presence {
        pid: std::process::id(),
        version: crate::updater::current_version().to_owned(),
        started_at,
        updated_at: started_at,
        gm_helper: shhh_gm::helper::locate().map(|p| p.display().to_string()),
    };
    write(dir, &base);
    let d = dir.to_owned();
    let task = tokio::spawn(async move {
        let mut tick = tokio::time::interval(BEAT);
        loop {
            tick.tick().await;
            write(
                &d,
                &Presence {
                    updated_at: shhh_core::now_unix(),
                    ..base.clone()
                },
            );
        }
    });
    Guard {
        dir: dir.to_owned(),
        task,
    }
}

pub struct Guard {
    dir: PathBuf,
    task: tokio::task::JoinHandle<()>,
}

impl Drop for Guard {
    fn drop(&mut self) {
        self.task.abort();
        // Only remove our own file: a second app window may have taken over.
        if read(&self.dir).is_some_and(|p| p.pid == std::process::id()) {
            let _ = std::fs::remove_file(path(&self.dir));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn announces_and_clears() {
        let dir = tempfile::tempdir().unwrap();
        assert!(read(dir.path()).is_none());
        let g = announce(dir.path());
        let p = read(dir.path()).expect("app is running");
        assert_eq!(p.pid, std::process::id());
        // A live process counts as open however old its heartbeat (App Nap holds timers).
        assert!(fresh(p.clone(), p.updated_at + STALE_AFTER + 1).is_none());
        assert_eq!(pid_alive(std::process::id()), Some(true));
        drop(g);
        assert!(read(dir.path()).is_none());
    }
}
