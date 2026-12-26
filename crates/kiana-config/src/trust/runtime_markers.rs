//! Runtime declaration files that require the project trust decision.

use std::path::Path;

use super::manager::join_path;

/// Files and directories in the current directory whose presence means the
/// project can influence which runtime programs or environment variables run.
pub(super) const RUNTIME_DECLARATION_MARKERS: [&str; 23] = [
    ".venv",
    ".conda",
    ".nvmrc",
    ".python-version",
    ".tool-versions",
    "mise.toml",
    ".mise.toml",
    "pyproject.toml",
    "poetry.lock",
    "poetry.toml",
    "uv.lock",
    "environment.yml",
    "environment.yaml",
    "package.json",
    "rust-toolchain.toml",
    "rust-toolchain",
    "go.mod",
    ".java-version",
    ".sdkmanrc",
    "pom.xml",
    "build.gradle",
    "build.gradle.kts",
    ".envrc",
];

pub(super) fn present(current_dir: &str) -> bool {
    RUNTIME_DECLARATION_MARKERS.iter().any(|name| {
        Path::new(&join_path(&[current_dir, name]))
            .symlink_metadata()
            .is_ok()
    })
}
