use std::collections::BTreeSet;
use std::fs::{self, Permissions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

use super::filesystem::{EntryKind, WorkspaceFiles};
use super::{FileRole, NativeError, TaskFile, TaskSpec};

struct ProtectedTest {
    path: PathBuf,
    content: Vec<u8>,
    permissions: Permissions,
    digest: [u8; 32],
}

/// Capture test truth before agent execution. Only candidate files are staged in its workspace.
pub(super) fn reset_workspace(
    task: &TaskSpec,
    workspace: &WorkspaceFiles,
) -> Result<TestTruth, NativeError> {
    let source = WorkspaceFiles::open(&task.root)?;
    let mut tests = Vec::new();
    let mut destinations = BTreeSet::new();
    for entry in &task.files {
        let mut file = source.read_file(Path::new(&entry.path))?;
        let permissions = file.metadata()?.permissions();
        let relative = role_relative_path(entry);
        // Normalize separators and CurDir before comparing declarations.
        let path: PathBuf = Path::new(relative).components().collect();
        workspace.safe_join(&path)?;
        if !destinations.insert(path.clone()) {
            return Err(NativeError::task(
                &task.id,
                format!("duplicate workspace fixture `{}`", path.display()),
            ));
        }
        if entry.role == FileRole::Test {
            let mut content = Vec::new();
            file.read_to_end(&mut content)?;
            tests.push(ProtectedTest {
                path,
                digest: Sha256::digest(&content).into(),
                content,
                permissions,
            });
        } else {
            let mut destination = workspace.write_file(&path)?;
            io::copy(&mut file, &mut destination)?;
            destination.set_permissions(permissions)?;
        }
    }
    Ok(TestTruth { tests })
}

pub(super) fn role_relative_path(file: &TaskFile) -> &str {
    file.path
        .strip_prefix(file.role.directory())
        .and_then(|rest| rest.strip_prefix('/'))
        .unwrap_or(&file.path)
}

pub(super) struct TestTruth {
    tests: Vec<ProtectedTest>,
}

pub(super) enum VerificationError {
    Tampered(String),
    Io(io::Error),
}

impl From<io::Error> for VerificationError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

impl TestTruth {
    pub(super) fn stage(
        &self,
        workspace: &WorkspaceFiles,
        verification_root: &VerificationWorkspace,
    ) -> Result<VerificationWorkspace, VerificationError> {
        for test in &self.tests {
            if !matches!(workspace.exists(&test.path), Ok(false)) {
                return Err(VerificationError::Tampered(format!(
                    "candidate occupied protected test path `{}`",
                    test.path.display()
                )));
            }
        }

        let cleanup = VerificationWorkspace::create(&verification_root.path)?;
        let verification = WorkspaceFiles::open(&cleanup.path)?;
        copy_candidate(workspace, &verification, Path::new(""))?;
        for test in &self.tests {
            if verification.exists(&test.path)? {
                return Err(VerificationError::Tampered(format!(
                    "candidate occupied protected test path `{}`",
                    test.path.display()
                )));
            }
            let mut file = verification.write_file(&test.path)?;
            file.write_all(&test.content)?;
            file.set_permissions(test.permissions.clone())?;
        }
        self.verify(&cleanup)?;
        Ok(cleanup)
    }

    pub(super) fn verify(
        &self,
        workspace: &VerificationWorkspace,
    ) -> Result<(), VerificationError> {
        let verification = WorkspaceFiles::open(&workspace.path)?;
        for test in &self.tests {
            let digest = verification.read_file(&test.path).and_then(|mut file| {
                let mut hasher = Sha256::new();
                let mut buffer = [0; 8192];
                loop {
                    let read = file.read(&mut buffer)?;
                    if read == 0 {
                        break;
                    }
                    hasher.update(&buffer[..read]);
                }
                let digest: [u8; 32] = hasher.finalize().into();
                Ok(digest)
            });
            if !matches!(digest, Ok(actual) if actual == test.digest) {
                return Err(VerificationError::Tampered(format!(
                    "protected test changed: `{}`",
                    test.path.display()
                )));
            }
        }
        Ok(())
    }
}

pub(super) struct VerificationWorkspace {
    pub(super) path: PathBuf,
}

impl VerificationWorkspace {
    pub(super) fn create(parent: &Path) -> io::Result<Self> {
        let path = parent.join(format!("verify-{}", uuid::Uuid::new_v4()));
        let builder = &mut fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        builder.create(&path)?;
        Ok(Self { path })
    }
}

impl Drop for VerificationWorkspace {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn copy_candidate(
    source: &WorkspaceFiles,
    destination: &WorkspaceFiles,
    prefix: &Path,
) -> Result<(), VerificationError> {
    for (name, kind) in source.list(prefix)? {
        let path = prefix.join(name);
        match kind {
            EntryKind::Unsafe => {
                return Err(VerificationError::Tampered(format!(
                    "candidate contains an unsafe entry at `{}`",
                    path.display()
                )));
            }
            EntryKind::Directory => {
                fs::create_dir(destination.safe_join(&path)?)?;
                copy_candidate(source, destination, &path)?;
            }
            EntryKind::File => {
                let mut existing = source.read_file(&path).map_err(|error| {
                    if error.kind() == io::ErrorKind::InvalidInput {
                        VerificationError::Tampered(error.to_string())
                    } else {
                        error.into()
                    }
                })?;
                let mut copied = destination.write_file(&path)?;
                io::copy(&mut existing, &mut copied)?;
                copied.set_permissions(existing.metadata()?.permissions())?;
            }
        }
    }
    Ok(())
}
