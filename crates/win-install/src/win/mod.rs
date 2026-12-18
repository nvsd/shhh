//! Shhh's Windows install registration and `shhh://` hand-back, layered over
//! `rune_update::win_install`.

use std::path::{Path, PathBuf};
use std::time::Duration;

use rune_update::handoff::windows::PublishFailure;
pub use rune_update::tx::InstallLock;
use rune_update::tx::windows as tx_win;
use rune_update::win_install as ru;
use windows_registry::CURRENT_USER;

use crate::{DEV_ID, DLL, EXE, Product, SCHEME, STABLE_ID};

mod location;

pub use location::InstallLocation;
pub use ru::folders::{documents, downloads, local_app_data, protected_folders, roaming_app_data};
use ru::scheme::same_path;
pub use ru::{
    Identity, LEGACY_READY_GRACE, RECEIPT, ReadyOwner, ReadySweepContext, StageReceipt,
    clear_stage_receipt, close_running, file_sha256, is_superseded_version, parse_ready_owner,
    process_gone, raw_command_line, read_stage_receipt, remove_dir, running_under,
    should_retire_legacy_staged, should_retire_ready, stage_receipt_path, strip_prefix_ci,
    write_stage_receipt,
};
pub use tx_win::is_dir_hold_error;

fn default_receipt_spec() -> ru::ProductSpec {
    Product::from_build(
        option_env!("SHHH_WINDOW_TITLE"),
        option_env!("SHHH_BUNDLE_ID"),
        option_env!("SHHH_BUILD_CHANNEL"),
        option_env!("SHHH_URL_SCHEME"),
        "",
    )
    .to_spec()
}

pub fn bundle_version(dir: &Path) -> Option<String> {
    ru::bundle_version(dir, EXE, Some(DLL))
}

/// Acquires the exclusive sibling install lock (`.{root_name}.install.lock`) shared with
/// `rune-update` so standalone setup swaps cannot race with an in-app update supervisor.
pub fn acquire_install_lock(root: &Path, blocking: bool) -> Result<InstallLock, String> {
    InstallLock::acquire(root, blocking).map_err(|e| e.to_string())
}

/// Replaces the contents of `root` in place from `staged` (evacuating the prior bundle to `old`)
/// when an external directory handle prevents renaming `root` itself.
///
/// Retries brief sharing/lock holds while `root` remains intact or cleanly rolled back, and runs
/// Win32 holder diagnostics once on final failure. Returns `Err((diagnostic, restored))` where
/// `restored` is `false` only when rollback could not restore `root` (meaning `old` must be kept).
pub fn replace_root_dir(
    root: &Path,
    staged: &Path,
    old: &Path,
    exe_name: &str,
    companion_dll: Option<&str>,
) -> Result<(), (String, bool)> {
    const RETRY_TRIES: usize = 20;
    let mut attempt = 0;
    loop {
        match tx_win::publish_inplace(root, staged, old, Some(exe_name), companion_dll) {
            Ok(()) => return Ok(()),
            Err((err, status)) => {
                let restored = !matches!(status, PublishFailure::Unrestored);
                attempt += 1;
                if restored && attempt < RETRY_TRIES && tx_win::is_dir_hold_error(&err.io) {
                    std::thread::sleep(Duration::from_millis(250));
                    continue;
                }
                let diag = tx_win::format_publish_error(
                    err.phase,
                    &err.path,
                    root,
                    exe_name,
                    companion_dll,
                    &err.io,
                );
                return Err((diag, restored));
            }
        }
    }
}

pub fn write_receipt(root: &Path) -> Result<(), String> {
    ru::write_receipt(&default_receipt_spec(), root)
}

pub fn has_receipt(root: &Path) -> bool {
    ru::has_receipt(&default_receipt_spec(), root)
}

pub fn installed_by_setup(root: &Path) -> bool {
    ru::installed_by_setup(&default_receipt_spec(), root)
}

pub fn default_root(p: &Product) -> Option<PathBuf> {
    ru::default_root(&p.to_spec())
}

pub fn other_installs(p: &Product) -> Vec<String> {
    let Ok(key) = CURRENT_USER.open(ru::UNINSTALL_KEY) else {
        return Vec::new();
    };
    let Ok(names) = key.keys() else {
        return Vec::new();
    };
    names
        .filter(|name| name != p.id() && in_shhh_family(name))
        .collect()
}

/// Whether an uninstall entry is one of Shhh's channels (`app.shhh.desktop` and
/// `app.shhh.desktop.*`).
pub(super) fn in_shhh_family(name: &str) -> bool {
    name == STABLE_ID
        || name
            .strip_prefix(STABLE_ID)
            .and_then(|rest| rest.strip_prefix('.'))
            .is_some_and(|rest| !rest.is_empty())
}

pub fn installed_root(p: &Product) -> Option<PathBuf> {
    ru::registry::entry_root(p.id())
}

pub fn registered_product_for_root(p: &Product, root: &Path) -> Option<Product> {
    installed_root(p)
        .as_deref()
        .is_some_and(|r| same_path(r, root))
        .then(|| p.clone())
}

/// A build with its own scheme (local, beta) hands `shhh://` back to the installed stable or dev
/// app if it had taken it.
fn hand_back_shared_scheme_if_own(p: &Product) -> Option<String> {
    if p.scheme().eq_ignore_ascii_case(SCHEME) {
        return None;
    }
    hand_back_shared_scheme()
}

pub fn register(p: &Product, root: &Path, desktop_shortcut: bool) -> Result<Vec<String>, String> {
    let spec = p.to_spec();
    ru::register(&spec, root, desktop_shortcut)?;
    let done: Vec<String> = hand_back_shared_scheme_if_own(p).into_iter().collect();
    if !done.is_empty() {
        ru::folders::associations_changed();
    }
    Ok(done)
}

fn refresh_registered(p: &Product, root: &Path) -> Result<Vec<String>, String> {
    let refreshed = ru::refresh(&p.to_spec(), root)?;
    let done: Vec<String> = if refreshed {
        hand_back_shared_scheme_if_own(p).into_iter().collect()
    } else {
        Vec::new()
    };
    if !done.is_empty() {
        ru::folders::associations_changed();
    }
    Ok(done)
}

pub fn refresh(p: &Product, root: &Path) -> Result<Vec<String>, String> {
    if installed_root(p)
        .as_deref()
        .is_some_and(|r| same_path(r, root))
    {
        refresh_registered(p, root)
    } else {
        Ok(Vec::new())
    }
}

pub fn settle_identity(p: &Product, root: &Path) -> Identity {
    ru::settle_identity(&p.to_spec(), root)
}

pub fn repair_scheme(p: &Product, root: &Path) -> Option<String> {
    ru::repair_scheme(&p.to_spec(), root)
}

pub fn unregister(p: &Product, root: &Path) -> Vec<String> {
    let mut done = ru::unregister(&p.to_spec(), root);
    let scheme_path = format!(r"Software\Classes\{}", p.scheme());
    if p.scheme().eq_ignore_ascii_case(SCHEME)
        && done.iter().any(|line| line.contains(&scheme_path))
    {
        done.extend(restore_shared_scheme_if_missing());
    }
    done.extend(hand_back_shared_scheme_if_own(p));
    ru::folders::associations_changed();
    done
}

fn live_registered_exe(id: &str) -> Option<PathBuf> {
    ru::registry::entry_root(id)
        .filter(|root| root.is_absolute())
        .map(|root| root.join(EXE))
        .filter(|exe| exe.is_file())
}

/// Points `shhh://` at the installed stable app, else the dev app. `None` when neither is
/// installed.
fn write_shared_scheme_fallback() -> Option<(PathBuf, bool)> {
    let (exe, channel) = live_registered_exe(STABLE_ID)
        .map(|exe| (exe, "stable"))
        .or_else(|| live_registered_exe(DEV_ID).map(|exe| (exe, "dev")))?;
    let ok = ru::registry::write_scheme(SCHEME, crate::default_name(Some(channel)), &exe).is_ok();
    Some((exe, ok))
}

fn restore_shared_scheme_if_missing() -> Option<String> {
    if ru::registry::scheme_command(SCHEME).is_some() {
        return None;
    }
    let path = format!(r"Software\Classes\{SCHEME}");
    let (target, written) = write_shared_scheme_fallback()?;
    Some(if written {
        format!("handed HKCU\\{path} back to {}", target.display())
    } else {
        format!("couldn't point HKCU\\{path} at {}", target.display())
    })
}

fn hand_back_shared_scheme() -> Option<String> {
    let path = format!(r"Software\Classes\{SCHEME}");
    let command = CURRENT_USER
        .open(format!(r"{path}\shell\open\command"))
        .ok()?
        .get_string("")
        .ok()?;
    let program = PathBuf::from(
        command
            .trim_start()
            .trim_start_matches('"')
            .split('"')
            .next()
            .unwrap_or_default()
            .trim(),
    );
    let ours = program
        .file_name()
        .is_some_and(|n| n.to_string_lossy().eq_ignore_ascii_case(EXE));
    let stable_exe = live_registered_exe(STABLE_ID);
    let dev_exe = live_registered_exe(DEV_ID);
    if program.is_file() {
        if !ours {
            return None;
        }
        if stable_exe
            .as_deref()
            .is_some_and(|exe| same_path(&program, exe))
            || dev_exe
                .as_deref()
                .is_some_and(|exe| same_path(&program, exe))
        {
            return None;
        }
    }
    CURRENT_USER.remove_tree(&path).ok()?;
    let Some((target, written)) = write_shared_scheme_fallback() else {
        return Some(format!(
            "removed HKCU\\{path} (it started {})",
            program.display()
        ));
    };
    Some(if written {
        format!(
            "handed HKCU\\{path} back to {} (it started {})",
            target.display(),
            program.display()
        )
    } else {
        format!(
            "removed HKCU\\{path}; couldn't point it at {}",
            target.display()
        )
    })
}
