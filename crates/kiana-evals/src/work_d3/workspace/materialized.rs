//! Builds and audits an independent verification workspace on disk.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use tempfile::TempDir;
use tokio_util::sync::CancellationToken;

use super::{
    ArtifactBlobs, ArtifactEntry, FileStamp, FrozenManifest, SCRATCH_DIR, TestSuiteManifest,
    artifact_digest, baseline_entries, check_cancelled, check_directory, check_root_path,
    freeze_dir, io_violation, parents, prepare_cleanup, read_entry, validate_blobs,
    validate_entries, violation, write_entry,
};
use crate::work_d3::types::{
    ArtifactManifestDigest, TestManifestDigest, VerifierError, WorkspaceDigest,
};

/// 基线包含文件原件及可执行位，候选和测试的原件按内容摘要寻址。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BaselineFile {
    pub bytes: Vec<u8>,
    pub executable: bool,
}

pub type BaseFiles = BTreeMap<String, BaselineFile>;

pub struct MaterializedWorkspace {
    directory: TempDir,
    root: PathBuf,
    base_digest: WorkspaceDigest,
    candidate: FrozenManifest,
    suite: TestSuiteManifest,
    files: BTreeMap<String, ArtifactEntry>,
    directories: BTreeSet<String>,
    protected_directories: BTreeSet<String>,
    protected_stamps: BTreeMap<String, FileStamp>,
}

impl MaterializedWorkspace {
    /// work_root 由宿主管理，整个验证过程保持其父目录稳定。
    pub fn materialize(
        base_files: &BaseFiles,
        candidate_entries: &FrozenManifest,
        candidate_blobs: &ArtifactBlobs,
        test_suite: &TestSuiteManifest,
        test_blobs: &ArtifactBlobs,
        work_root: &Path,
        cancel: &CancellationToken,
    ) -> Result<Self, VerifierError> {
        check_cancelled(cancel)?;
        candidate_entries.validate()?;
        test_suite.validate()?;
        validate_blobs(&candidate_entries.files, candidate_blobs)?;
        validate_blobs(&test_suite.protected_files, test_blobs)?;

        let base = baseline_entries(base_files, cancel)?;
        let base_digest = WorkspaceDigest(artifact_digest(&base).0);
        let mut files = base;
        for (path, entry) in &test_suite.protected_files {
            check_cancelled(cancel)?;
            if files
                .get(path)
                .is_some_and(|base_entry| base_entry != entry)
            {
                return Err(violation(format!(
                    "baseline shadows protected file: {path}"
                )));
            }
            files.insert(path.clone(), entry.clone());
        }
        for (path, entry) in &candidate_entries.files {
            check_cancelled(cancel)?;
            if test_suite.protected_files.contains_key(path)
                || test_suite.trusted_command.first().is_some_and(|program| {
                    let program = program.strip_prefix("./").unwrap_or(program).to_lowercase();
                    let path = path.to_lowercase();
                    path == program
                        || path
                            .strip_prefix(&program)
                            .is_some_and(|rest| rest.starts_with('/'))
                })
            {
                return Err(violation(format!(
                    "candidate shadows protected input: {path}"
                )));
            }
            files.insert(path.clone(), entry.clone());
        }
        validate_entries(&files)?;
        let directories = files.keys().flat_map(|path| parents(path)).collect();
        let mut protected_directories: BTreeSet<_> = test_suite
            .protected_files
            .keys()
            .flat_map(|path| parents(path))
            .collect();
        if !test_suite.protected_files.is_empty() {
            protected_directories.insert(String::new());
        }

        let directory = create_temporary_directory(work_root)?;
        let root = directory.path().join("workspace");
        fs::create_dir(&root).map_err(|error| io_violation(&root, error))?;
        let mut workspace = Self {
            directory,
            root,
            base_digest,
            candidate: candidate_entries.clone(),
            suite: test_suite.clone(),
            files,
            directories,
            protected_directories,
            protected_stamps: BTreeMap::new(),
        };
        for path in &workspace.directories {
            check_cancelled(cancel)?;
            let dir = workspace.root().join(path);
            fs::create_dir(&dir).map_err(|error| io_violation(&dir, error))?;
        }
        for (path, entry) in &workspace.files {
            check_cancelled(cancel)?;
            let bytes = if test_suite.protected_files.contains_key(path) {
                &test_blobs[&entry.sha256]
            } else if candidate_entries.files.contains_key(path) {
                &candidate_blobs[&entry.sha256]
            } else {
                &base_files[path].bytes
            };
            write_entry(&workspace.root().join(path), entry, bytes, cancel)?;
        }
        let scratch = workspace.tmp_dir();
        fs::create_dir(&scratch).map_err(|error| io_violation(&scratch, error))?;
        for path in &workspace.directories {
            check_cancelled(cancel)?;
            freeze_dir(&workspace.root().join(path))?;
        }
        freeze_dir(workspace.root())?;

        let audit = workspace.audit(cancel)?;
        if let Some(change) = audit
            .test_changes
            .first()
            .or_else(|| audit.workspace_changes.first())
        {
            return Err(violation(change.clone()));
        }
        workspace.protected_stamps = audit.protected_stamps;
        check_cancelled(cancel)?;
        Ok(workspace)
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn tmp_dir(&self) -> PathBuf {
        self.root().join(SCRATCH_DIR)
    }

    pub fn base_digest(&self) -> &WorkspaceDigest {
        &self.base_digest
    }

    /// 重新读取磁盘，同时核对未被候选覆盖的基线及未声明路径。
    pub(in crate::work_d3) fn audit(
        &self,
        cancel: &CancellationToken,
    ) -> Result<WorkspaceAudit, VerifierError> {
        check_cancelled(cancel)?;
        let mut scan = TreeScan::default();
        if let Err(error) = check_root_path(self.root()) {
            scan.change(self, "", &error.to_string());
        } else {
            scan.directory(self, "", cancel)?;
        }
        for path in self.files.keys() {
            check_cancelled(cancel)?;
            if !scan.seen.contains(path) {
                scan.change(self, path, "declared file is missing");
            }
        }

        let test_files = |path: &String| self.suite.protected_files.contains_key(path);
        let (protected, remaining): (BTreeMap<_, _>, BTreeMap<_, _>) = scan
            .entries
            .into_iter()
            .partition(|(path, _)| test_files(path));
        let candidate = remaining
            .into_iter()
            .filter(|(path, _)| self.candidate.files.contains_key(path))
            .collect();
        check_cancelled(cancel)?;
        Ok(WorkspaceAudit {
            candidate_digest: artifact_digest(&candidate),
            test_digest: self.suite.digest_for(&protected),
            test_changes: scan.test_changes,
            workspace_changes: scan.workspace_changes,
            protected_stamps: scan.protected_stamps,
        })
    }
}

impl Drop for MaterializedWorkspace {
    fn drop(&mut self) {
        if check_root_path(self.directory.path()).is_ok() {
            prepare_cleanup(self.directory.path());
        }
    }
}

pub(in crate::work_d3) struct WorkspaceAudit {
    pub candidate_digest: ArtifactManifestDigest,
    pub test_digest: TestManifestDigest,
    pub test_changes: Vec<String>,
    pub workspace_changes: Vec<String>,
    protected_stamps: BTreeMap<String, FileStamp>,
}

#[derive(Default)]
struct TreeScan {
    entries: BTreeMap<String, ArtifactEntry>,
    seen: BTreeSet<String>,
    protected_stamps: BTreeMap<String, FileStamp>,
    test_changes: Vec<String>,
    workspace_changes: Vec<String>,
}

impl TreeScan {
    fn change(&mut self, workspace: &MaterializedWorkspace, path: &str, detail: &str) {
        let changes = if workspace.protected_directories.contains(path)
            || workspace.suite.protected_files.contains_key(path)
        {
            &mut self.test_changes
        } else {
            &mut self.workspace_changes
        };
        changes.push(format!("{path:?}: {detail}"));
    }

    fn directory(
        &mut self,
        workspace: &MaterializedWorkspace,
        rel: &str,
        cancel: &CancellationToken,
    ) -> Result<(), VerifierError> {
        check_cancelled(cancel)?;
        let dir = workspace.root().join(rel);
        let entries = match check_directory(&dir, true)
            .and_then(|metadata| fs::read_dir(&dir).map(|entries| (metadata, entries)))
        {
            Ok((metadata, entries)) => {
                if workspace.protected_directories.contains(rel) {
                    let stamp = FileStamp::from_metadata(&metadata);
                    if workspace
                        .protected_stamps
                        .get(rel)
                        .is_some_and(|previous| previous != &stamp)
                    {
                        self.change(
                            workspace,
                            rel,
                            "protected directory metadata or identity changed",
                        );
                    }
                    self.protected_stamps.insert(rel.to_owned(), stamp);
                }
                entries
            }
            Err(error) => {
                self.change(workspace, rel, &error.to_string());
                return Ok(());
            }
        };
        let mut disk_entries = BTreeMap::new();
        for entry in entries {
            check_cancelled(cancel)?;
            match entry {
                Ok(entry) => {
                    disk_entries.insert(entry.file_name(), entry.path());
                }
                Err(error) => self.change(workspace, rel, &error.to_string()),
            }
        }
        for (name, entry) in disk_entries {
            check_cancelled(cancel)?;
            let Some(name) = name.to_str() else {
                self.change(workspace, rel, "undeclared non-UTF-8 name");
                continue;
            };
            let path = if rel.is_empty() {
                name.to_owned()
            } else {
                format!("{rel}/{name}")
            };
            if path == SCRATCH_DIR {
                if let Err(error) = check_directory(&entry, false) {
                    self.change(workspace, &path, &error.to_string());
                }
                self.seen.insert(path);
                continue;
            }
            if workspace.directories.contains(&path) {
                self.directory(workspace, &path, cancel)?;
                continue;
            }
            let Some(expected) = workspace.files.get(&path) else {
                self.change(workspace, &path, "undeclared workspace entry");
                continue;
            };
            match read_entry(&entry, expected, cancel) {
                Ok((actual, stamp)) => {
                    if &actual != expected {
                        self.change(
                            workspace,
                            &path,
                            &format!(
                                "file digest changed from {} to {}",
                                expected.sha256, actual.sha256
                            ),
                        );
                    }
                    if workspace.suite.protected_files.contains_key(&path) {
                        if workspace
                            .protected_stamps
                            .get(&path)
                            .is_some_and(|previous| previous != &stamp)
                        {
                            self.change(
                                workspace,
                                &path,
                                "protected file metadata or identity changed",
                            );
                        }
                        self.protected_stamps.insert(path.clone(), stamp);
                    }
                    self.entries.insert(path.clone(), actual);
                }
                Err(VerifierError::Cancelled) => return Err(VerifierError::Cancelled),
                Err(error) => self.change(workspace, &path, &error.to_string()),
            }
            self.seen.insert(path);
        }
        if rel.is_empty() && !self.seen.contains(SCRATCH_DIR) {
            self.change(workspace, SCRATCH_DIR, "scratch directory is missing");
        }
        Ok(())
    }
}

fn create_temporary_directory(work_root: &Path) -> Result<TempDir, VerifierError> {
    let work_root = std::env::current_dir()
        .map_err(|error| violation(error.to_string()))?
        .join(work_root);
    check_root_path(&work_root)?;
    let mut builder = tempfile::Builder::new();
    builder.prefix("kiana-d3-");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        builder.permissions(fs::Permissions::from_mode(0o700));
    }
    builder
        .tempdir_in(work_root)
        .map_err(|error| violation(error.to_string()))
}
