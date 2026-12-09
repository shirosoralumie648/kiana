//! Resolves the active release of a standalone installation.

use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use regex::Regex;

static RELEASE_VERSION: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\A[0-9]+\.[0-9]+\.[0-9]+(?:-[0-9A-Za-z.-]+)?(?:\+[0-9A-Za-z.-]+)?\z")
        .expect("release version pattern is valid")
});

pub fn normalize_release_version(version: &str) -> Result<&str, &'static str> {
    let trimmed = kiana_json::js_trim(version);
    let version = trimmed.strip_prefix('v').unwrap_or(trimmed);
    if RELEASE_VERSION.is_match(version) {
        Ok(version)
    } else {
        Err("invalid release version")
    }
}

/// The running executable may already have resolved the launcher symlink through
/// current to releases/<version>/bin. Accept both paths for the same install.
pub fn standalone_root(path: &Path) -> Option<PathBuf> {
    path.ancestors()
        .find_map(|ancestor| {
            let root = match ancestor.file_name()?.to_str()? {
                "current" | "releases" => ancestor.parent()?,
                _ => return None,
            };
            active_release(root).map(|_| root.to_owned())
        })
        .or_else(|| {
            let bin = path
                .parent()
                .filter(|parent| parent.file_name().is_some_and(|name| name == "bin"))?;
            let root = bin.parent()?;
            active_release(root).map(|_| root.to_owned())
        })
}

pub fn active_release(root: &Path) -> Option<PathBuf> {
    let current = root.join("current");
    let releases = root.join("releases").canonicalize().ok()?;
    #[cfg(windows)]
    if current
        .symlink_metadata()
        .is_ok_and(|metadata| metadata.is_file())
    {
        let version = std::fs::read_to_string(&current).ok()?;
        let version = normalize_release_version(&version).ok()?;
        let target = releases.join(version);
        return target.join("bin/kiana.exe").is_file().then_some(target);
    }
    let target = current.canonicalize().ok()?;
    (target.parent()? == releases && target.join("bin").is_dir()).then_some(target)
}

pub fn process_install_root() -> Option<PathBuf> {
    std::env::current_exe()
        .ok()
        .as_deref()
        .and_then(standalone_root)
        .or_else(|| standalone_root(&crate::config::get_package_dir()))
}
