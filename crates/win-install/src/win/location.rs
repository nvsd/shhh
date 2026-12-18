//! Shhh's install destination resolution and channel ownership checks, delegating core
//! path-safety validation to `rune_update::win_install::checked_path_for`.

use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use ru::scheme::same_path;
use rune_update::win_install as ru;

use super::{default_root, installed_root, other_installs};
use crate::{DEV_ID, EXE, Product, STABLE_ID};

/// The folder an install or update goes into, checked to be safe and not another channel's.
#[derive(Clone)]
pub struct InstallLocation {
    root: PathBuf,
    /// Stable and dev install into their own app-id folders and get the stricter checks and an
    /// atomic receipt; other channels (beta, local builds) install side by side.
    official: bool,
}

impl InstallLocation {
    /// `None` means an update was queued for an app the user has since uninstalled.
    pub fn resolve(p: &Product, dir: Option<&Path>, updated: bool) -> Result<Option<Self>, String> {
        let default = default_root(p);
        let pspec = p.to_spec();
        let registered =
            installed_root(p).filter(|root| root.is_absolute() && root.join(EXE).is_file());
        let target = if updated {
            dir.or(registered.as_deref())
                .or_else(|| default.as_deref().filter(|root| root.join(EXE).is_file()))
        } else {
            dir.or(registered.as_deref()).or(default.as_deref())
        };
        let Some(target) = target else {
            return if updated {
                Ok(None)
            } else {
                Err("no folder to install in".into())
            };
        };
        let root = ru::checked_path_for(&pspec, target)?;
        let official = is_official(p);
        validate_location(p, &root, official)?;
        Ok(Some(Self { root, official }))
    }

    pub fn revalidate(&self, p: &Product) -> Result<(), String> {
        let root = ru::checked_path_for(&p.to_spec(), &self.root)?;
        validate_location(p, &root, self.official)
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn atomic_receipt(&self) -> bool {
        self.official
    }

    pub fn running(&self) -> bool {
        !ru::process::running_for_install(&self.root, None).is_empty()
    }

    pub fn close_running(&self, grace: Duration, send_wm_close: bool) -> bool {
        ru::process::close_for_install(&self.root, None, grace, send_wm_close)
    }

    /// Nothing is left to do after the files are in place: registration is `register`'s job.
    pub fn finish(
        &self,
        _p: &Product,
        _desktop_written: bool,
        _log: &dyn Fn(&str),
    ) -> Result<(), String> {
        Ok(())
    }
}

fn is_official(p: &Product) -> bool {
    p.id() == STABLE_ID || p.id() == DEV_ID
}

fn validate_location(p: &Product, root: &Path, official: bool) -> Result<(), String> {
    if owned_by_other_channel(p, root) {
        return Err(format!(
            "{} belongs to another Shhh install.",
            root.display()
        ));
    }
    if official
        && root
            .try_exists()
            .map_err(|e| format!("{}: {e}", root.display()))?
        && !root.join(EXE).is_file()
        && std::fs::read_dir(root)
            .map_err(|e| format!("{}: {e}", root.display()))?
            .next()
            .is_some()
    {
        return Err(format!(
            "{} is not an empty folder or a Shhh install.",
            root.display()
        ));
    }
    Ok(())
}

fn inside(path: &Path, base: &Path) -> bool {
    path.ancestors().any(|parent| same_path(parent, base))
}

fn overlaps_path(loc: &Path, actual: Option<&Path>, root: &Path) -> bool {
    inside(loc, root)
        || inside(root, loc)
        || actual.is_some_and(|dir| inside(dir, root) || inside(root, dir))
}

fn owned_by_other_channel(p: &Product, root: &Path) -> bool {
    other_installs(p).into_iter().any(|id| {
        let Some(loc) = ru::registry::entry_root(&id) else {
            return false;
        };
        let actual = physical(&loc).ok();
        let live =
            loc.join(EXE).is_file() || actual.as_deref().is_some_and(|dir| dir.join(EXE).is_file());
        live && overlaps_path(&loc, actual.as_deref(), root)
    })
}

fn physical(path: &Path) -> io::Result<PathBuf> {
    for base in path.ancestors() {
        match std::fs::symlink_metadata(base) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
            Err(e) => return Err(e),
            Ok(_) => {}
        }
        let full = base.canonicalize()?;
        let text = full
            .to_str()
            .ok_or_else(|| io::Error::other("invalid Unicode in install path"))?;
        let mut plain = match text.strip_prefix(r"\\?\UNC\") {
            Some(unc) => PathBuf::from(format!(r"\\{unc}")),
            None => PathBuf::from(text.strip_prefix(r"\\?\").unwrap_or(text)),
        };
        if path != base {
            plain.push(path.strip_prefix(base).map_err(io::Error::other)?);
        }
        return Ok(plain);
    }
    Err(io::Error::other("no existing volume for install folder"))
}
