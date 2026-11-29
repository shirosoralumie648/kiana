use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InstallMethod {
    Standalone,
    Npm,
    Bun,
    Pnpm,
    VitePlus,
    Brew,
    Other,
}

impl InstallMethod {
    pub fn detect() -> Self {
        let exe = std::env::current_exe().ok();
        Self::from_paths(&kiana_core::config::get_package_dir(), exe.as_deref())
    }

    pub fn from_paths(package_dir: &Path, exe: Option<&Path>) -> Self {
        if exe.is_some_and(|path| standalone_root(path).is_some())
            || standalone_root(package_dir).is_some()
        {
            return Self::Standalone;
        }

        let paths = format!(
            "{}/\0{}/",
            package_dir.display(),
            exe.unwrap_or_else(|| Path::new("")).display(),
        )
        .to_ascii_lowercase()
        .replace('\\', "/");
        if paths.contains("/cellar/kiana/") || paths.contains("/homebrew/opt/kiana/") {
            return Self::Brew;
        }
        if paths.contains("/vite-plus/") || paths.contains("/.vite-plus/") {
            return Self::VitePlus;
        }
        use kiana_core::config::InstallMethod as CoreMethod;
        match kiana_core::config::detect_install_method_from(
            &package_dir.to_string_lossy(),
            exe.map(Path::to_string_lossy).as_deref(),
        ) {
            CoreMethod::Npm => Self::Npm,
            CoreMethod::Bun | CoreMethod::BunBinary => Self::Bun,
            CoreMethod::Pnpm => Self::Pnpm,
            CoreMethod::Yarn | CoreMethod::Unknown => Self::Other,
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Standalone => "standalone",
            Self::Npm => "npm",
            Self::Bun => "bun",
            Self::Pnpm => "pnpm",
            Self::VitePlus => "vite-plus",
            Self::Brew => "brew",
            Self::Other => "other",
        }
    }
}

/// The running executable may already have resolved the launcher symlink through
/// current to releases/<version>/bin. Accept both paths for the same install.
pub(crate) fn standalone_root(path: &Path) -> Option<PathBuf> {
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

pub(crate) fn active_release(root: &Path) -> Option<PathBuf> {
    let current = root.join("current");
    let releases = root.join("releases").canonicalize().ok()?;
    #[cfg(windows)]
    if current
        .symlink_metadata()
        .is_ok_and(|metadata| metadata.is_file())
    {
        let version = std::fs::read_to_string(&current).ok()?;
        let version = crate::self_update::action::normalize_version(&version).ok()?;
        let target = releases.join(version);
        return target.join("bin/kiana.exe").is_file().then_some(target);
    }
    let target = current.canonicalize().ok()?;
    (target.parent()? == releases && target.join("bin").is_dir()).then_some(target)
}

pub(crate) fn process_install_root() -> Option<PathBuf> {
    std::env::current_exe()
        .ok()
        .as_deref()
        .and_then(standalone_root)
        .or_else(|| standalone_root(&kiana_core::config::get_package_dir()))
}
