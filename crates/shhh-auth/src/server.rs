//! The keeper's side: answers requests on a Unix socket until it's killed.

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Write};
use std::sync::Mutex;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::Path;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;

use crate::proto::{Reply, Request};
use crate::{KEYCHAIN_SERVICE, PROTOCOL_VERSION, VAULT_ACCOUNT, VAULT_SERVICE, browsers, keychain};

/// Listens on `socket` and serves forever. Returns early (Ok) when another keeper already
/// answers there.
pub fn serve(socket: &Path) -> std::io::Result<()> {
    if let Some(dir) = socket.parent() {
        std::fs::create_dir_all(dir)?;
    }
    if UnixStream::connect(socket).is_ok() {
        return Ok(());
    }
    let _ = std::fs::remove_file(socket);
    let listener = UnixListener::bind(socket)?;
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(socket, std::fs::Permissions::from_mode(0o600))?;
    }
    for conn in listener.incoming() {
        let Ok(conn) = conn else { continue };
        if !same_user(&conn) {
            continue;
        }
        std::thread::spawn(move || {
            let _ = handle(conn);
        });
    }
    Ok(())
}

/// Only this user's processes may ask (the socket's mode says so too).
fn same_user(conn: &UnixStream) -> bool {
    #[cfg(any(target_os = "macos", target_os = "freebsd", target_os = "openbsd"))]
    {
        use std::os::fd::AsRawFd;
        let (mut uid, mut gid) = (0, 0);
        // SAFETY: a valid socket fd and two out-pointers.
        let r = unsafe { libc::getpeereid(conn.as_raw_fd(), &mut uid, &mut gid) };
        // SAFETY: getuid has no preconditions.
        r == 0 && uid == unsafe { libc::getuid() }
    }
    #[cfg(not(any(target_os = "macos", target_os = "freebsd", target_os = "openbsd")))]
    {
        let _ = conn;
        true
    }
}

fn handle(conn: UnixStream) -> std::io::Result<()> {
    let mut out = conn.try_clone()?;
    for line in BufReader::new(conn).lines() {
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }
        let reply = match serde_json::from_str::<Request>(&line) {
            Ok(req) => answer(req),
            Err(e) => Reply::err(format!("bad request: {e}")),
        };
        let mut s = serde_json::to_string(&reply).unwrap_or_else(|_| r#"{"ok":false}"#.into());
        s.push('\n');
        out.write_all(s.as_bytes())?;
    }
    Ok(())
}

/// Every secret in one keychain item that only this keeper created, so macOS asks at most once
/// (when the keeper itself changes), never once per account. Values are base64.
type Vault = BTreeMap<String, String>;

static VAULT: Mutex<Option<Vault>> = Mutex::new(None);

fn load(slot: &mut Option<Vault>) -> Result<&mut Vault, String> {
    if slot.is_none() {
        let v = match keychain::get(VAULT_SERVICE, VAULT_ACCOUNT)? {
            Some(bytes) => serde_json::from_slice(&bytes).map_err(|e| format!("saved logins unreadable: {e}"))?,
            None => Vault::new(),
        };
        *slot = Some(v);
    }
    Ok(slot.as_mut().expect("loaded"))
}

fn save(v: &Vault) -> Result<(), String> {
    keychain::put(VAULT_SERVICE, VAULT_ACCOUNT, &serde_json::to_vec(v).map_err(|e| e.to_string())?)
}

fn get(key: &str) -> Result<Option<String>, String> {
    let mut slot = VAULT.lock().unwrap_or_else(|e| e.into_inner());
    let vault = load(&mut slot)?;
    if let Some(v) = vault.get(key) {
        return Ok(Some(v.clone()));
    }
    // Written by an older Shhh as its own item: move it in, once.
    match keychain::get(KEYCHAIN_SERVICE, key)? {
        Some(bytes) => {
            let b64 = STANDARD.encode(bytes);
            vault.insert(key.to_owned(), b64.clone());
            save(vault)?;
            Ok(Some(b64))
        }
        None => Ok(None),
    }
}

fn put(key: &str, b64: String) -> Result<(), String> {
    let mut slot = VAULT.lock().unwrap_or_else(|e| e.into_inner());
    let vault = load(&mut slot)?;
    vault.insert(key.to_owned(), b64);
    save(vault)
}

fn delete(key: &str) -> Result<(), String> {
    let mut slot = VAULT.lock().unwrap_or_else(|e| e.into_inner());
    let vault = load(&mut slot)?;
    if vault.remove(key).is_some() {
        save(vault)?;
    }
    // An older item of the same name goes too.
    let _ = keychain::delete(KEYCHAIN_SERVICE, key);
    Ok(())
}

pub fn answer(req: Request) -> Reply {
    match req {
        Request::Hello => Reply {
            version: Some(PROTOCOL_VERSION),
            pid: Some(std::process::id()),
            build: Some(crate::BUILD.to_owned()),
            ..Reply::ok()
        },
        Request::Quit => {
            std::thread::spawn(|| {
                std::thread::sleep(std::time::Duration::from_millis(100));
                std::process::exit(0);
            });
            Reply::ok()
        }
        Request::Get { key } => match get(&key) {
            Ok(v) => Reply { value: v, ..Reply::ok() },
            Err(e) => Reply::err(e),
        },
        Request::Put { key, value } => match STANDARD.decode(&value) {
            Ok(_) => put(&key, value).map_or_else(Reply::err, |()| Reply::ok()),
            Err(_) => Reply::err("value isn't base64"),
        },
        Request::Delete { key } => delete(&key).map_or_else(Reply::err, |()| Reply::ok()),
        Request::Cookies { wanted } => {
            // diag is one line per browser (never any value); the app writes it to its log.
            let mut diag = Vec::new();
            match browsers::find_logged(&wanted, &mut diag) {
                Ok(Some(f)) => Reply { cookies: Some(f.cookies), browser: Some(f.browser), diag, ..Reply::ok() },
                Ok(None) => Reply { browser: browsers::default_browser(), diag, ..Reply::ok() },
                Err(e) => Reply { browser: browsers::default_browser(), diag, ..Reply::err(e) },
            }
        }
        Request::Storage { origin, keys } => {
            let mut diag = Vec::new();
            match browsers::find_storage_logged(&origin, &keys, &mut diag) {
                Ok(Some(f)) => Reply { cookies: Some(f.cookies), browser: Some(f.browser), diag, ..Reply::ok() },
                Ok(None) => Reply { browser: browsers::default_browser(), diag, ..Reply::ok() },
                Err(e) => Reply { browser: browsers::default_browser(), diag, ..Reply::err(e) },
            }
        }
    }
}
