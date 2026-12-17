//! The `shhh-gm` child process and its JSON-lines protocol.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, Command};
use tokio::sync::{mpsc, oneshot};

/// Something the helper said without being asked.
#[derive(Clone, Debug)]
pub struct HelperEvent {
    pub event: String,
    pub data: Value,
}

type Pending = Arc<Mutex<HashMap<i64, oneshot::Sender<Result<Value, String>>>>>;

struct Inner {
    stdin: tokio::sync::Mutex<ChildStdin>,
    pending: Pending,
    next: AtomicI64,
    _child: Mutex<Child>,
}

/// A running helper. Cloning shares the process; it stops when the last clone is dropped.
#[derive(Clone)]
pub struct Helper(Arc<Inner>);

#[derive(Debug)]
pub enum SpawnError {
    NotFound,
    Io(std::io::Error),
}

impl std::fmt::Display for SpawnError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SpawnError::NotFound => f.write_str(
                "The Google Messages helper (shhh-gm) isn't installed next to Shhh. Build it with Go \
                 (cargo build does this when Go is installed) or set SHHH_GM_BIN.",
            ),
            SpawnError::Io(e) => write!(f, "couldn't start the Google Messages helper: {e}"),
        }
    }
}

impl std::error::Error for SpawnError {}

/// Where the helper binary is: `SHHH_GM_BIN`, next to the running executable (or one level up,
/// for test binaries in `target/<profile>/deps`), or on `PATH`.
pub fn locate() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("SHHH_GM_BIN") {
        return Some(PathBuf::from(p));
    }
    let name = if cfg!(windows) { "shhh-gm.exe" } else { "shhh-gm" };
    if let Ok(exe) = std::env::current_exe() {
        for dir in exe.ancestors().skip(1).take(2) {
            let p = dir.join(name);
            if p.is_file() {
                return Some(p);
            }
        }
    }
    std::env::var_os("PATH").and_then(|paths| {
        std::env::split_paths(&paths)
            .map(|d| d.join(name))
            .find(|p| p.is_file())
    })
}

impl Helper {
    pub async fn spawn() -> Result<(Helper, mpsc::Receiver<HelperEvent>), SpawnError> {
        let bin = locate().ok_or(SpawnError::NotFound)?;
        let mut child = Command::new(bin)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .map_err(SpawnError::Io)?;
        let stdin = child.stdin.take().expect("piped");
        let stdout = child.stdout.take().expect("piped");
        let stderr = child.stderr.take().expect("piped");
        let pending: Pending = Arc::default();
        let (tx, rx) = mpsc::channel(1024);

        let p = pending.clone();
        tokio::spawn(async move {
            let mut lines = BufReader::new(stdout).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                let Ok(v) = serde_json::from_str::<Value>(&line) else {
                    tracing::warn!("shhh-gm wrote a line that isn't JSON");
                    continue;
                };
                if let Some(id) = v["id"].as_i64() {
                    let reply = match v.get("error").and_then(Value::as_str) {
                        Some(e) => Err(e.to_owned()),
                        None => Ok(v["result"].clone()),
                    };
                    if let Some(waiter) = p.lock().unwrap().remove(&id) {
                        let _ = waiter.send(reply);
                    }
                } else if let Some(event) = v["event"].as_str() {
                    let ev = HelperEvent { event: event.to_owned(), data: v["data"].clone() };
                    if tx.send(ev).await.is_err() {
                        break;
                    }
                }
            }
            // The helper is gone: fail every call still waiting.
            for (_, w) in p.lock().unwrap().drain() {
                let _ = w.send(Err("the Google Messages helper stopped".into()));
            }
        });
        tokio::spawn(async move {
            let mut lines = BufReader::new(stderr).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                let lower = line.to_ascii_lowercase();
                if lower.contains("err")
                    || lower.contains("fail")
                    || lower.contains("warn")
                    || lower.contains("logout")
                    || lower.contains("unpair")
                    || lower.contains("disconnect")
                    || lower.contains("401")
                    || lower.contains("403")
                {
                    tracing::warn!(target: "shhh_gm::helper", "{line}");
                } else {
                    tracing::debug!(target: "shhh_gm::helper", "{line}");
                }
            }
        });

        Ok((
            Helper(Arc::new(Inner {
                stdin: tokio::sync::Mutex::new(stdin),
                pending,
                next: AtomicI64::new(1),
                _child: Mutex::new(child),
            })),
            rx,
        ))
    }

    /// One request and its reply. Pairing waits can take minutes; everything else is quick.
    pub async fn call(&self, method: &str, params: Value) -> Result<Value, String> {
        let id = self.0.next.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = oneshot::channel();
        self.0.pending.lock().unwrap().insert(id, tx);
        let mut line = serde_json::to_vec(&json!({ "id": id, "method": method, "params": params }))
            .map_err(|e| e.to_string())?;
        line.push(b'\n');
        {
            let mut stdin = self.0.stdin.lock().await;
            if let Err(e) = stdin.write_all(&line).await {
                self.0.pending.lock().unwrap().remove(&id);
                return Err(format!("the Google Messages helper isn't running: {e}"));
            }
            let _ = stdin.flush().await;
        }
        let timeout = if method.starts_with("login") || method == "start" { 600 } else { 120 };
        match tokio::time::timeout(Duration::from_secs(timeout), rx).await {
            Ok(Ok(r)) => r,
            Ok(Err(_)) => Err("the Google Messages helper stopped".into()),
            Err(_) => {
                self.0.pending.lock().unwrap().remove(&id);
                Err(format!("the Google Messages helper didn't answer {method}"))
            }
        }
    }
}
