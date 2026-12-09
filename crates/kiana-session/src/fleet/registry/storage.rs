//! Role definition persistence and workspace trust checks.

use std::fs::{self, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

use kiana_config::atomic_file::{
    AtomicWriteMode, LockGuard, acquire_lock_sync_with_retry_at, write_atomic,
};
use serde_json::Value;

use super::{RoleDefinition, RoleDiagnostic, RoleRegistryError, RoleScope, RoleSource, definition};

/// Resolve the workspace root and accept only regular project role directories below it.
pub(super) fn project_directory(
    workspace: &Path,
    convention: &str,
    create: bool,
) -> io::Result<PathBuf> {
    let mut directory = workspace.canonicalize()?;
    for part in [convention, "agents"] {
        let candidate = directory.join(part);
        if create {
            match fs::create_dir(&candidate) {
                Ok(()) => (),
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => (),
                Err(error) => return Err(error),
            }
        }
        let metadata = candidate.symlink_metadata()?;
        let resolved = candidate.canonicalize()?;
        if !metadata.is_dir() || resolved.parent() != Some(directory.as_path()) {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "role directory must be a regular directory inside the workspace",
            ));
        }
        directory = resolved;
    }
    Ok(directory)
}

pub(super) fn role_paths(
    source: RoleSource,
    directory: &Path,
) -> (Vec<PathBuf>, Vec<RoleDiagnostic>) {
    let diagnostic = |path: &Path, error: io::Error| RoleDiagnostic {
        path: path.to_owned(),
        message: error.to_string(),
    };
    // The user directory is supplied by the host and may intentionally point to a separate
    // location. Workspace directories have already been checked component by component.
    let directory = if source == RoleSource::User {
        match directory.canonicalize() {
            Ok(directory) => directory,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return (vec![], vec![]),
            Err(error) => return (vec![], vec![diagnostic(directory, error)]),
        }
    } else {
        directory.to_owned()
    };
    let entries = match directory.read_dir() {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return (vec![], vec![]),
        Err(error) => return (vec![], vec![diagnostic(&directory, error)]),
    };
    let mut paths = Vec::new();
    let mut diagnostics = Vec::new();
    for entry in entries {
        match entry {
            Ok(entry) => {
                let path = entry.path();
                if path.extension().is_some_and(|extension| {
                    extension == "md" || (source == RoleSource::User && extension == "json")
                }) {
                    paths.push(path);
                }
            }
            Err(error) => diagnostics.push(diagnostic(&directory, error)),
        }
    }
    paths.sort_unstable();
    (paths, diagnostics)
}

pub(super) fn read_role(
    source: RoleSource,
    path: &Path,
) -> Result<RoleDefinition, RoleRegistryError> {
    let input = read_regular_file(path).map_err(|error| RoleRegistryError::io(path, error))?;
    definition::parse(source, path, &input)
}

fn read_regular_file(path: &Path) -> io::Result<String> {
    let invalid = || {
        io::Error::new(
            io::ErrorKind::PermissionDenied,
            "role must be a regular file",
        )
    };
    if !path.symlink_metadata()?.is_file() {
        return Err(invalid());
    }
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let mut file = options.open(path)?;
    if !file.metadata()?.is_file() {
        return Err(invalid());
    }
    let mut text = String::new();
    file.read_to_string(&mut text)?;
    Ok(text)
}

pub(super) fn encode(path: &Path, role: &RoleDefinition) -> Result<String, RoleRegistryError> {
    let wire = serde_json::to_value(role)
        .map_err(|error| RoleRegistryError::InvalidRole(error.to_string()))?;
    if path
        .extension()
        .is_some_and(|extension| extension == "json")
    {
        return Ok(format!(
            "{}\n",
            kiana_json::stringify_native_pretty(&wire, 2)
        ));
    }
    let Value::Object(fields) = wire else {
        return Err(RoleRegistryError::InvalidRole(
            "role must serialize to an object".to_owned(),
        ));
    };
    let mut text = "---\n".to_owned();
    for (field, value) in fields {
        if field != "body" {
            text.push_str(&field);
            text.push_str(": ");
            text.push_str(&kiana_json::stringify_native(&value));
            text.push('\n');
        }
    }
    text.push_str("---\n");
    text.push_str(role.body.trim());
    text.push('\n');
    Ok(text)
}

pub(super) fn lock(directory: &Path) -> Result<LockGuard, RoleRegistryError> {
    let path = directory.join(".role-registry.lockfile");
    acquire_lock_sync_with_retry_at(directory, &path)
        .map_err(|source| RoleRegistryError::Lock { path, source })
}

pub(super) fn create_role(path: &Path, text: &str) -> io::Result<()> {
    let directory = path
        .parent()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "missing role directory"))?;
    let mut temporary = tempfile::NamedTempFile::new_in(directory)?;
    temporary.write_all(text.as_bytes())?;
    temporary.as_file().sync_all()?;
    temporary
        .persist_noclobber(path)
        .map_err(|error| error.error)?;
    #[cfg(unix)]
    fs::File::open(directory)?.sync_all()?;
    Ok(())
}

pub(super) fn replace_role(path: &Path, text: &str, scope: RoleScope) -> io::Result<()> {
    let mode = match scope {
        RoleScope::User => AtomicWriteMode::PreserveOrPrivate,
        RoleScope::Project => AtomicWriteMode::ProjectShared,
    };
    write_atomic(path, text.as_bytes(), mode)
}
