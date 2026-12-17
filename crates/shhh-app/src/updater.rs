//! Silent, zero-interaction auto-updater for Shhh (GUI, Mini mode, and CLI).
//!
//! Phones home to GitHub Releases (`nvsd/shhh`, or `SHHH_UPDATE_URL`) using ETag caching so
//! unchanged checks return `304 Not Modified` in ~50ms. When a newer release is published (either
//! a higher semver tag like `v0.1.2` or a rolling `latest`/`nightly` tag with a newer
//! `published_at`), it:
//!
//! 1. Downloads the platform archive (`Shhh-macos-arm64.tar.gz`, `shhh-linux-x86_64.tar.gz`, …).
//! 2. Verifies SHA-256 against `SHA256SUMS.txt` (or the manifest's `sha256` field) when present.
//! 3. Extracts into a staging directory under `<data_dir>/updates/`.
//! 4. Atomically swaps either the enclosing `Shhh.app` bundle (macOS) or the sibling binaries
//!    (`shhh`, `shhh-cli`, `shhh-web`, `shhh-gm`) with automatic rollback on failure.
//! 5. In GUI / Mini mode, spawns the updated app and exits cleanly so the new build is live
//!    immediately with zero user interaction.
//!
//! Only release builds (CI sets `SHHH_BUILD_VERSION`) update themselves; builds from source never do.
//!
//! Environment overrides:
//! - `SHHH_NO_AUTO_UPDATE=1`: disable background update checks completely.
//! - `SHHH_UPDATE_URL`: custom GitHub Releases API URL or JSON manifest URL.
//! - `SHHH_UPDATE_TOKEN` / `GITHUB_TOKEN`: bearer token for private GitHub repositories.
//! - `SHHH_UPDATE_INTERVAL_SECS`: poll interval (default `300` seconds).
//! - `SHHH_UPDATE_NO_RELAUNCH=1`: stage and install in place without auto-relaunching.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use tracing::{debug, info, warn};

/// Default GitHub Releases API endpoint for `nvsd/shhh`.
pub const DEFAULT_UPDATE_URL: &str = "https://api.github.com/repos/nvsd/shhh/releases/latest";
const DEFAULT_INTERVAL_SECS: u64 = 300;
const BINARIES: &[&str] = &["shhh", "shhh-cli", "shhh-web", "shhh-gm", "shhh-auth"];

/// Persisted updater state in `<data_dir>/update-state.json`.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct UpdateState {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub etag: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub installed_tag: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub installed_published_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub latest_tag: Option<String>,
}

/// Normalized release info parsed from either GitHub Releases API or a custom manifest.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReleaseInfo {
    pub tag: String,
    pub published_at: Option<String>,
    pub asset_name: String,
    pub asset_url: String,
    /// Optional `SHA256SUMS.txt` download URL (GitHub Releases).
    pub sums_url: Option<String>,
    /// Direct SHA-256 hex digest (custom manifest).
    pub expected_sha256: Option<String>,
}

/// Outcome of a single update check/apply pass.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum UpdateOutcome {
    Disabled,
    UpToDate { current: String },
    Available { current: String, latest: String, asset: String },
    Updated { from: String, to: String, target: String },
}

/// Current target triple key used in release archive names.
pub fn platform_key() -> &'static str {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("macos", "aarch64") => "macos-arm64",
        ("macos", "x86_64") => "macos-x86_64",
        ("linux", "x86_64") => "linux-x86_64",
        ("linux", "aarch64") => "linux-aarch64",
        ("windows", "x86_64") => "windows-x86_64",
        _ => "unknown",
    }
}

pub fn current_version() -> &'static str {
    option_env!("SHHH_BUILD_VERSION").unwrap_or(env!("CARGO_PKG_VERSION"))
}

pub fn update_url() -> String {
    std::env::var("SHHH_UPDATE_URL")
        .ok()
        .filter(|s| !s.is_empty())
        .or_else(|| option_env!("SHHH_UPDATE_URL").map(str::to_owned))
        .unwrap_or_else(|| DEFAULT_UPDATE_URL.to_owned())
}

/// Only builds made by the release workflow (which sets `SHHH_BUILD_VERSION`) replace
/// themselves. A build from source, `bundle-mac.sh` included, is left alone, or it would be
/// overwritten by the GitHub release. `SHHH_UPDATE_URL` at run time forces it, for testing.
pub fn updates_itself(exe: &Path) -> bool {
    if std::env::var("SHHH_UPDATE_URL").is_ok() {
        return true;
    }
    option_env!("SHHH_BUILD_VERSION").is_some() && !exe.to_string_lossy().contains("/target/")
}

pub fn is_disabled() -> bool {
    std::env::var("SHHH_NO_AUTO_UPDATE")
        .ok()
        .is_some_and(|v| v == "1" || v.eq_ignore_ascii_case("true"))
}

fn should_relaunch() -> bool {
    !std::env::var("SHHH_UPDATE_NO_RELAUNCH")
        .ok()
        .is_some_and(|v| v == "1" || v.eq_ignore_ascii_case("true"))
}

fn poll_interval() -> Duration {
    let secs = std::env::var("SHHH_UPDATE_INTERVAL_SECS")
        .ok()
        .and_then(|s| s.parse::<u64>().ok())
        .filter(|&s| s >= 15)
        .unwrap_or(DEFAULT_INTERVAL_SECS);
    Duration::from_secs(secs)
}

fn auth_token() -> Option<String> {
    std::env::var("SHHH_UPDATE_TOKEN")
        .ok()
        .or_else(|| std::env::var("GITHUB_TOKEN").ok())
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
}

fn http_client() -> reqwest::Client {
    reqwest::Client::builder()
        .user_agent(concat!("Shhh/", env!("CARGO_PKG_VERSION")))
        .timeout(Duration::from_secs(60))
        .build()
        .expect("updater http client")
}

fn state_path(data_dir: &Path) -> PathBuf {
    data_dir.join("update-state.json")
}

fn load_state(data_dir: &Path) -> UpdateState {
    std::fs::read_to_string(state_path(data_dir))
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

fn save_state(data_dir: &Path, state: &UpdateState) {
    let _ = std::fs::create_dir_all(data_dir);
    if let Ok(bytes) = serde_json::to_vec_pretty(state) {
        let tmp = data_dir.join("update-state.json.tmp");
        if std::fs::write(&tmp, bytes).is_ok() {
            let _ = std::fs::rename(tmp, state_path(data_dir));
        }
    }
}

// ── Version & release parsing ───────────────────────────────────────────────────────────────

/// Returns the last known remote release tag cached in `<data_dir>/update-state.json`.
pub fn cached_latest_version(data_dir: &Path) -> Option<String> {
    let state = load_state(data_dir);
    state.latest_tag.or(state.installed_tag)
}

/// Formats a version or release tag consistently for display (strips a leading `v`/`V`).
pub fn display_version(raw: &str) -> &str {
    raw.trim().trim_start_matches(['v', 'V'])
}

/// Parses `"v0.1.2"` or `"0.1.2-rc1"` into `(0, 1, 2)`.
pub fn parse_semver(s: &str) -> Option<(u64, u64, u64)> {
    let s = s.trim().trim_start_matches(['v', 'V']);
    let core = s.split(['-', '+']).next()?;
    let mut parts = core.split('.');
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next()?.parse().ok()?;
    let patch = parts.next().unwrap_or("0").parse().ok()?;
    Some((major, minor, patch))
}

/// Returns `true` when `latest` is a newer version than `current`.
pub fn is_version_newer(current: &str, latest: &str) -> bool {
    match (parse_semver(current), parse_semver(latest)) {
        (Some(cur), Some(rem)) => rem > cur,
        _ => {
            let c = display_version(current);
            let l = display_version(latest);
            !l.is_empty() && l != c
        }
    }
}

/// Extracts just the release version/tag from a GitHub Releases API or custom manifest payload.
pub fn parse_release_version(v: &Value) -> Option<String> {
    v["version"]
        .as_str()
        .or_else(|| v["tag_name"].as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

/// Returns `true` if `remote` is newer than `current` + `state`.
pub fn is_newer(current: &str, state: &UpdateState, remote: &ReleaseInfo) -> bool {
    let remote_tag = remote.tag.trim();
    if let (Some(cur), Some(rem)) = (parse_semver(current), parse_semver(remote_tag)) {
        if rem > cur {
            return true;
        }
        if rem < cur {
            return false;
        }
        // Same semver: only update if the remote release was republished more recently.
        return match (&state.installed_published_at, &remote.published_at) {
            (Some(prev), Some(now)) => now > prev,
            _ => false,
        };
    }

    // Rolling tag (`latest`, `nightly`, commit sha, etc.): compare by tag + published_at.
    if state.installed_tag.as_deref() != Some(remote_tag) {
        return true;
    }
    match (&state.installed_published_at, &remote.published_at) {
        (Some(prev), Some(now)) => now > prev,
        (None, Some(_)) => true,
        _ => false,
    }
}

/// Parses either a GitHub Releases API response or a custom manifest JSON for `platform`.
pub fn parse_release(v: &Value, platform: &str) -> Option<ReleaseInfo> {
    // 1. Custom manifest format: { "version": "0.2.0", "assets": { "macos-arm64": { "url": "...", "sha256": "..." } } }
    if let Some(version) = v["version"].as_str()
        && let Some(entry) = v["assets"][platform].as_object()
        && let Some(url) = entry.get("url").and_then(Value::as_str)
    {
        let name = entry
            .get("name")
            .and_then(Value::as_str)
            .map(str::to_owned)
            .unwrap_or_else(|| format!("shhh-{platform}.tar.gz"));
        return Some(ReleaseInfo {
            tag: version.to_owned(),
            published_at: v["published_at"].as_str().map(str::to_owned),
            asset_name: name,
            asset_url: url.to_owned(),
            sums_url: None,
            expected_sha256: entry.get("sha256").and_then(Value::as_str).map(str::to_owned),
        });
    }

    // 2. GitHub Releases API format: { "tag_name": "v0.2.0", "published_at": "...", "assets": [...] }
    let tag = v["tag_name"].as_str()?.to_owned();
    let published_at = v["published_at"].as_str().map(str::to_owned);
    let assets = v["assets"].as_array()?;

    let sums_url = assets
        .iter()
        .find(|a| {
            a["name"]
                .as_str()
                .is_some_and(|n| n.eq_ignore_ascii_case("SHA256SUMS.txt") || n.eq_ignore_ascii_case("checksums.txt"))
        })
        .and_then(|a| a["browser_download_url"].as_str().map(str::to_owned));

    let needle = platform.to_ascii_lowercase();
    let matched = assets.iter().find(|a| {
        a["name"].as_str().is_some_and(|n| {
            let lower = n.to_ascii_lowercase();
            lower.contains(&needle) && (lower.ends_with(".tar.gz") || lower.ends_with(".tgz"))
        })
    })?;

    Some(ReleaseInfo {
        tag,
        published_at,
        asset_name: matched["name"].as_str()?.to_owned(),
        asset_url: matched["browser_download_url"].as_str()?.to_owned(),
        sums_url,
        expected_sha256: None,
    })
}

/// Parses a `SHA256SUMS.txt` line matching `filename` (supports `sha256  filename` and `sha256 *filename`).
pub fn lookup_sha256(sums_text: &str, filename: &str) -> Option<String> {
    for line in sums_text.lines() {
        let mut parts = line.split_whitespace();
        let Some(hash) = parts.next() else { continue };
        let Some(name) = parts.next() else { continue };
        let clean_name = name.trim_start_matches('*').trim_start_matches("./");
        if clean_name == filename && hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Some(hash.to_ascii_lowercase());
        }
    }
    None
}

fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(64);
    for b in digest {
        use std::fmt::Write;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

// ── Network & installation ──────────────────────────────────────────────────────────────────

/// Checks the update endpoint, respecting `If-None-Match` ETag caching.
pub async fn fetch_latest(
    client: &reqwest::Client,
    url: &str,
    etag: Option<&str>,
    platform: &str,
) -> Result<Option<(ReleaseInfo, Option<String>)>, String> {
    let mut req = client.get(url).header("Accept", "application/vnd.github+json");
    if let Some(tok) = auth_token() {
        req = req.bearer_auth(tok);
    }
    if let Some(tag) = etag {
        req = req.header("If-None-Match", tag);
    }
    let resp = req.send().await.map_err(|e| format!("update check failed: {e}"))?;
    if resp.status() == reqwest::StatusCode::NOT_MODIFIED {
        return Ok(None);
    }
    if !resp.status().is_success() {
        return Err(format!("update check returned HTTP {}", resp.status().as_u16()));
    }
    let new_etag = resp
        .headers()
        .get("etag")
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned);
    let body: Value = resp
        .json()
        .await
        .map_err(|e| format!("invalid update metadata: {e}"))?;
    let info = parse_release(&body, platform)
        .ok_or_else(|| format!("no release archive found for {platform}"))?;
    Ok(Some((info, new_etag)))
}

async fn download_bytes(client: &reqwest::Client, url: &str) -> Result<Vec<u8>, String> {
    let mut req = client.get(url);
    if let Some(tok) = auth_token() {
        req = req.bearer_auth(tok);
    }
    let resp = req.send().await.map_err(|e| format!("download failed: {e}"))?;
    if !resp.status().is_success() {
        return Err(format!("download returned HTTP {}", resp.status().as_u16()));
    }
    resp.bytes()
        .await
        .map(|b| b.to_vec())
        .map_err(|e| format!("download read failed: {e}"))
}

/// Finds the enclosing `.app` bundle if `exe` lives at `.../Shhh.app/Contents/MacOS/<bin>`.
pub fn enclosing_app_bundle(exe: &Path) -> Option<PathBuf> {
    let macos = exe.parent()?;
    if macos.file_name()? != "MacOS" {
        return None;
    }
    let contents = macos.parent()?;
    if contents.file_name()? != "Contents" {
        return None;
    }
    let app = contents.parent()?;
    if app.extension()?.eq_ignore_ascii_case("app") {
        Some(app.to_path_buf())
    } else {
        None
    }
}

/// Extracts `archive_bytes` (`.tar.gz`) into `stage_dir` and atomically installs over `current_exe`.
pub fn extract_and_install(
    archive_bytes: &[u8],
    stage_root: &Path,
    current_exe: &Path,
) -> Result<PathBuf, String> {
    let _ = std::fs::remove_dir_all(stage_root);
    std::fs::create_dir_all(stage_root).map_err(|e| format!("couldn't create staging dir: {e}"))?;
    let archive_path = stage_root.join("release.tar.gz");
    let extract_dir = stage_root.join("extracted");
    std::fs::create_dir_all(&extract_dir).map_err(|e| format!("couldn't create extract dir: {e}"))?;
    std::fs::write(&archive_path, archive_bytes).map_err(|e| format!("couldn't write archive: {e}"))?;

    let status = Command::new("tar")
        .args(["-xzf"])
        .arg(&archive_path)
        .arg("-C")
        .arg(&extract_dir)
        .status()
        .map_err(|e| format!("couldn't run tar: {e}"))?;
    if !status.success() {
        return Err(format!("tar extraction failed ({status})"));
    }

    // Case A: macOS `.app` bundle swap.
    if let Some(app_bundle) = enclosing_app_bundle(current_exe)
        && let Some(staged_app) = find_dir_named(&extract_dir, "Shhh.app")
    {
        swap_dir_atomically(&staged_app, &app_bundle)?;
        #[cfg(target_os = "macos")]
        {
            let _ = Command::new("xattr")
                .args(["-dr", "com.apple.quarantine"])
                .arg(&app_bundle)
                .status();
        }
        let _ = std::fs::remove_dir_all(stage_root);
        return Ok(app_bundle);
    }

    // Case B: standalone binary swap in `current_exe`'s directory.
    let target_dir = current_exe
        .parent()
        .ok_or_else(|| "couldn't determine executable directory".to_owned())?;
    let mut replaced = 0usize;
    for &bin in BINARIES {
        if let Some(staged_bin) = find_file_named(&extract_dir, bin) {
            let dest = target_dir.join(bin);
            if dest.exists() || current_exe.file_name().is_some_and(|n| n == bin) {
                replace_file_atomically(&staged_bin, &dest)?;
                replaced += 1;
            }
        }
    }
    if replaced == 0 {
        return Err("release archive contained no matching Shhh binaries".into());
    }
    let _ = std::fs::remove_dir_all(stage_root);
    Ok(target_dir.to_path_buf())
}

fn find_dir_named(root: &Path, name: &str) -> Option<PathBuf> {
    let direct = root.join(name);
    if direct.is_dir() {
        return Some(direct);
    }
    for entry in std::fs::read_dir(root).ok()?.flatten() {
        let p = entry.path();
        if p.is_dir() {
            if p.file_name().is_some_and(|n| n == name) {
                return Some(p);
            }
            if let Some(found) = find_dir_named(&p, name) {
                return Some(found);
            }
        }
    }
    None
}

fn find_file_named(root: &Path, name: &str) -> Option<PathBuf> {
    for entry in std::fs::read_dir(root).ok()?.flatten() {
        let p = entry.path();
        if p.is_file() && p.file_name().is_some_and(|n| n == name) {
            return Some(p);
        }
        if p.is_dir()
            && let Some(found) = find_file_named(&p, name)
        {
            return Some(found);
        }
    }
    None
}

fn swap_dir_atomically(staged: &Path, target: &Path) -> Result<(), String> {
    let parent = target.parent().ok_or("no parent dir for bundle")?;
    let backup = parent.join(format!(
        "{}.old",
        target.file_name().and_then(|n| n.to_str()).unwrap_or("Shhh.app")
    ));
    let staged_sibling = parent.join(format!(
        "{}.new",
        target.file_name().and_then(|n| n.to_str()).unwrap_or("Shhh.app")
    ));
    let _ = std::fs::remove_dir_all(&backup);
    let _ = std::fs::remove_dir_all(&staged_sibling);

    // Move or copy into the same filesystem first so the final swap is an atomic rename.
    if std::fs::rename(staged, &staged_sibling).is_err() {
        copy_dir_recursive(staged, &staged_sibling)?;
    }

    if target.exists()
        && let Err(e) = std::fs::rename(target, &backup)
    {
        let _ = std::fs::remove_dir_all(&staged_sibling);
        return Err(format!("couldn't back up current app bundle: {e}"));
    }

    if let Err(e) = std::fs::rename(&staged_sibling, target) {
        // Roll back!
        if backup.exists() {
            let _ = std::fs::rename(&backup, target);
        }
        return Err(format!("couldn't swap updated app bundle into place: {e}"));
    }

    let _ = std::fs::remove_dir_all(&backup);
    Ok(())
}

fn copy_dir_recursive(src: &Path, dst: &Path) -> Result<(), String> {
    std::fs::create_dir_all(dst).map_err(|e| format!("create_dir {dst:?}: {e}"))?;
    for entry in std::fs::read_dir(src).map_err(|e| format!("read_dir {src:?}: {e}"))? {
        let entry = entry.map_err(|e| e.to_string())?;
        let sp = entry.path();
        let dp = dst.join(entry.file_name());
        let meta = entry.metadata().map_err(|e| e.to_string())?;
        if meta.is_dir() {
            copy_dir_recursive(&sp, &dp)?;
        } else {
            std::fs::copy(&sp, &dp).map_err(|e| format!("copy {sp:?}: {e}"))?;
            #[cfg(unix)]
            {
                let _ = std::fs::set_permissions(&dp, meta.permissions());
            }
        }
    }
    Ok(())
}

fn replace_file_atomically(staged: &Path, dest: &Path) -> Result<(), String> {
    let parent = dest.parent().ok_or("no parent dir for binary")?;
    let tmp = parent.join(format!(
        ".{}.update.tmp",
        dest.file_name().and_then(|n| n.to_str()).unwrap_or("shhh")
    ));
    std::fs::copy(staged, &tmp).map_err(|e| format!("couldn't stage {}: {e}", dest.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o755));
    }
    std::fs::rename(&tmp, dest).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        format!("couldn't replace {}: {e}", dest.display())
    })
}

/// Spawns the updated app/binary detached and exits this process cleanly.
pub fn relaunch_and_exit(current_exe: &Path) -> ! {
    let args: Vec<String> = std::env::args().skip(1).collect();
    #[cfg(target_os = "macos")]
    if let Some(app_bundle) = enclosing_app_bundle(current_exe) {
        let mut cmd = Command::new("open");
        cmd.args(["-n", "-a"]).arg(&app_bundle);
        if !args.is_empty() {
            cmd.arg("--args").args(&args);
        }
        let _ = cmd.spawn();
        std::process::exit(0);
    }
    let _ = Command::new(current_exe).args(&args).spawn();
    std::process::exit(0);
}

// ── Public entrypoints ──────────────────────────────────────────────────────────────────────

/// Runs one check (and optional download + atomic install).
pub async fn check_and_install(
    data_dir: &Path,
    url: &str,
    current_exe: &Path,
    check_only: bool,
    force: bool,
) -> Result<UpdateOutcome, String> {
    if is_disabled() && !force {
        return Ok(UpdateOutcome::Disabled);
    }
    let client = http_client();
    let mut state = load_state(data_dir);
    let platform = platform_key();
    let current = current_version().to_owned();

    let etag = if force { None } else { state.etag.as_deref() };
    let Some((release, new_etag)) = fetch_latest(&client, url, etag, platform).await? else {
        return Ok(UpdateOutcome::UpToDate { current });
    };

    if !force && !is_newer(&current, &state, &release) {
        state.latest_tag = Some(release.tag.clone());
        if new_etag.is_some() {
            state.etag = new_etag;
        }
        save_state(data_dir, &state);
        return Ok(UpdateOutcome::UpToDate { current });
    }

    if check_only {
        state.latest_tag = Some(release.tag.clone());
        save_state(data_dir, &state);
        return Ok(UpdateOutcome::Available {
            current,
            latest: release.tag,
            asset: release.asset_name,
        });
    }

    info!("downloading Shhh update {} ({})", release.tag, release.asset_name);
    let bytes = download_bytes(&client, &release.asset_url).await?;

    // Verify SHA-256 when provided directly or via SHA256SUMS.txt.
    let expected = if let Some(h) = release.expected_sha256.clone() {
        Some(h.to_ascii_lowercase())
    } else if let Some(sums_url) = release.sums_url.as_deref() {
        let sums_bytes = download_bytes(&client, sums_url).await?;
        let sums_text = String::from_utf8_lossy(&sums_bytes);
        lookup_sha256(&sums_text, &release.asset_name)
    } else {
        None
    };

    if let Some(expected_hex) = expected {
        let actual_hex = sha256_hex(&bytes);
        if actual_hex != expected_hex {
            return Err(format!(
                "SHA-256 mismatch for {}: expected {expected_hex}, got {actual_hex}",
                release.asset_name
            ));
        }
    }

    let stage_root = data_dir.join("updates").join("stage");
    let installed_path = extract_and_install(&bytes, &stage_root, current_exe)?;

    state.etag = new_etag;
    state.installed_tag = Some(release.tag.clone());
    state.installed_published_at = release.published_at.clone();
    state.latest_tag = Some(release.tag.clone());
    save_state(data_dir, &state);

    info!("updated Shhh from {current} to {} at {}", release.tag, installed_path.display());
    Ok(UpdateOutcome::Updated {
        from: current,
        to: release.tag,
        target: installed_path.display().to_string(),
    })
}

/// Checks the update endpoint for the latest published release version without downloading or
/// installing anything. Respects `If-None-Match` ETag caching when a cached tag is already known.
pub async fn check_latest_version(data_dir: &Path, url: &str) -> Result<String, String> {
    let client = http_client();
    let mut state = load_state(data_dir);
    let mut req = client.get(url).header("Accept", "application/vnd.github+json");
    if let Some(tok) = auth_token() {
        req = req.bearer_auth(tok);
    }
    if state.latest_tag.is_some()
        && let Some(tag) = state.etag.as_deref()
    {
        req = req.header("If-None-Match", tag);
    }
    let resp = req.send().await.map_err(|e| format!("version check failed: {e}"))?;
    if resp.status() == reqwest::StatusCode::NOT_MODIFIED
        && let Some(tag) = state.latest_tag
    {
        return Ok(tag);
    }
    if !resp.status().is_success() {
        return Err(format!("version check returned HTTP {}", resp.status().as_u16()));
    }
    let new_etag = resp
        .headers()
        .get("etag")
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned);
    let body: Value = resp
        .json()
        .await
        .map_err(|e| format!("invalid release metadata: {e}"))?;
    let version = parse_release_version(&body)
        .ok_or_else(|| "release metadata missing version".to_owned())?;
    state.latest_tag = Some(version.clone());
    if new_etag.is_some() {
        state.etag = new_etag;
    }
    save_state(data_dir, &state);
    Ok(version)
}

/// Spawns a background auto-update thread for the GUI / Mini app.
///
/// Checks immediately on startup and then every `SHHH_UPDATE_INTERVAL_SECS` (default 5 min).
/// When `auto_relaunch` is `true` (and `SHHH_UPDATE_NO_RELAUNCH` is not set), relaunches the
/// updated app automatically as soon as the swap finishes.
pub fn spawn_background(auto_relaunch: bool) {
    if is_disabled() {
        return;
    }
    let Ok(exe) = std::env::current_exe() else { return };
    // Never auto-overwrite `target/debug/...` during local `cargo run` development unless forced.
    if !updates_itself(&exe) {
        debug!("skipping auto-updater: not a release build");
        return;
    }
    let data_dir = crate::backend::data_dir();
    let url = update_url();
    let interval = poll_interval();

    let _ = std::thread::Builder::new()
        .name("shhh-updater".into())
        .spawn(move || {
            let Ok(rt) = tokio::runtime::Builder::new_current_thread().enable_all().build() else {
                return;
            };
            rt.block_on(async move {
                loop {
                    match check_and_install(&data_dir, &url, &exe, false, false).await {
                        Ok(UpdateOutcome::Updated { to, .. }) => {
                            if auto_relaunch && should_relaunch() {
                                info!("relaunching Shhh {to}");
                                tokio::time::sleep(Duration::from_millis(200)).await;
                                relaunch_and_exit(&exe);
                            }
                            return;
                        }
                        Ok(other) => debug!("updater: {other:?}"),
                        Err(e) => warn!("updater: {e}"),
                    }
                    tokio::time::sleep(interval).await;
                }
            });
        });
}

/// Fires a non-blocking, one-shot background update check for `shhh-cli` (applies silently for
/// the next invocation without delaying the current command).
pub fn spawn_cli_check() {
    if is_disabled() {
        return;
    }
    let Ok(exe) = std::env::current_exe() else { return };
    if !updates_itself(&exe) {
        return;
    }
    let data_dir = crate::backend::data_dir();
    let url = update_url();
    tokio::spawn(async move {
        let _ = check_and_install(&data_dir, &url, &exe, false, false).await;
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compares_semver_and_rolling_tags() {
        let state = UpdateState::default();
        let make = |tag: &str, pub_at: Option<&str>| ReleaseInfo {
            tag: tag.into(),
            published_at: pub_at.map(str::to_owned),
            asset_name: "Shhh-macos-arm64.tar.gz".into(),
            asset_url: "https://example.test/a.tar.gz".into(),
            sums_url: None,
            expected_sha256: None,
        };
        assert!(is_newer("0.1.0", &state, &make("v0.1.1", None)));
        assert!(is_newer("0.1.0", &state, &make("v0.2.0", None)));
        assert!(!is_newer("0.2.0", &state, &make("v0.1.9", None)));
        assert!(!is_newer("0.1.0", &state, &make("v0.1.0", None)));

        // Rolling tag updates when published_at advances.
        let rolling_state = UpdateState {
            etag: None,
            installed_tag: Some("latest".into()),
            installed_published_at: Some("2026-12-16T00:00:00Z".into()),
            latest_tag: None,
        };
        assert!(!is_newer("0.1.0", &rolling_state, &make("latest", Some("2026-12-16T00:00:00Z"))));
        assert!(is_newer("0.1.0", &rolling_state, &make("latest", Some("2026-12-17T01:00:00Z"))));
    }

    #[test]
    fn parses_github_and_manifest_releases() {
        let gh = serde_json::json!({
            "tag_name": "v0.2.0",
            "published_at": "2026-12-17T01:00:00Z",
            "assets": [
                { "name": "SHA256SUMS.txt", "browser_download_url": "https://example.test/SHA256SUMS.txt" },
                { "name": "Shhh-macos-arm64.tar.gz", "browser_download_url": "https://example.test/Shhh-macos-arm64.tar.gz" }
            ]
        });
        let r = parse_release(&gh, "macos-arm64").unwrap();
        assert_eq!(r.tag, "v0.2.0");
        assert_eq!(r.asset_name, "Shhh-macos-arm64.tar.gz");
        assert_eq!(r.sums_url.as_deref(), Some("https://example.test/SHA256SUMS.txt"));

        let sums = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef  Shhh-macos-arm64.tar.gz\n";
        assert_eq!(
            lookup_sha256(sums, "Shhh-macos-arm64.tar.gz").as_deref(),
            Some("0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef")
        );
    }

    #[test]
    fn detects_enclosing_macos_app_bundle() {
        let p = Path::new("/Applications/Shhh.app/Contents/MacOS/shhh");
        assert_eq!(enclosing_app_bundle(p), Some(PathBuf::from("/Applications/Shhh.app")));
        assert_eq!(enclosing_app_bundle(Path::new("/usr/local/bin/shhh")), None);
    }

    #[tokio::test]
    async fn downloads_verifies_sha256_and_atomically_replaces_binary() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let tmp = tempfile::tempdir().unwrap();
        let data_dir = tmp.path().join("data");
        let install_dir = tmp.path().join("bin");
        std::fs::create_dir_all(&install_dir).unwrap();
        let current_exe = install_dir.join("shhh");
        std::fs::write(&current_exe, b"old-binary").unwrap();

        // Build a real .tar.gz archive containing a new `shhh` binary.
        let pkg_dir = tmp.path().join("pkg");
        std::fs::create_dir_all(&pkg_dir).unwrap();
        std::fs::write(pkg_dir.join("shhh"), b"new-binary-v9.9.9").unwrap();
        let tar_path = tmp.path().join("release.tar.gz");
        let st = Command::new("tar")
            .args(["-czf"])
            .arg(&tar_path)
            .arg("-C")
            .arg(&pkg_dir)
            .arg("shhh")
            .status()
            .unwrap();
        assert!(st.success());
        let archive_bytes = std::fs::read(&tar_path).unwrap();
        let expected_sha = sha256_hex(&archive_bytes);

        let platform = platform_key().to_owned();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let archive_bg = archive_bytes.clone();
        let sha_bg = expected_sha.clone();
        let plat_bg = platform.clone();

        tokio::spawn(async move {
            while let Ok((mut sock, _)) = listener.accept().await {
                let archive = archive_bg.clone();
                let sha = sha_bg.clone();
                let plat = plat_bg.clone();
                tokio::spawn(async move {
                    let mut buf = vec![0u8; 8192];
                    let n = sock.read(&mut buf).await.unwrap_or(0);
                    let raw = String::from_utf8_lossy(&buf[..n]);
                    let path = raw.lines().next().unwrap_or("").split_whitespace().nth(1).unwrap_or("");
                    if path == "/manifest.json" {
                        let body = serde_json::json!({
                            "version": "9.9.9",
                            "published_at": "2026-12-17T09:00:00Z",
                            "assets": {
                                plat: {
                                    "name": "shhh.tar.gz",
                                    "url": format!("http://{addr}/shhh.tar.gz"),
                                    "sha256": sha
                                }
                            }
                        })
                        .to_string();
                        let resp = format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nETag: \"v999\"\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                            body.len()
                        );
                        let _ = sock.write_all(resp.as_bytes()).await;
                    } else if path == "/shhh.tar.gz" {
                        let head = format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: application/gzip\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            archive.len()
                        );
                        let _ = sock.write_all(head.as_bytes()).await;
                        let _ = sock.write_all(&archive).await;
                    }
                });
            }
        });

        let url = format!("http://{addr}/manifest.json");
        let outcome = check_and_install(&data_dir, &url, &current_exe, false, true)
            .await
            .unwrap();
        assert!(matches!(outcome, UpdateOutcome::Updated { ref to, .. } if to == "9.9.9"));
        assert_eq!(std::fs::read(&current_exe).unwrap(), b"new-binary-v9.9.9");
    }
}
