use std::path::{Path, PathBuf};

use crate::{SandboxError, SandboxPolicy, normalize_lexical, resolve_real_path};

pub(crate) const WSL_PROTECTED_PATHS: [&str; 2] = ["/run/WSL", "/mnt/wslg/distro"];

/// Parsed Linux kernel environment for the WSL filesystem guards.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum WslVersion {
    /// Native Linux kernel.
    Native,
    /// First-generation Windows Subsystem for Linux, without user namespaces.
    Wsl1,
    /// WSL2 or a kernel with WSLg's duplicate host-root mount.
    Wsl2,
}

impl WslVersion {
    /// Detect explicit WSL versions and the legacy Microsoft kernel spelling.
    pub fn from_proc_version(version: &str) -> Self {
        let release = version
            .strip_prefix("Linux version ")
            .and_then(|version| version.split_ascii_whitespace().next())
            .unwrap_or(version)
            .to_ascii_lowercase();
        if let Some(generation) = release.split("wsl").skip(1).find_map(|marker| {
            let digits: String = marker.chars().take_while(char::is_ascii_digit).collect();
            digits.parse::<u32>().ok()
        }) {
            return if generation == 1 {
                Self::Wsl1
            } else {
                Self::Wsl2
            };
        }
        if release.contains("microsoft-standard") || release.contains("wsl") {
            Self::Wsl2
        } else if release.contains("microsoft") {
            Self::Wsl1
        } else {
            Self::Native
        }
    }
}

pub(super) fn current_wsl_version(policy: &SandboxPolicy) -> Result<WslVersion, SandboxError> {
    let kernel_version = std::fs::read_to_string("/proc/version").map_err(|error| {
        unavailable(
            policy,
            format!("cannot determine WSL support from /proc/version: {error}"),
        )
    })?;
    let wsl = WslVersion::from_proc_version(&kernel_version);
    if wsl == WslVersion::Native {
        for path in WSL_PROTECTED_PATHS {
            if Path::new(path)
                .try_exists()
                .map_err(|error| unavailable(policy, format!("cannot inspect {path}: {error}")))?
            {
                return Ok(WslVersion::Wsl2);
            }
        }
    }
    Ok(wsl)
}

pub(crate) fn ensure_supported_wsl(policy: &SandboxPolicy) -> Result<WslVersion, SandboxError> {
    let version = current_wsl_version(policy)?;
    check_version(policy, version)?;
    Ok(version)
}

pub(super) fn check_version(
    policy: &SandboxPolicy,
    version: WslVersion,
) -> Result<(), SandboxError> {
    if version == WslVersion::Wsl1 {
        return Err(unavailable(
            policy,
            "WSL1 does not support Linux sandbox isolation; use WSL2",
        ));
    }
    Ok(())
}

pub(super) fn check_arguments(
    policy: &SandboxPolicy,
    cwd: &Path,
    program: &str,
    args: &[String],
) -> Result<(), SandboxError> {
    for path in std::iter::once(cwd)
        .chain(policy.writable_roots().iter().map(PathBuf::as_path))
        .chain(policy.read_only_subpaths().iter().map(PathBuf::as_path))
        .chain(policy.readable_paths().iter().map(PathBuf::as_path))
        .chain(argument_path(program))
    {
        check_path(policy, cwd, path, false)?;
    }
    // A shell command string can look like a path or contain very long components.
    // The protected mounts are still hidden from code executed by the interpreter.
    let script = inline_script_argument(program, args);
    for (index, arg) in args.iter().enumerate() {
        if Some(index) != script
            && let Some(path) = argument_path(arg)
        {
            check_path(policy, cwd, path, true)?;
        }
    }
    Ok(())
}

fn inline_script_argument(program: &str, args: &[String]) -> Option<usize> {
    let shell = Path::new(program).file_name()?.to_str()?;
    if !matches!(
        shell,
        "sh" | "bash" | "dash" | "zsh" | "ksh" | "ash" | "fish"
    ) {
        return None;
    }
    args.iter()
        .take_while(|arg| arg.starts_with('-') && arg.as_str() != "--")
        .position(|arg| {
            arg.as_str() == "--command" || (!arg.starts_with("--") && arg[1..].contains('c'))
        })
        .map(|index| index + 1)
}

fn argument_path(value: &str) -> Option<&Path> {
    let value = match value.split_once('=') {
        Some((key, value)) if !key.contains('/') => value,
        _ if value.starts_with('-') => return None,
        _ => value,
    };
    let value = value.strip_prefix("file://").unwrap_or(value);
    (value.contains('/') && !value.contains("://") && !value.contains(['\r', '\n']))
        .then(|| Path::new(value))
}

fn check_path(
    policy: &SandboxPolicy,
    cwd: &Path,
    path: &Path,
    argument: bool,
) -> Result<(), SandboxError> {
    let absolute = if path.is_absolute() || path == cwd {
        path.to_path_buf()
    } else {
        cwd.join(path)
    };
    let protected = |path: &Path| {
        WSL_PROTECTED_PATHS
            .iter()
            .any(|mount| path.starts_with(mount))
    };
    let blocked = || {
        unavailable(
            policy,
            format!(
                "path is inside a protected WSL mount: {}",
                absolute.display()
            ),
        )
    };
    if protected(&normalize_lexical(&absolute)) {
        return Err(blocked());
    }
    match resolve_real_path(&absolute) {
        Ok(resolved) if protected(&resolved) => Err(blocked()),
        Ok(_) => Ok(()),
        Err(error) if argument && error.raw_os_error() == Some(libc::ENAMETOOLONG) => Ok(()),
        Err(error) => Err(unavailable(
            policy,
            format!("cannot validate WSL path {}: {error}", absolute.display()),
        )),
    }
}

fn unavailable(policy: &SandboxPolicy, reason: impl Into<String>) -> SandboxError {
    SandboxError::Unavailable {
        policy: policy.label(),
        reason: reason.into(),
    }
}
