//! 从程序位置判断安装方式，为更新提示选择适用的安装渠道。

use std::path::Path;

use kiana_core::updates::standalone_root;
pub(crate) use kiana_core::updates::{active_release, process_install_root};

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
