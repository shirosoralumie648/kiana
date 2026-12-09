//! Optional managed package fingerprints. Records live outside package directories.

use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Path, PathBuf};

use kiana_config::atomic_file::{AtomicWriteMode, write_atomic};
use kiana_config::settings::audit::{hash_bytes, strip_hash_prefix};

use super::parse::ParsedSource;
use super::types::InstallScope;
use super::{DefaultPackageManager, PackageManagerError, err};
use crate::diagnostics::{DiagnosticKind, ResourceDiagnostic};

const RECORD_DIRECTORY: &str = "package-integrity";
const NPM_RECORD_PREFIX: &str = "sha256-tree-v1:npm:";
const GIT_RECORD_PREFIX: &str = "sha256-tree-v1:git:";
const HASH_HEX_LEN: usize = 64;
const FILE_CHUNK_BYTES: u64 = 64 * 1024;

impl DefaultPackageManager {
    /// Store a fingerprint for an already installed package whose contents have been reviewed.
    pub fn record_managed_package_integrity(
        &self,
        source: &str,
        scope: InstallScope,
    ) -> Result<(), PackageManagerError> {
        let (path, git_checkout) = self.managed_integrity_root(source, scope)?;
        self.write_package_integrity(&path, git_checkout)
    }

    /// Verify a managed package against its stored fingerprint. Returns false when no record exists.
    pub fn verify_managed_package_integrity(
        &self,
        source: &str,
        scope: InstallScope,
    ) -> Result<bool, PackageManagerError> {
        let (path, _) = self.managed_integrity_root(source, scope)?;
        self.check_package_integrity(&path)
    }

    fn managed_integrity_root(
        &self,
        source: &str,
        scope: InstallScope,
    ) -> Result<(String, bool), PackageManagerError> {
        let scope = scope.as_source_scope();
        match self.parse_source(source)? {
            ParsedSource::Npm(npm) => Ok((self.get_managed_npm_install_path(&npm, scope)?, false)),
            ParsedSource::Git(git) => Ok((self.get_git_install_path(&git, scope)?, true)),
            ParsedSource::Local(_) => Err(err(
                "Integrity records require a managed npm or Git package",
            )),
        }
    }

    fn integrity_record_path(&self, package_path: &str) -> io::Result<PathBuf> {
        let root = Path::new(self.agent_dir()).join(RECORD_DIRECTORY);
        match fs::symlink_metadata(&root) {
            Ok(metadata) if !metadata.is_dir() => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "invalid integrity record directory",
                ));
            }
            Ok(_) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
        Ok(root.join(sha256_hex(package_path.as_bytes())))
    }

    pub(crate) fn record_package_integrity(
        &self,
        package_path: &str,
        git_checkout: bool,
    ) -> Result<(), PackageManagerError> {
        if self.verify_integrity {
            self.write_package_integrity(package_path, git_checkout)?;
        }
        Ok(())
    }

    fn write_package_integrity(
        &self,
        package_path: &str,
        git_checkout: bool,
    ) -> Result<(), PackageManagerError> {
        let write = || -> io::Result<()> {
            let path = self.integrity_record_path(package_path)?;
            let digest = package_digest(Path::new(package_path), git_checkout)?;
            if let Some(parent) = path.parent() {
                fs::create_dir_all(parent)?;
            }
            write_atomic(&path, digest.as_bytes(), AtomicWriteMode::Private)
        };
        write().map_err(|error| integrity_diagnostic(package_path, error))
    }

    pub(crate) fn verify_recorded_package(
        &self,
        package_path: &str,
    ) -> Result<(), PackageManagerError> {
        if self.verify_integrity && Path::new(package_path).exists() {
            self.check_package_integrity(package_path)?;
        }
        Ok(())
    }

    fn check_package_integrity(&self, package_path: &str) -> Result<bool, PackageManagerError> {
        let verify = || -> io::Result<bool> {
            let path = self.integrity_record_path(package_path)?;
            match fs::symlink_metadata(&path) {
                Ok(metadata) if metadata.is_file() => {}
                Ok(_) => {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "invalid integrity record file",
                    ));
                }
                Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
                Err(error) => return Err(error),
            }
            let mut expected = Vec::new();
            File::open(&path)?
                .take((GIT_RECORD_PREFIX.len() + HASH_HEX_LEN + 1) as u64)
                .read_to_end(&mut expected)?;
            let git_checkout = expected.starts_with(GIT_RECORD_PREFIX.as_bytes());
            let actual = package_digest(Path::new(package_path), git_checkout)?;
            if expected != actual.as_bytes() {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "SHA-256 fingerprint mismatch",
                ));
            }
            Ok(true)
        };
        verify().map_err(|error| integrity_diagnostic(package_path, error))
    }

    pub(crate) fn remove_package_integrity(
        &self,
        package_path: &str,
    ) -> Result<(), PackageManagerError> {
        let remove = || -> io::Result<()> {
            let path = self.integrity_record_path(package_path)?;
            match fs::remove_file(path) {
                Ok(_) => Ok(()),
                Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
                Err(error) => Err(error),
            }
        };
        let result = remove();
        if self.verify_integrity {
            result.map_err(|error| integrity_diagnostic(package_path, error))?;
        }
        Ok(())
    }
}

fn integrity_diagnostic(package_path: &str, error: io::Error) -> PackageManagerError {
    let diagnostic = ResourceDiagnostic {
        kind: DiagnosticKind::Warning,
        message: format!("Package integrity check failed for {package_path}: {error}"),
        path: Some(package_path.to_string()),
        collision: None,
    };
    tracing::warn!(?diagnostic, "Managed package integrity failure");
    err(diagnostic.message)
}

/// Hash installed files, including symlink targets, in a stable order. Ignore Git's working metadata.
/// Chunk records are chained into the digest so binary files need only one fixed-size buffer.
fn package_digest(path: &Path, git_checkout: bool) -> io::Result<String> {
    let root = path.canonicalize()?;
    if !root.is_dir() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "package root is not a directory",
        ));
    }
    let prefix = if git_checkout {
        GIT_RECORD_PREFIX
    } else {
        NPM_RECORD_PREFIX
    };
    let mut digest = DirectoryDigest::new(prefix);
    let git_metadata = root.join(".git");
    let mut paths = vec![root.clone()];
    while let Some(path) = paths.pop() {
        if git_checkout && path == git_metadata {
            continue;
        }
        let relative = path.strip_prefix(&root).map_err(io::Error::other)?;
        let metadata = fs::symlink_metadata(&path)?;
        let name = relative.as_os_str().as_encoded_bytes();
        if metadata.is_symlink() {
            digest.update(b'L', name);
            digest.update(b'T', fs::read_link(&path)?.as_os_str().as_encoded_bytes());
        } else if metadata.is_dir() {
            digest.update(b'D', name);
            let mut entries = fs::read_dir(&path)?.collect::<io::Result<Vec<_>>>()?;
            entries.sort_unstable_by_key(|entry| std::cmp::Reverse(entry.file_name()));
            paths.extend(entries.into_iter().map(|entry| entry.path()));
        } else if metadata.is_file() {
            digest.update(b'F', name);
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let executable = metadata.permissions().mode() & 0o111;
                digest.update(b'M', &executable.to_le_bytes());
            }
            digest.update_file(File::open(&path)?)?;
        } else {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "package contains a special file",
            ));
        }
    }
    Ok(format!("{prefix}{}", digest.state))
}

fn sha256_hex(bytes: &[u8]) -> String {
    strip_hash_prefix(&hash_bytes(bytes)).to_owned()
}

struct DirectoryDigest {
    state: String,
    buffer: Vec<u8>,
}

impl DirectoryDigest {
    fn new(prefix: &str) -> Self {
        Self {
            state: sha256_hex(prefix.as_bytes()),
            buffer: Vec::new(),
        }
    }

    fn update(&mut self, kind: u8, bytes: &[u8]) {
        self.buffer.clear();
        self.buffer.extend_from_slice(self.state.as_bytes());
        self.buffer.push(kind);
        self.buffer
            .extend_from_slice(&(bytes.len() as u64).to_le_bytes());
        self.buffer.extend_from_slice(bytes);
        self.state = sha256_hex(&self.buffer);
    }

    fn update_file(&mut self, mut file: File) -> io::Result<()> {
        let mut buffer = Vec::with_capacity(FILE_CHUNK_BYTES as usize);
        loop {
            buffer.clear();
            let len = file
                .by_ref()
                .take(FILE_CHUNK_BYTES)
                .read_to_end(&mut buffer)?;
            if len == 0 {
                break;
            }
            self.update(b'C', &buffer);
        }
        Ok(())
    }
}
