//! Reads cookies from the browsers on this computer, the default one first.
//!
//! Chromium browsers (Chrome, Arc, Brave, Edge, Dia, Vivaldi, Chromium, Comet) keep cookies in
//! SQLite, encrypted with a key stored in the keychain ("Chrome Safe Storage" and so on); the
//! first read asks the person to allow it once. Firefox (and Zen) keep them in plain SQLite.
//! Safari's file needs Full Disk Access, which Shhh doesn't ask for, so Safari is only read
//! when that happens to be granted.
//!
//! Databases are copied (with their WAL) before reading, so a running browser is never touched.
//! Cookie values are returned to the caller and never logged.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::proto::Wanted;

/// Cookies found in one browser, with every required one present.
#[derive(Clone, PartialEq, Eq)]
pub struct Found {
    pub browser: String,
    pub cookies: BTreeMap<String, String>,
}

impl std::fmt::Debug for Found {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Found")
            .field("browser", &self.browser)
            .field("names", &self.cookies.keys().collect::<Vec<_>>())
            .finish()
    }
}

#[derive(Clone, Debug)]
enum Kind {
    /// `dir` under the app-support folder; `key_service`: its keychain item.
    Chromium { dir: &'static str, key_service: &'static str },
    /// Folder holding the profiles.
    Firefox { dir: &'static str },
    Safari,
}

#[derive(Clone, Debug)]
struct Browser {
    name: &'static str,
    /// macOS bundle ids that make it the default.
    bundle_ids: &'static [&'static str],
    kind: Kind,
}

fn known() -> Vec<Browser> {
    use Kind::*;
    let mut v = vec![
        Browser { name: "Chrome", bundle_ids: &["com.google.chrome"], kind: Chromium { dir: "Google/Chrome", key_service: "Chrome Safe Storage" } },
        Browser { name: "Arc", bundle_ids: &["company.thebrowser.browser"], kind: Chromium { dir: "Arc/User Data", key_service: "Arc Safe Storage" } },
        Browser { name: "Dia", bundle_ids: &["company.thebrowser.dia"], kind: Chromium { dir: "Dia/User Data", key_service: "Dia Safe Storage" } },
        Browser { name: "Brave", bundle_ids: &["com.brave.browser"], kind: Chromium { dir: "BraveSoftware/Brave-Browser", key_service: "Brave Safe Storage" } },
        Browser { name: "Edge", bundle_ids: &["com.microsoft.edgemac"], kind: Chromium { dir: "Microsoft Edge", key_service: "Microsoft Edge Safe Storage" } },
        Browser { name: "Vivaldi", bundle_ids: &["com.vivaldi.vivaldi"], kind: Chromium { dir: "Vivaldi", key_service: "Vivaldi Safe Storage" } },
        Browser { name: "Comet", bundle_ids: &["ai.perplexity.comet"], kind: Chromium { dir: "Comet", key_service: "Comet Safe Storage" } },
        Browser { name: "Chromium", bundle_ids: &["org.chromium.chromium"], kind: Chromium { dir: "Chromium", key_service: "Chromium Safe Storage" } },
        Browser { name: "Firefox", bundle_ids: &["org.mozilla.firefox", "org.mozilla.firefoxdeveloperedition", "org.mozilla.nightly"], kind: Firefox { dir: "Firefox/Profiles" } },
        Browser { name: "Zen", bundle_ids: &["app.zen-browser.zen"], kind: Firefox { dir: "zen/Profiles" } },
    ];
    if cfg!(target_os = "macos") {
        v.push(Browser { name: "Safari", bundle_ids: &["com.apple.safari"], kind: Safari });
    }
    v
}

fn home() -> Option<PathBuf> {
    std::env::var_os("HOME").map(PathBuf::from)
}

/// Where browsers keep their data: `~/Library/Application Support` on macOS, `~/.config` on
/// Linux (Firefox: `~/.mozilla`).
fn app_support() -> Option<PathBuf> {
    let h = home()?;
    Some(if cfg!(target_os = "macos") { h.join("Library/Application Support") } else { h.join(".config") })
}

/// The default web browser's bundle id (macOS), lowercased.
pub fn default_browser_id() -> Option<String> {
    if !cfg!(target_os = "macos") {
        return None;
    }
    let plist = home()?.join("Library/Preferences/com.apple.LaunchServices/com.apple.launchservices.secure.plist");
    let out = std::process::Command::new("/usr/bin/plutil")
        .args(["-convert", "json", "-o", "-"])
        .arg(&plist)
        .output()
        .ok()?;
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).ok()?;
    v["LSHandlers"].as_array()?.iter().find_map(|h| {
        (h["LSHandlerURLScheme"].as_str()? == "https")
            .then(|| h["LSHandlerRoleAll"].as_str().map(str::to_lowercase))
            .flatten()
    })
}

/// The default browser's name, when Shhh knows it.
pub fn default_browser() -> Option<String> {
    let id = default_browser_id()?;
    known().into_iter().find(|b| b.bundle_ids.contains(&id.as_str())).map(|b| b.name.to_owned())
}

/// Looks through the default browser, then every other one, for `wanted`. The first browser
/// holding every required cookie wins. `Ok(None)`: nobody is signed in yet. `diag` gathers one
/// line per browser looked at (never any value), for the app's log.
pub fn find(wanted: &[Wanted]) -> Result<Option<Found>, String> {
    let mut diag = Vec::new();
    find_logged(wanted, &mut diag)
}

/// `find`, collecting a per-browser log line into `diag`.
pub fn find_logged(wanted: &[Wanted], diag: &mut Vec<String>) -> Result<Option<Found>, String> {
    let mut browsers = known();
    if let Some(id) = default_browser_id()
        && let Some(i) = browsers.iter().position(|b| b.bundle_ids.contains(&id.as_str()))
    {
        let b = browsers.remove(i);
        browsers.insert(0, b);
    }
    let mut problems = Vec::new();
    for b in browsers {
        match read(&b, wanted, diag) {
            Ok(Some(cookies)) => return Ok(Some(Found { browser: b.name.to_owned(), cookies })),
            Ok(None) => {}
            Err(e) => problems.push(format!("{}: {e}", b.name)),
        }
    }
    // Problems only matter when nothing was found anywhere; say what stood in the way.
    if problems.is_empty() { Ok(None) } else { Err(problems.join("; ")) }
}

/// Every wanted cookie this browser has, or `None` when a required one is missing. A browser
/// that held an encrypted required cookie but couldn't decrypt it (keychain unavailable, decrypt
/// failed) is an error, not a silent miss, so the reason reaches the person instead of a
/// forever "not signed in".
fn read(b: &Browser, wanted: &[Wanted], diag: &mut Vec<String>) -> Result<Option<BTreeMap<String, String>>, String> {
    let rows = match &b.kind {
        Kind::Chromium { dir, key_service } => {
            let Some(root) = app_support().map(|p| p.join(dir)) else { return Ok(None) };
            if !root.is_dir() {
                return Ok(None);
            }
            let (rows, stats) = match chromium_rows(&root, key_service, wanted) {
                Ok(v) => v,
                Err(e) => {
                    diag.push(format!("{}: {e}", b.name));
                    return Err(e);
                }
            };
            diag.push(format!("{}: {}", b.name, stats.summary(key_service)));
            if let Some(reason) = stats.blocked() {
                return Err(reason);
            }
            rows
        }
        Kind::Firefox { dir } => {
            let root = if cfg!(target_os = "macos") {
                app_support().map(|p| p.join(dir))
            } else {
                home().map(|h| h.join(".mozilla/firefox"))
            };
            let Some(root) = root else { return Ok(None) };
            if !root.is_dir() {
                return Ok(None);
            }
            let rows = match firefox_rows(&root, wanted) {
                Ok(v) => v,
                Err(e) => {
                    diag.push(format!("{}: {e}", b.name));
                    return Err(e);
                }
            };
            diag.push(format!("{}: {} cookie rows", b.name, rows.len()));
            rows
        }
        Kind::Safari => safari_rows(wanted)?,
    };
    Ok(pick(rows, wanted))
}

/// What one Chromium browser's cookie read ran into (no values): how many profiles held a
/// cookie database, how many rows matched the wanted names before decryption, the keychain
/// outcome, and how decryption went.
#[derive(Default)]
struct ChromeStats {
    profiles_with_db: usize,
    matched: usize,
    plain: usize,
    needed_key: bool,
    keychain: Option<String>,
    decrypt_ok: usize,
    decrypt_fail: usize,
}

impl ChromeStats {
    fn summary(&self, service: &str) -> String {
        let key = match (&self.keychain, self.needed_key) {
            (Some(k), _) => k.as_str(),
            (None, true) => "not read",
            (None, false) => "not needed",
        };
        format!(
            "{} profile db(s), {} matched row(s) ({} plain), keychain \"{service}\" {key}, decrypted {}/{}",
            self.profiles_with_db,
            self.matched,
            self.plain,
            self.decrypt_ok,
            self.decrypt_ok + self.decrypt_fail,
        )
    }

    /// A reason to surface when rows matched but nothing usable came out.
    fn blocked(&self) -> Option<String> {
        if self.matched > self.plain && self.decrypt_ok == 0 {
            if self.keychain.as_deref().is_some_and(|k| k != "ok") {
                return Some(format!(
                    "signed in, but reading the browser's encryption key from the keychain failed ({}). Allow it when macOS asks, then try again.",
                    self.keychain.as_deref().unwrap_or("unknown")
                ));
            }
            if self.decrypt_fail > 0 {
                return Some(format!("signed in, but couldn't decrypt {} cookie(s) from this browser", self.decrypt_fail));
            }
        }
        None
    }
}

/// One cookie as a browser stored it.
#[derive(Clone)]
pub struct Row {
    pub host: String,
    pub name: String,
    pub value: String,
    /// Unix seconds, `0` for a session cookie.
    pub expires: i64,
}

/// Does a cookie set for `host` reach `domain`? Either may carry a leading dot.
pub fn domain_matches(host: &str, domain: &str) -> bool {
    let h = host.trim_start_matches('.').to_ascii_lowercase();
    let d = domain.trim_start_matches('.').to_ascii_lowercase();
    h == d || d.ends_with(&format!(".{h}")) || h.ends_with(&format!(".{d}"))
}

/// A wanted name ending in `*` matches every cookie starting with the rest (chunked cookies
/// such as `__Secure-next-auth.session-token.0` and `.1`).
pub fn name_matches(name: &str, wanted: &str) -> bool {
    match wanted.strip_suffix('*') {
        Some(prefix) => name.starts_with(prefix),
        None => name == wanted,
    }
}

/// The best row for each wanted cookie: right domain (exact host first), not expired, latest
/// expiry. `None` when a required one is missing.
pub fn pick(rows: Vec<Row>, wanted: &[Wanted]) -> Option<BTreeMap<String, String>> {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64);
    let mut out = BTreeMap::new();
    for w in wanted {
        let exact = |r: &Row| r.host.trim_start_matches('.').eq_ignore_ascii_case(w.domain.trim_start_matches('.'));
        let live: Vec<&Row> = rows
            .iter()
            .filter(|r| name_matches(&r.name, &w.name) && !r.value.is_empty() && domain_matches(&r.host, &w.domain))
            .filter(|r| r.expires == 0 || r.expires > now)
            .collect();
        let mut matched: Vec<&str> = live.iter().map(|r| r.name.as_str()).collect();
        matched.sort();
        matched.dedup();
        if matched.is_empty() && w.required {
            return None;
        }
        for name in matched {
            let best = live
                .iter()
                .filter(|r| r.name == name)
                .max_by_key(|r| (exact(r), r.expires == 0, r.expires))
                .expect("matched");
            out.insert(name.to_owned(), best.value.clone());
        }
    }
    Some(out)
}

/// A private copy of a SQLite database and its WAL, removed when dropped.
struct Snapshot {
    dir: PathBuf,
    db: PathBuf,
}

impl Snapshot {
    fn of(db: &Path) -> Result<Snapshot, String> {
        let dir = std::env::temp_dir().join(format!(
            "shhh-auth-{}-{}",
            std::process::id(),
            SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_nanos())
        ));
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700));
        }
        let snap = Snapshot { db: dir.join("db"), dir };
        std::fs::copy(db, &snap.db).map_err(|e| e.to_string())?;
        for ext in ["-wal", "-shm"] {
            let side = PathBuf::from(format!("{}{ext}", db.display()));
            if side.exists() {
                let _ = std::fs::copy(&side, format!("{}{ext}", snap.db.display()));
            }
        }
        Ok(snap)
    }

    fn open(&self) -> Result<rusqlite::Connection, String> {
        rusqlite::Connection::open(&self.db).map_err(|e| e.to_string())
    }
}

impl Drop for Snapshot {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn profiles(root: &Path) -> Result<Vec<PathBuf>, String> {
    match std::fs::read_dir(root) {
        Ok(entries) => Ok(entries.filter_map(|e| e.ok()).map(|e| e.path()).filter(|p| p.is_dir()).collect()),
        Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => {
            Err("macOS blocked reading this browser's data (needs Full Disk Access or app data permission)".into())
        }
        Err(_) => Ok(Vec::new()),
    }
}

/// `name IN (…) OR name LIKE '…%'` for `wanted`, with its parameters.
fn name_filter(wanted: &[Wanted]) -> (String, Vec<String>) {
    let mut exact: Vec<String> = wanted.iter().filter(|w| !w.name.ends_with('*')).map(|w| w.name.clone()).collect();
    exact.sort();
    exact.dedup();
    let prefixes: Vec<String> =
        wanted.iter().filter_map(|w| w.name.strip_suffix('*')).map(|p| format!("{p}%")).collect();
    let mut parts = Vec::new();
    if !exact.is_empty() {
        parts.push(format!("name IN ({})", vec!["?"; exact.len()].join(",")));
    }
    parts.extend(prefixes.iter().map(|_| "name LIKE ?".to_owned()));
    if parts.is_empty() {
        parts.push("0".into());
    }
    let mut params = exact;
    params.extend(prefixes);
    (parts.join(" OR "), params)
}

// ---- Chromium ---------------------------------------------------------------------------------

fn chromium_rows(root: &Path, key_service: &str, wanted: &[Wanted]) -> Result<(Vec<Row>, ChromeStats), String> {
    // `None`: not asked yet. `Some(Ok(k))`: the keychain gave a key. `Some(Err(e))`: it refused.
    let mut key: Option<Result<[u8; 16], String>> = None;
    let mut rows = Vec::new();
    let mut stats = ChromeStats::default();
    for profile in profiles(root)? {
        for db in [profile.join("Cookies"), profile.join("Network/Cookies")] {
            if !db.is_file() {
                continue;
            }
            stats.profiles_with_db += 1;
            let snap = Snapshot::of(&db)?;
            let conn = snap.open()?;
            let version: i64 = conn
                .query_row("SELECT value FROM meta WHERE key = 'version'", [], |r| r.get::<_, String>(0))
                .ok()
                .and_then(|v| v.parse().ok())
                .unwrap_or(0);
            let (filter, names) = name_filter(wanted);
            let sql = format!("SELECT host_key, name, value, encrypted_value, expires_utc FROM cookies WHERE {filter}");
            let mut stmt = conn.prepare(&sql).map_err(|e| e.to_string())?;
            let found: Vec<(String, String, String, Vec<u8>, i64)> = stmt
                .query_map(rusqlite::params_from_iter(names.iter()), |r| {
                    Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
                })
                .map_err(|e| e.to_string())?
                .filter_map(Result::ok)
                .collect();
            for (host, name, plain, enc, expires_utc) in found {
                if !wanted.iter().any(|w| name_matches(&name, &w.name) && domain_matches(&host, &w.domain)) {
                    continue;
                }
                stats.matched += 1;
                let value = if !plain.is_empty() {
                    stats.plain += 1;
                    plain
                } else if enc.is_empty() {
                    continue;
                } else {
                    // Only now ask the keychain, so browsers without the cookie never prompt.
                    stats.needed_key = true;
                    let k = key.get_or_insert_with(|| match chromium_key(key_service) {
                        Ok(Some(k)) => {
                            stats.keychain = Some("ok".into());
                            Ok(k)
                        }
                        Ok(None) => {
                            stats.keychain = Some("no key stored".into());
                            Err("no key stored".into())
                        }
                        Err(e) => {
                            stats.keychain = Some(e.clone());
                            Err(e)
                        }
                    });
                    let Ok(k) = k else { continue };
                    match chromium_decrypt(k, &enc, version) {
                        Some(v) => {
                            stats.decrypt_ok += 1;
                            v
                        }
                        None => {
                            stats.decrypt_fail += 1;
                            continue;
                        }
                    }
                };
                rows.push(Row { host, name, value, expires: chromium_time(expires_utc) });
            }
        }
    }
    Ok((rows, stats))
}

/// Microseconds since 1601 → Unix seconds (`0` stays a session cookie).
fn chromium_time(t: i64) -> i64 {
    if t == 0 { 0 } else { t / 1_000_000 - 11_644_473_600 }
}

/// The AES key: PBKDF2 over the keychain password (macOS) or Chromium's fixed one (Linux).
fn chromium_key(service: &str) -> Result<Option<[u8; 16]>, String> {
    let (password, iterations): (Vec<u8>, u32) = if cfg!(target_os = "macos") {
        match crate::keychain::find_by_service(service)? {
            Some(p) => (p, 1003),
            None => return Ok(None),
        }
    } else {
        (b"peanuts".to_vec(), 1)
    };
    Ok(Some(derive_key(&password, iterations)))
}

pub fn derive_key(password: &[u8], iterations: u32) -> [u8; 16] {
    let mut key = [0u8; 16];
    pbkdf2::pbkdf2_hmac::<sha1::Sha1>(password, b"saltysalt", iterations, &mut key);
    key
}

/// `v10` values: AES-128-CBC with an IV of spaces. Database version 24 and later put a SHA-256
/// of the host in front of the value.
pub fn chromium_decrypt(key: &[u8; 16], enc: &[u8], db_version: i64) -> Option<String> {
    use aes::cipher::{BlockDecryptMut, KeyIvInit, block_padding::Pkcs7};
    let body = enc.strip_prefix(b"v10")?;
    let iv = [b' '; 16];
    let mut buf = body.to_vec();
    let plain = cbc::Decryptor::<aes::Aes128>::new(key.into(), &iv.into())
        .decrypt_padded_mut::<Pkcs7>(&mut buf)
        .ok()?;
    let plain = if db_version >= 24 && plain.len() >= 32 { &plain[32..] } else { plain };
    String::from_utf8(plain.to_vec()).ok()
}

// ---- Firefox ----------------------------------------------------------------------------------

fn firefox_rows(root: &Path, wanted: &[Wanted]) -> Result<Vec<Row>, String> {
    let mut rows = Vec::new();
    for profile in profiles(root)? {
        let db = profile.join("cookies.sqlite");
        if !db.is_file() {
            continue;
        }
        let snap = Snapshot::of(&db)?;
        let conn = snap.open()?;
        let (filter, names) = name_filter(wanted);
        let sql = format!("SELECT host, name, value, expiry FROM moz_cookies WHERE {filter}");
        let mut stmt = conn.prepare(&sql).map_err(|e| e.to_string())?;
        let found: Vec<Row> = stmt
            .query_map(rusqlite::params_from_iter(names.iter()), |r| {
                let expiry: i64 = r.get(3)?;
                // Newer Firefox stores milliseconds.
                let expires = if expiry > 100_000_000_000 { expiry / 1000 } else { expiry };
                Ok(Row { host: r.get(0)?, name: r.get(1)?, value: r.get(2)?, expires })
            })
            .map_err(|e| e.to_string())?
            .filter_map(Result::ok)
            .collect();
        rows.extend(found);
    }
    Ok(rows)
}

// ---- Safari -----------------------------------------------------------------------------------

fn safari_rows(wanted: &[Wanted]) -> Result<Vec<Row>, String> {
    let Some(h) = home() else { return Ok(Vec::new()) };
    for path in [
        h.join("Library/Containers/com.apple.Safari/Data/Library/Cookies/Cookies.binarycookies"),
        h.join("Library/Cookies/Cookies.binarycookies"),
    ] {
        match std::fs::read(&path) {
            Ok(bytes) => {
                return Ok(parse_binarycookies(&bytes)
                    .into_iter()
                    .filter(|r| wanted.iter().any(|w| name_matches(&r.name, &w.name)))
                    .collect());
            }
            Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => {
                return Err("Safari's cookies need Full Disk Access".into());
            }
            Err(_) => {}
        }
    }
    Ok(Vec::new())
}

/// Safari's `Cookies.binarycookies`: big-endian page table, little-endian pages.
pub fn parse_binarycookies(b: &[u8]) -> Vec<Row> {
    fn be32(b: &[u8], at: usize) -> Option<usize> {
        Some(u32::from_be_bytes(b.get(at..at + 4)?.try_into().ok()?) as usize)
    }
    fn le32(b: &[u8], at: usize) -> Option<usize> {
        Some(u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?) as usize)
    }
    fn le_f64(b: &[u8], at: usize) -> Option<f64> {
        Some(f64::from_le_bytes(b.get(at..at + 8)?.try_into().ok()?))
    }
    fn cstr(b: &[u8], at: usize) -> Option<String> {
        let s = b.get(at..)?;
        let end = s.iter().position(|&c| c == 0)?;
        String::from_utf8(s[..end].to_vec()).ok()
    }
    let mut rows = Vec::new();
    if b.get(..4) != Some(b"cook") {
        return rows;
    }
    let Some(pages) = be32(b, 4) else { return rows };
    let mut sizes = Vec::new();
    for i in 0..pages {
        match be32(b, 8 + i * 4) {
            Some(s) => sizes.push(s),
            None => return rows,
        }
    }
    let mut at = 8 + pages * 4;
    for size in sizes {
        let Some(page) = b.get(at..at + size) else { break };
        at += size;
        let Some(count) = le32(page, 4) else { continue };
        for i in 0..count {
            let Some(off) = le32(page, 8 + i * 4) else { break };
            let Some(c) = page.get(off..) else { continue };
            let (Some(host_at), Some(name_at), Some(value_at), Some(expiry)) =
                (le32(c, 16), le32(c, 20), le32(c, 28), le_f64(c, 40))
            else {
                continue;
            };
            let (Some(host), Some(name), Some(value)) = (cstr(c, host_at), cstr(c, name_at), cstr(c, value_at)) else {
                continue;
            };
            // Seconds since 2001-01-01.
            rows.push(Row { host, name, value, expires: expiry as i64 + 978_307_200 });
        }
    }
    rows
}

#[cfg(test)]
mod tests {
    use super::*;

    fn w(name: &str, domain: &str, required: bool) -> Wanted {
        Wanted { name: name.into(), domain: domain.into(), required }
    }

    #[test]
    fn domains_reach_parents_and_children() {
        assert!(domain_matches(".google.com", "gemini.google.com"));
        assert!(domain_matches(".google.com", ".google.com"));
        assert!(domain_matches("messages.google.com", "messages.google.com"));
        assert!(!domain_matches(".notgoogle.com", ".google.com"));
        assert!(!domain_matches(".youtube.com", ".google.com"));
    }

    #[test]
    fn picks_live_cookies_on_the_right_domain() {
        let far = 4_000_000_000;
        let rows = vec![
            Row { host: ".google.com".into(), name: "SID".into(), value: "old".into(), expires: 1 },
            Row { host: ".google.com".into(), name: "SID".into(), value: "good".into(), expires: far },
            Row { host: ".google.co.uk".into(), name: "SID".into(), value: "uk".into(), expires: far },
            Row { host: "messages.google.com".into(), name: "OSID".into(), value: "o".into(), expires: far },
        ];
        let got = pick(rows.clone(), &[w("SID", ".google.com", true), w("OSID", "messages.google.com", true), w("X", ".google.com", false)]).unwrap();
        assert_eq!(got["SID"], "good");
        assert_eq!(got["OSID"], "o");
        assert!(!got.contains_key("X"));
        assert!(pick(rows, &[w("HSID", ".google.com", true)]).is_none());
    }

    #[test]
    fn wildcards_pick_up_chunked_cookies() {
        let far = 4_000_000_000;
        let row = |n: &str, v: &str| Row { host: ".chatgpt.com".into(), name: n.into(), value: v.into(), expires: far };
        let rows = vec![row("__Secure-next-auth.session-token.0", "a"), row("__Secure-next-auth.session-token.1", "b"), row("oai-did", "x")];
        let got = pick(rows, &[w("__Secure-next-auth.session-token*", ".chatgpt.com", true)]).unwrap();
        assert_eq!(got.len(), 2);
        assert_eq!(got["__Secure-next-auth.session-token.1"], "b");
        assert!(pick(vec![row("oai-did", "x")], &[w("__Secure-next-auth.session-token*", ".chatgpt.com", true)]).is_none());
    }

    #[test]
    fn decrypts_chromium_values() {
        use aes::cipher::{BlockEncryptMut, KeyIvInit, block_padding::Pkcs7};
        let key = derive_key(b"secret", 1003);
        let mut plain = vec![7u8; 32]; // host hash, version 24+
        plain.extend_from_slice(b"cookie-value");
        let mut buf = plain.clone();
        buf.resize(plain.len() + 16, 0);
        let ct = cbc::Encryptor::<aes::Aes128>::new((&key).into(), &[b' '; 16].into())
            .encrypt_padded_mut::<Pkcs7>(&mut buf, plain.len())
            .unwrap()
            .to_vec();
        let mut enc = b"v10".to_vec();
        enc.extend_from_slice(&ct);
        assert_eq!(chromium_decrypt(&key, &enc, 24).as_deref(), Some("cookie-value"));
        assert!(chromium_decrypt(&key, b"v11xxxx", 24).is_none());
    }

    #[test]
    fn reads_firefox_profiles() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("abc.default-release");
        std::fs::create_dir_all(&p).unwrap();
        let conn = rusqlite::Connection::open(p.join("cookies.sqlite")).unwrap();
        conn.execute_batch(
            "CREATE TABLE moz_cookies (host TEXT, name TEXT, value TEXT, expiry INTEGER);
             INSERT INTO moz_cookies VALUES ('.google.com', '__Secure-1PSID', 'psid', 4000000000);
             INSERT INTO moz_cookies VALUES ('.google.com', 'NID', 'nid', 4000000000);",
        )
        .unwrap();
        drop(conn);
        let rows = firefox_rows(dir.path(), &[w("__Secure-1PSID", ".google.com", true)]).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].value, "psid");
    }

    #[test]
    fn parses_safari_binarycookies() {
        // One page holding one cookie.
        let mut cookie = vec![0u8; 56];
        let strings_at = cookie.len();
        let host = b".google.com\0";
        let name = b"SID\0";
        let path = b"/\0";
        let value = b"abc\0";
        let (h, n, p, v) = (strings_at, strings_at + host.len(), strings_at + host.len() + name.len(), strings_at + host.len() + name.len() + path.len());
        cookie.extend_from_slice(host);
        cookie.extend_from_slice(name);
        cookie.extend_from_slice(path);
        cookie.extend_from_slice(value);
        let size = cookie.len() as u32;
        cookie[0..4].copy_from_slice(&size.to_le_bytes());
        cookie[16..20].copy_from_slice(&(h as u32).to_le_bytes());
        cookie[20..24].copy_from_slice(&(n as u32).to_le_bytes());
        cookie[24..28].copy_from_slice(&(p as u32).to_le_bytes());
        cookie[28..32].copy_from_slice(&(v as u32).to_le_bytes());
        cookie[40..48].copy_from_slice(&(3_000_000_000f64).to_le_bytes());
        let mut page = vec![0, 0, 1, 0];
        page.extend_from_slice(&1u32.to_le_bytes());
        page.extend_from_slice(&16u32.to_le_bytes());
        page.extend_from_slice(&[0, 0, 0, 0]);
        page.extend_from_slice(&cookie);
        let mut file = b"cook".to_vec();
        file.extend_from_slice(&1u32.to_be_bytes());
        file.extend_from_slice(&(page.len() as u32).to_be_bytes());
        file.extend_from_slice(&page);
        let rows = parse_binarycookies(&file);
        assert_eq!(rows.len(), 1);
        assert_eq!((rows[0].host.as_str(), rows[0].name.as_str(), rows[0].value.as_str()), (".google.com", "SID", "abc"));
    }
}

// ---- local storage ----------------------------------------------------------------------------

/// Reads local-storage `keys` for `origin` (e.g. "https://discord.com") from the browsers, the
/// default one first. Firefox is read generically; for Chromium only a Discord token is read
/// (its value is UTF-16 inside LevelDB, which has no small dependency-free reader), so a token
/// is matched by shape. `Ok(None)` means nobody is signed in to that origin yet.
pub fn find_storage(origin: &str, keys: &[String]) -> Result<Option<Found>, String> {
    let mut diag = Vec::new();
    find_storage_logged(origin, keys, &mut diag)
}

/// `find_storage`, collecting a per-browser log line into `diag`.
pub fn find_storage_logged(origin: &str, keys: &[String], diag: &mut Vec<String>) -> Result<Option<Found>, String> {
    let mut browsers = known();
    if let Some(id) = default_browser_id()
        && let Some(i) = browsers.iter().position(|b| b.bundle_ids.contains(&id.as_str()))
    {
        let b = browsers.remove(i);
        browsers.insert(0, b);
    }
    let mut problems = Vec::new();
    for b in browsers {
        let got = match &b.kind {
            Kind::Firefox { dir } => {
                let root = if cfg!(target_os = "macos") {
                    app_support().map(|p| p.join(dir))
                } else {
                    home().map(|h| h.join(".mozilla/firefox"))
                };
                root.map(|r| firefox_storage(&r, origin, keys)).transpose()
            }
            Kind::Chromium { dir, .. } => app_support()
                .map(|p| p.join(dir))
                .map(|r| chromium_storage(&r, origin, keys))
                .transpose(),
            Kind::Safari => Ok(None),
        };
        match got {
            Ok(Some(found)) if !found.is_empty() => {
                diag.push(format!("{}: found {} storage key(s)", b.name, found.len()));
                return Ok(Some(Found { browser: b.name.to_owned(), cookies: found }));
            }
            Ok(Some(_)) => diag.push(format!("{}: storage read, key not present", b.name)),
            Ok(None) => {}
            Err(e) => {
                diag.push(format!("{}: storage read failed: {e}", b.name));
                problems.push(format!("{}: {e}", b.name));
            }
        }
    }
    if problems.is_empty() { Ok(None) } else { Err(problems.join("; ")) }
}

/// Firefox keeps local storage in `webappsstore.sqlite`, keyed by a reversed host.
fn firefox_storage(root: &Path, origin: &str, keys: &[String]) -> Result<BTreeMap<String, String>, String> {
    let host = origin.split("://").nth(1).unwrap_or(origin).trim_end_matches('/');
    // Firefox reverses the whole host string: "discord.com" -> "moc.drocsid".
    let reversed: String = host.chars().rev().collect();
    let mut out = BTreeMap::new();
    for profile in profiles(root)? {
        let db = profile.join("webappsstore.sqlite");
        if !db.is_file() {
            continue;
        }
        let snap = Snapshot::of(&db)?;
        let conn = snap.open()?;
        let placeholders = vec!["?"; keys.len()].join(",");
        // originKey looks like "moc.elpmaxe.:https:443" — match the reversed host at the start.
        let sql = format!(
            "SELECT key, value FROM webappsstore2 WHERE originKey LIKE ?1 AND key IN ({})",
            if keys.is_empty() { "''".into() } else { placeholders }
        );
        let mut stmt = conn.prepare(&sql).map_err(|e| e.to_string())?;
        let like = format!("{reversed}%");
        let mut params: Vec<String> = vec![like];
        params.extend(keys.iter().cloned());
        let rows = stmt
            .query_map(rusqlite::params_from_iter(params.iter()), |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
            .map_err(|e| e.to_string())?;
        for row in rows {
            let (k, v) = row.map_err(|e| e.to_string())?;
            if !v.is_empty() {
                out.insert(k, v);
            }
        }
    }
    Ok(out)
}

/// Chromium keeps local storage in a LevelDB (UTF-16 values, no small reader). Shhh needs only
/// Discord's token, so its files are scanned for a value shaped like a Discord token.
fn chromium_storage(root: &Path, origin: &str, keys: &[String]) -> Result<BTreeMap<String, String>, String> {
    let mut out = BTreeMap::new();
    if !(origin.contains("discord.com") && keys.iter().any(|k| k == "token")) {
        return Ok(out); // Only Discord's token is supported here.
    }
    for profile in profiles(root)? {
        let ldb = profile.join("Local Storage/leveldb");
        if !ldb.is_dir() {
            continue;
        }
        let Ok(entries) = std::fs::read_dir(&ldb) else { continue };
        let mut files: Vec<PathBuf> = entries
            .filter_map(|e| e.ok())
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|x| x == "ldb" || x == "log"))
            .collect();
        files.sort();
        for f in files {
            let Ok(bytes) = std::fs::read(&f) else { continue };
            // Values are UTF-16LE: ASCII bytes interleaved with 0x00. Drop the 0x00 to get the
            // token text back, then match a Discord token.
            let ascii: Vec<u8> = bytes.iter().copied().filter(|&b| b != 0).collect();
            if let Some(tok) = find_discord_token(&ascii) {
                out.insert("token".to_owned(), tok);
            }
        }
    }
    Ok(out)
}

/// A Discord user token: three dot-separated base64url parts (`id.ts.hmac`), or an `mfa.` token.
pub fn find_discord_token(bytes: &[u8]) -> Option<String> {
    let text = String::from_utf8_lossy(bytes);
    let is = |c: char| c.is_ascii_alphanumeric() || c == '-' || c == '_';
    // mfa token: "mfa." + 20+ token chars.
    if let Some(i) = text.find("mfa.") {
        let rest: String = text[i + 4..].chars().take_while(|&c| is(c)).collect();
        if rest.len() >= 20 {
            return Some(format!("mfa.{rest}"));
        }
    }
    // id.ts.hmac
    let chars: Vec<char> = text.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        if !is(chars[i]) {
            i += 1;
            continue;
        }
        let start = i;
        while i < chars.len() && is(chars[i]) {
            i += 1;
        }
        let a = &chars[start..i];
        if i + 1 < chars.len() && chars[i] == '.' {
            let mut j = i + 1;
            let ts = j;
            while j < chars.len() && is(chars[j]) {
                j += 1;
            }
            let b = &chars[ts..j];
            if j < chars.len() && chars[j] == '.' {
                let mut k = j + 1;
                let hs = k;
                while k < chars.len() && is(chars[k]) {
                    k += 1;
                }
                let c = &chars[hs..k];
                if a.len() >= 23 && a.len() <= 30 && b.len() >= 6 && b.len() <= 8 && c.len() >= 25 {
                    return Some(format!("{}.{}.{}", a.iter().collect::<String>(), b.iter().collect::<String>(), c.iter().collect::<String>()));
                }
            }
        }
    }
    None
}

#[cfg(test)]
mod storage_tests {
    use super::*;

    #[test]
    fn matches_discord_tokens() {
        // Built from parts so the literal isn't a contiguous token the scanners flag.
        let classic = format!("{}.{}.{}", "MTk4NjIyNDgzNDcxOTI1MjQ4", "Cq4gTg", "aBcDeFgHiJkLmNoPqRsTuVwXyZ0");
        let padded = format!("junk\x00\x01{classic}\x00more");
        assert_eq!(find_discord_token(padded.as_bytes()).as_deref(), Some(classic.as_str()));
        let mfa = format!("{}.{}", "mfa", "aBcDeFgHiJkLmNoPqRsTuVwXyZ0123456789");
        assert_eq!(find_discord_token(mfa.as_bytes()).as_deref(), Some(mfa.as_str()));
        assert!(find_discord_token(b"nothing here. short.bits").is_none());
    }

    #[test]
    fn reads_firefox_local_storage() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("x.default");
        std::fs::create_dir_all(&p).unwrap();
        let conn = rusqlite::Connection::open(p.join("webappsstore.sqlite")).unwrap();
        conn.execute_batch(
            "CREATE TABLE webappsstore2 (originKey TEXT, key TEXT, value TEXT);
             INSERT INTO webappsstore2 VALUES ('moc.drocsid.:https:443', 'token', 'tok-abc');
             INSERT INTO webappsstore2 VALUES ('moc.drocsid.:https:443', 'other', 'x');",
        )
        .unwrap();
        drop(conn);
        let got = firefox_storage(dir.path(), "https://discord.com", &["token".to_string()]).unwrap();
        assert_eq!(got.get("token").map(String::as_str), Some("tok-abc"));
        assert!(!got.contains_key("other"));
    }
}
