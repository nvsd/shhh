//! The app's side: finds the keeper, starting it when it isn't running, and asks it things.

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;

use crate::proto::{Reply, Request, Wanted};

/// The socket's name in the data folder.
pub const SOCKET: &str = "auth.sock";

#[derive(Clone, Debug)]
pub struct Client {
    socket: PathBuf,
}

/// What a cookie lookup found.
#[derive(Clone, Debug)]
pub enum Cookies {
    Found { browser: String, cookies: BTreeMapRedacted, diag: Vec<String> },
    /// Not signed in anywhere yet. `default_browser`: the browser the page will open in.
    /// `diag`: one line per browser looked at (no values), for the caller's log.
    Missing { default_browser: Option<String>, problem: Option<String>, diag: Vec<String> },
}

/// Cookie values, kept out of `Debug`.
#[derive(Clone, PartialEq, Eq)]
pub struct BTreeMapRedacted(pub BTreeMap<String, String>);

impl std::fmt::Debug for BTreeMapRedacted {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_list().entries(self.0.keys()).finish()
    }
}

/// The `shhh-auth` program: `SHHH_AUTH_BIN`, next to this program, or on `PATH`.
pub fn locate() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("SHHH_AUTH_BIN").map(PathBuf::from).filter(|p| p.is_file()) {
        return Some(p);
    }
    if let Some(p) = std::env::current_exe().ok().and_then(|e| e.parent().map(|d| d.join("shhh-auth"))).filter(|p| p.is_file()) {
        return Some(p);
    }
    std::env::var_os("PATH")
        .and_then(|paths| std::env::split_paths(&paths).map(|d| d.join("shhh-auth")).find(|p| p.is_file()))
}

impl Client {
    /// The keeper for `data_dir`, started (and left running) when it isn't already. `None` when
    /// it can't be reached or started.
    pub fn connect(data_dir: &Path) -> Option<Client> {
        let c = Client { socket: data_dir.join(SOCKET) };
        match c.hello_full() {
            Ok(r) if r.build.as_deref() == Some(crate::BUILD) => return Some(c),
            // A keeper built from other code (an older Shhh): replace it.
            Ok(r) => c.retire(r.pid),
            Err(_) => {}
        }
        let bin = locate()?;
        let _ = std::fs::create_dir_all(data_dir);
        use std::os::unix::process::CommandExt;
        std::process::Command::new(bin)
            .arg("--socket")
            .arg(&c.socket)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            // Its own process group: it outlives the app, which is the point.
            .process_group(0)
            .spawn()
            .ok()?;
        let until = Instant::now() + Duration::from_secs(3);
        while Instant::now() < until {
            std::thread::sleep(Duration::from_millis(50));
            if c.hello().is_ok() {
                return Some(c);
            }
        }
        None
    }

    /// A keeper already listening at `socket`, without starting one.
    pub fn existing(socket: PathBuf) -> Option<Client> {
        let c = Client { socket };
        c.hello().ok().map(|_| c)
    }

    fn call(&self, req: &Request, timeout: Duration) -> Result<Reply, String> {
        let mut s = UnixStream::connect(&self.socket).map_err(|e| format!("shhh-auth isn't running: {e}"))?;
        s.set_read_timeout(Some(timeout)).ok();
        let mut line = serde_json::to_string(req).map_err(|e| e.to_string())?;
        line.push('\n');
        s.write_all(line.as_bytes()).map_err(|e| e.to_string())?;
        let mut reply = String::new();
        BufReader::new(s).read_line(&mut reply).map_err(|e| e.to_string())?;
        serde_json::from_str(&reply).map_err(|e| format!("shhh-auth answered oddly: {e}"))
    }

    fn ok(&self, req: &Request) -> Result<Reply, String> {
        let r = self.call(req, Duration::from_secs(60))?;
        if r.ok { Ok(r) } else { Err(r.error.unwrap_or_else(|| "shhh-auth refused".into())) }
    }

    fn hello_full(&self) -> Result<Reply, String> {
        self.call(&Request::Hello, Duration::from_secs(2))
    }

    /// Asks a keeper to exit, and makes sure it did (an old one doesn't know `quit`).
    fn retire(&self, pid: Option<u32>) {
        let _ = self.call(&Request::Quit, Duration::from_secs(2));
        for _ in 0..20 {
            std::thread::sleep(Duration::from_millis(50));
            if UnixStream::connect(&self.socket).is_err() {
                return;
            }
        }
        if let Some(pid) = pid.and_then(|p| i32::try_from(p).ok()).filter(|p| *p > 0) {
            // SAFETY: plain signal to a process id the keeper reported for itself.
            unsafe { libc::kill(pid, libc::SIGTERM) };
            std::thread::sleep(Duration::from_millis(200));
        }
        let _ = std::fs::remove_file(&self.socket);
    }

    /// The keeper's build id.
    pub fn build(&self) -> Option<String> {
        self.hello_full().ok().and_then(|r| r.build)
    }

    /// The keeper's protocol version.
    pub fn hello(&self) -> Result<u32, String> {
        let r = self.call(&Request::Hello, Duration::from_secs(2))?;
        Ok(r.version.unwrap_or(0))
    }

    pub fn get(&self, key: &str) -> Result<Option<Vec<u8>>, String> {
        let r = self.ok(&Request::Get { key: key.into() })?;
        match r.value {
            Some(v) => STANDARD.decode(v).map(Some).map_err(|e| e.to_string()),
            None => Ok(None),
        }
    }

    pub fn put(&self, key: &str, secret: &[u8]) -> Result<(), String> {
        self.ok(&Request::Put { key: key.into(), value: STANDARD.encode(secret) }).map(|_| ())
    }

    pub fn delete(&self, key: &str) -> Result<(), String> {
        self.ok(&Request::Delete { key: key.into() }).map(|_| ())
    }

    /// Looks for `wanted` in this computer's browsers. The first look may wait on a keychain
    /// prompt ("allow shhh-auth to read Chrome Safe Storage"), so allow it time.
    pub fn cookies(&self, wanted: &[Wanted]) -> Result<Cookies, String> {
        let r = self.call(&Request::Cookies { wanted: wanted.to_vec() }, Duration::from_secs(120))?;
        Ok(match (r.ok, r.cookies) {
            (true, Some(c)) => Cookies::Found { browser: r.browser.unwrap_or_default(), cookies: BTreeMapRedacted(c), diag: r.diag },
            (_, _) => Cookies::Missing { default_browser: r.browser, problem: r.error, diag: r.diag },
        })
    }

    /// Reads local-storage `keys` for `origin` from this computer's browsers (Discord's token).
    pub fn storage(&self, origin: &str, keys: &[String]) -> Result<Cookies, String> {
        let r = self.call(&Request::Storage { origin: origin.into(), keys: keys.to_vec() }, Duration::from_secs(120))?;
        Ok(match (r.ok, r.cookies) {
            (true, Some(c)) if !c.is_empty() => Cookies::Found { browser: r.browser.unwrap_or_default(), cookies: BTreeMapRedacted(c), diag: r.diag },
            (_, _) => Cookies::Missing { default_browser: r.browser, problem: r.error, diag: r.diag },
        })
    }
}
