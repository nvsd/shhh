//! The keeper's side: answers requests on a Unix socket until it's killed.

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::Path;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;

use crate::proto::{Reply, Request};
use crate::{KEYCHAIN_SERVICE, PROTOCOL_VERSION, browsers, keychain};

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

pub fn answer(req: Request) -> Reply {
    match req {
        Request::Hello => Reply { version: Some(PROTOCOL_VERSION), pid: Some(std::process::id()), ..Reply::ok() },
        Request::Get { key } => match keychain::get(KEYCHAIN_SERVICE, &key) {
            Ok(v) => Reply { value: v.map(|v| STANDARD.encode(v)), ..Reply::ok() },
            Err(e) => Reply::err(e),
        },
        Request::Put { key, value } => match STANDARD.decode(value) {
            Ok(v) => keychain::put(KEYCHAIN_SERVICE, &key, &v).map_or_else(Reply::err, |()| Reply::ok()),
            Err(_) => Reply::err("value isn't base64"),
        },
        Request::Delete { key } => keychain::delete(KEYCHAIN_SERVICE, &key).map_or_else(Reply::err, |()| Reply::ok()),
        Request::Cookies { wanted } => match browsers::find(&wanted) {
            Ok(Some(f)) => Reply { cookies: Some(f.cookies), browser: Some(f.browser), ..Reply::ok() },
            Ok(None) => Reply { browser: browsers::default_browser(), ..Reply::ok() },
            Err(e) => Reply { browser: browsers::default_browser(), ..Reply::err(e) },
        },
    }
}
