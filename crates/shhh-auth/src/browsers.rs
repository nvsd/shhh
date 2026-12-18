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
                match root {
                    Some(r) if r.is_dir() => Some(firefox_storage(&r, origin, keys)),
                    _ => None,
                }
            }
            Kind::Chromium { dir, .. } => match app_support().map(|p| p.join(dir)) {
                Some(r) if r.is_dir() => Some(chromium_storage(&r, origin, keys)),
                _ => None,
            },
            Kind::Safari => Some(Err("Safari's local storage isn't readable".into())),
        };
        match got.transpose() {
            Ok(Some(res)) if !res.found.is_empty() => {
                diag.push(format!("{}: found {} storage key(s)", b.name, res.found.len()));
                return Ok(Some(Found { browser: b.name.to_owned(), cookies: res.found }));
            }
            Ok(Some(res)) if res.saw_origin => {
                diag.push(format!("{}: storage read, token missing (tab may be open)", b.name));
            }
            Ok(Some(_)) => diag.push(format!("{}: no site data", b.name)),
            Ok(None) => {}
            Err(e) => {
                diag.push(format!("{}: storage read failed: {e}", b.name));
                problems.push(format!("{}: {e}", b.name));
            }
        }
    }
    if problems.is_empty() { Ok(None) } else { Err(problems.join("; ")) }
}

struct StorageRead {
    found: BTreeMap<String, String>,
    saw_origin: bool,
}

/// Firefox keeps local storage in `webappsstore.sqlite` (older) or `storage/default/<origin>/ls/data.sqlite` (LSNG).
fn firefox_storage(root: &Path, origin: &str, keys: &[String]) -> Result<StorageRead, String> {
    let host = origin.split("://").nth(1).unwrap_or(origin).trim_end_matches('/');
    // Firefox reverses the whole host string: "discord.com" -> "moc.drocsid".
    let reversed: String = host.chars().rev().collect();
    let lsng_dir = format!("https+++{host}");
    let mut out = BTreeMap::new();
    let mut saw_origin = false;
    for profile in profiles(root)? {
        let lsng = profile.join("storage/default").join(&lsng_dir).join("ls/data.sqlite");
        if lsng.is_file() {
            saw_origin = true;
            if let Ok(snap) = Snapshot::of(&lsng)
                && let Ok(conn) = snap.open()
                && !keys.is_empty()
            {
                let placeholders = vec!["?"; keys.len()].join(",");
                let sql = format!("SELECT key, value, compression_type, utf16_length FROM data WHERE key IN ({placeholders})");
                if let Ok(mut stmt) = conn.prepare(&sql)
                    && let Ok(rows) = stmt.query_map(rusqlite::params_from_iter(keys.iter()), |r| {
                        Ok((
                            r.get::<_, String>(0)?,
                            r.get::<_, rusqlite::types::Value>(1)?,
                            r.get::<_, i64>(2).unwrap_or(0),
                            r.get::<_, i64>(3).unwrap_or(0),
                        ))
                    })
                {
                    for row in rows.flatten() {
                        if let Some(v) = decode_lsng_value(row.1, row.2, row.3)
                            && !v.is_empty()
                        {
                            out.insert(row.0, v);
                        }
                    }
                }
            }
        }
        let db = profile.join("webappsstore.sqlite");
        if !db.is_file() {
            continue;
        }
        let snap = Snapshot::of(&db)?;
        let conn = snap.open()?;
        let like = format!("{reversed}%");
        if conn
            .query_row("SELECT 1 FROM webappsstore2 WHERE originKey LIKE ?1 LIMIT 1", [&like], |_| Ok(true))
            .unwrap_or(false)
        {
            saw_origin = true;
        }
        let placeholders = vec!["?"; keys.len()].join(",");
        // originKey looks like "moc.elpmaxe.:https:443" — match the reversed host at the start.
        let sql = format!(
            "SELECT key, value FROM webappsstore2 WHERE originKey LIKE ?1 AND key IN ({})",
            if keys.is_empty() { "''".into() } else { placeholders }
        );
        let mut stmt = conn.prepare(&sql).map_err(|e| e.to_string())?;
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
    Ok(StorageRead { found: out, saw_origin })
}

fn decode_lsng_value(val: rusqlite::types::Value, compression: i64, utf16_len: i64) -> Option<String> {
    let raw = match val {
        rusqlite::types::Value::Text(s) => return Some(s),
        rusqlite::types::Value::Blob(b) => b,
        _ => return None,
    };
    let bytes = if compression == 1 { snappy_decompress(&raw)? } else { raw };
    if utf16_len > 0 && bytes.len() == (utf16_len as usize) * 2 {
        let units: Vec<u16> = bytes.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
        return String::from_utf16(&units).ok();
    }
    String::from_utf8(bytes).ok()
}

/// Chromium keeps local storage in a LevelDB (`.log` uncompressed, `.ldb` Snappy-compressed
/// data blocks). Shhh needs only Discord's token, so its files are scanned newest-first for a
/// value shaped like a Discord token.
fn chromium_storage(root: &Path, origin: &str, keys: &[String]) -> Result<StorageRead, String> {
    let mut out = BTreeMap::new();
    let mut saw_origin = false;
    if !(origin.contains("discord.com") && keys.iter().any(|k| k == "token")) {
        return Ok(StorageRead { found: out, saw_origin }); // Only Discord's token is supported here.
    }
    let host = origin.split("://").nth(1).unwrap_or(origin).trim_end_matches('/').as_bytes();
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
        // Scan newest LevelDB sequence numbers first (`000123.log` before `000010.ldb`).
        files.sort_by(|a, b| ldb_seq(b).cmp(&ldb_seq(a)).then_with(|| b.cmp(a)));
        for f in files {
            let Ok(bytes) = std::fs::read(&f) else { continue };
            let chunks = if f.extension().is_some_and(|x| x == "ldb") {
                ldb_data_chunks(&bytes)
            } else {
                vec![bytes]
            };
            for chunk in chunks {
                let ascii: Vec<u8> = chunk.iter().copied().filter(|&b| b != 0).collect();
                if ascii.windows(host.len()).any(|w| w == host) {
                    saw_origin = true;
                }
                if !out.contains_key("token")
                    && let Some(tok) = find_discord_token(&ascii)
                {
                    out.insert("token".to_owned(), tok);
                }
            }
            if out.contains_key("token") {
                return Ok(StorageRead { found: out, saw_origin: true });
            }
        }
    }
    Ok(StorageRead { found: out, saw_origin })
}

fn ldb_seq(p: &Path) -> u64 {
    p.file_stem()
        .and_then(|s| s.to_str())
        .and_then(|s| u64::from_str_radix(s, 16).ok().or_else(|| s.parse().ok()))
        .unwrap_or(0)
}

/// Extracts data blocks from a LevelDB `.ldb` SSTable (decompressing Snappy blocks), falling
/// back to the raw file when the footer or index isn't readable.
fn ldb_data_chunks(bytes: &[u8]) -> Vec<Vec<u8>> {
    const MAGIC: u64 = 0xdb47_7524_8b80_fb57;
    if bytes.len() < 48 || bytes[bytes.len() - 8..] != MAGIC.to_le_bytes() {
        return vec![bytes.to_vec()];
    }
    let footer = &bytes[bytes.len() - 48..bytes.len() - 8];
    let mut pos = 0;
    let Some(_) = read_varint64(footer, &mut pos) else { return vec![bytes.to_vec()] };
    let Some(_) = read_varint64(footer, &mut pos) else { return vec![bytes.to_vec()] };
    let Some(idx_off) = read_varint64(footer, &mut pos) else { return vec![bytes.to_vec()] };
    let Some(idx_size) = read_varint64(footer, &mut pos) else { return vec![bytes.to_vec()] };
    let Some(index_block) = read_ldb_block(bytes, idx_off as usize, idx_size as usize) else {
        return vec![bytes.to_vec()];
    };
    let handles = parse_index_handles(&index_block);
    if handles.is_empty() {
        return vec![bytes.to_vec()];
    }
    let mut chunks = Vec::with_capacity(handles.len());
    for (off, size) in handles {
        if let Some(block) = read_ldb_block(bytes, off, size) {
            chunks.push(block);
        }
    }
    if chunks.is_empty() { vec![bytes.to_vec()] } else { chunks }
}

fn read_ldb_block(file: &[u8], off: usize, size: usize) -> Option<Vec<u8>> {
    let end = off.checked_add(size)?;
    let trailer = end.checked_add(5)?;
    if trailer > file.len() {
        return None;
    }
    let raw = &file[off..end];
    match file[end] {
        0 => Some(raw.to_vec()),
        1 => snappy_decompress(raw),
        _ => None,
    }
}

fn parse_index_handles(block: &[u8]) -> Vec<(usize, usize)> {
    if block.len() < 4 {
        return Vec::new();
    }
    let restarts = u32::from_le_bytes(block[block.len() - 4..].try_into().unwrap()) as usize;
    let limit = match restarts.checked_mul(4).and_then(|n| block.len().checked_sub(4 + n)) {
        Some(l) => l,
        None => return Vec::new(),
    };
    let mut pos = 0;
    let mut handles = Vec::new();
    while pos < limit {
        let Some(_) = read_varint64(block, &mut pos) else { break };
        let Some(unshared) = read_varint64(block, &mut pos) else { break };
        let Some(val_len) = read_varint64(block, &mut pos) else { break };
        let Some(val_start) = pos.checked_add(unshared as usize) else { break };
        let Some(val_end) = val_start.checked_add(val_len as usize) else { break };
        if val_end > limit {
            break;
        }
        let mut vpos = val_start;
        if let (Some(off), Some(size)) = (read_varint64(block, &mut vpos), read_varint64(block, &mut vpos)) {
            handles.push((off as usize, size as usize));
        }
        pos = val_end;
    }
    handles
}

fn read_varint64(src: &[u8], pos: &mut usize) -> Option<u64> {
    let mut val = 0u64;
    let mut shift = 0u32;
    while *pos < src.len() && shift < 64 {
        let b = src[*pos];
        *pos += 1;
        val |= u64::from(b & 0x7f) << shift;
        if b & 0x80 == 0 {
            return Some(val);
        }
        shift += 7;
    }
    None
}

/// Decompresses a Snappy-compressed block (used by Chromium LevelDB `.ldb` and Firefox LSNG).
pub fn snappy_decompress(src: &[u8]) -> Option<Vec<u8>> {
    const MAX_OUT: usize = 16 * 1024 * 1024;
    let mut pos = 0;
    let out_len = usize::try_from(read_varint64(src, &mut pos)?).ok()?;
    if out_len > MAX_OUT {
        return None;
    }
    let mut out = Vec::with_capacity(out_len);
    while pos < src.len() {
        let tag = src[pos];
        pos += 1;
        match tag & 0x03 {
            0 => {
                let n = (tag >> 2) as usize;
                let len = if n < 60 {
                    n + 1
                } else {
                    let extra = n - 59;
                    let end = pos.checked_add(extra)?;
                    let slice = src.get(pos..end)?;
                    pos = end;
                    let mut v = 0usize;
                    for (k, &b) in slice.iter().enumerate() {
                        v |= (b as usize) << (k * 8);
                    }
                    v + 1
                };
                let end = pos.checked_add(len)?;
                out.extend_from_slice(src.get(pos..end)?);
                pos = end;
            }
            1 => {
                let len = ((tag >> 2) & 0x07) as usize + 4;
                let lo = *src.get(pos)? as usize;
                pos += 1;
                let off = (((tag >> 5) as usize) << 8) | lo;
                copy_back(&mut out, off, len)?;
            }
            2 => {
                let len = (tag >> 2) as usize + 1;
                let b = src.get(pos..pos + 2)?;
                pos += 2;
                let off = u16::from_le_bytes([b[0], b[1]]) as usize;
                copy_back(&mut out, off, len)?;
            }
            _ => {
                let len = (tag >> 2) as usize + 1;
                let b = src.get(pos..pos + 4)?;
                pos += 4;
                let off = u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as usize;
                copy_back(&mut out, off, len)?;
            }
        }
        if out.len() > out_len {
            return None;
        }
    }
    (out.len() == out_len).then_some(out)
}

fn copy_back(out: &mut Vec<u8>, off: usize, len: usize) -> Option<()> {
    if off == 0 || off > out.len() {
        return None;
    }
    for _ in 0..len {
        let b = out[out.len() - off];
        out.push(b);
    }
    Some(())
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
        assert_eq!(got.found.get("token").map(String::as_str), Some("tok-abc"));
        assert!(!got.found.contains_key("other"));
        assert!(got.saw_origin);
    }

    #[test]
    fn decompresses_snappy_and_reads_ldb_blocks() {
        // Snappy stream containing a synthetic Discord localStorage entry.
        let tok = format!("{}.{}.{}", "MTk4NjIyNDgzNDcxOTI1MjQ4", "Cq4gTg", "aBcDeFgHiJkLmNoPqRsTuVwXyZ0");
        let plain = format!("_https://discord.com\x01token\x01\"{tok}\"");
        // Encode as one Snappy uncompressed-length + literal chunk (len > 60 uses 1-byte extra length).
        let mut snappy = vec![plain.len() as u8, 60 << 2, (plain.len() - 1) as u8];
        snappy.extend_from_slice(plain.as_bytes());
        assert_eq!(snappy_decompress(&snappy).as_deref(), Some(plain.as_bytes()));

        // Also verify copy_back RLE (repeat "ab" 4 times => "abababab").
        let rle = [8u8, 1 << 2, b'a', b'b', (2 << 2) | 1, 2]; // literal 2 ("ab"), 1-byte copy len=6 off=2
        assert_eq!(snappy_decompress(&rle).as_deref(), Some(b"abababab".as_slice()));

        // Build a minimal valid LevelDB .ldb with one Snappy-compressed data block + index block.
        let mut file = snappy.clone();
        let data_size = snappy.len() as u64;
        file.extend_from_slice(&[1, 0, 0, 0, 0]); // compression=1 (snappy) + crc

        // Index block: shared=0, unshared=1, val_len=2, key='z', val=BlockHandle(0, data_size), 0 restarts.
        let idx_off = file.len() as u64;
        let mut idx = vec![0u8, 1, 2, b'z', 0, data_size as u8];
        idx.extend_from_slice(&0u32.to_le_bytes());
        let idx_size = idx.len() as u64;
        file.extend_from_slice(&idx);
        file.extend_from_slice(&[0, 0, 0, 0, 0]); // uncompressed index

        // 48-byte footer: metaindex(0,0), index(idx_off, idx_size), padded to 40, then magic.
        let mut footer = vec![0u8, 0];
        fn put_varint(v: &mut Vec<u8>, mut n: u64) {
            loop {
                let b = (n & 0x7f) as u8;
                n >>= 7;
                if n == 0 { v.push(b); break; } else { v.push(b | 0x80); }
            }
        }
        put_varint(&mut footer, idx_off);
        put_varint(&mut footer, idx_size);
        footer.resize(40, 0);
        footer.extend_from_slice(&0xdb47_7524_8b80_fb57u64.to_le_bytes());
        file.extend_from_slice(&footer);

        let chunks = ldb_data_chunks(&file);
        assert_eq!(chunks.len(), 1);
        assert_eq!(find_discord_token(&chunks[0]).as_deref(), Some(tok.as_str()));
    }
}
