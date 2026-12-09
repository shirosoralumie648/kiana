use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};

use super::{WSL_PROTECTED_PATHS, WslVersion, path_string};
use crate::execution_policy::resolve_ambient_path;
use crate::policy::unreadable::PathSource;
use crate::{SandboxError, SandboxPolicy};

pub(super) fn mask_unreadable(
    output: &mut Vec<String>,
    policy: &SandboxPolicy,
    cwd: &Path,
    wsl: WslVersion,
) -> Result<(), SandboxError> {
    let paths = policy
        .unreadable_path_variants_by_source(cwd)
        .map_err(|error| SandboxError::Unavailable {
            policy: policy.label(),
            reason: format!("could not resolve unreadable sandbox paths: {error}"),
        })?;
    let mut targets = Vec::new();
    for (path, source) in paths {
        match path.canonicalize() {
            Ok(resolved) => targets.push((resolved, false, source)),
            Err(error) if error.kind() == ErrorKind::NotFound => {}
            Err(error)
                if source == PathSource::Ambient && error.kind() == ErrorKind::PermissionDenied =>
            {
                if let Some(parent) = inaccessible_ambient_parent(&path)
                    .map_err(|error| mask_error(policy, &path, error))?
                {
                    targets.push((parent, false, source));
                }
            }
            Err(error) => return Err(mask_error(policy, &path, error)),
        }
    }
    if wsl == WslVersion::Wsl2 {
        targets.extend(
            WSL_PROTECTED_PATHS.map(|path| (PathBuf::from(path), true, PathSource::Explicit)),
        );
    }
    targets.sort_unstable_by(|(left, _, _), (right, _, _)| {
        left.components()
            .count()
            .cmp(&right.components().count())
            .then_with(|| left.cmp(right))
    });
    let mut masked = Vec::<PathBuf>::new();
    for (path, wsl_directory, source) in targets {
        if masked.iter().any(|parent| path.starts_with(parent)) {
            continue;
        }
        let is_directory = match path.metadata() {
            Ok(metadata) => metadata.is_dir(),
            Err(error) if error.kind() == ErrorKind::NotFound && wsl_directory => true,
            Err(error)
                if source == PathSource::Ambient && error.kind() == ErrorKind::PermissionDenied =>
            {
                continue;
            }
            Err(error) => return Err(mask_error(policy, &path, error)),
        };
        let target = path_string(&path)?;
        if is_directory {
            output.extend(
                [
                    "--perms",
                    "000",
                    "--tmpfs",
                    &target,
                    "--remount-ro",
                    &target,
                ]
                .map(String::from),
            );
        } else {
            output.extend(["--ro-bind", "/dev/null", &target].map(String::from));
        }
        masked.push(path);
    }
    Ok(())
}

fn inaccessible_ambient_parent(path: &Path) -> io::Result<Option<PathBuf>> {
    // Mask the directory that already prevents traversal. A sandbox process may
    // otherwise change its mode when the directory lies under a writable bind.
    let resolved = resolve_ambient_path(path)?;
    for parent in resolved
        .ancestors()
        .skip(1)
        .take_while(|path| path.parent().is_some())
    {
        match parent.canonicalize() {
            Ok(path) => return Ok(Some(path)),
            Err(error) if error.kind() == ErrorKind::PermissionDenied => {}
            Err(error) => return Err(error),
        }
    }
    Ok(None)
}

fn mask_error(policy: &SandboxPolicy, path: &Path, error: io::Error) -> SandboxError {
    SandboxError::Unavailable {
        policy: policy.label(),
        reason: format!("could not mask unreadable path {}: {error}", path.display()),
    }
}
