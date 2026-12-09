//! 冻结工作区输入，并在独立目录中物化和核对它们。

use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File, Metadata, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};
use tokio_util::sync::CancellationToken;

use super::types::{
    ArtifactManifestDigest, EnvironmentDigest, FrozenSpecDigest, TestManifestDigest, VerifierError,
    WorkspaceDigest,
};
use kiana_session::work_d0::{ClauseId, Digest, IntentRevision, canonical_json_digest};

mod materialized;

pub(super) use materialized::WorkspaceAudit;
pub use materialized::{BaseFiles, BaselineFile, MaterializedWorkspace};

const MAX_JSON_INTEGER: u64 = (1 << 53) - 1;
const SCRATCH_DIR: &str = "tmp";

pub type ArtifactBlobs = BTreeMap<Digest, Vec<u8>>;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArtifactEntry {
    pub rel_path: String,
    pub sha256: Digest,
    pub byte_len: u64,
    pub executable: bool,
}

impl ArtifactEntry {
    pub fn from_bytes(rel_path: impl Into<String>, bytes: &[u8], executable: bool) -> Self {
        Self {
            rel_path: rel_path.into(),
            sha256: Digest::from_bytes(bytes),
            byte_len: bytes.len() as u64,
            executable,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FrozenManifest {
    pub files: BTreeMap<String, ArtifactEntry>,
    pub digest: ArtifactManifestDigest,
}

impl FrozenManifest {
    pub fn new(files: BTreeMap<String, ArtifactEntry>) -> Result<Self, VerifierError> {
        validate_entries(&files)?;
        let digest = artifact_digest(&files);
        Ok(Self { files, digest })
    }

    fn validate(&self) -> Result<(), VerifierError> {
        validate_entries(&self.files)?;
        if artifact_digest(&self.files) != self.digest {
            return Err(violation("candidate manifest digest mismatch"));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TestSuiteManifest {
    /// 冻结套件使用的工作区测试、配置、评分器及执行入口。
    pub protected_files: BTreeMap<String, ArtifactEntry>,
    pub required_check_ids: Vec<String>,
    pub trusted_command: Vec<String>,
    pub digest: TestManifestDigest,
}

impl TestSuiteManifest {
    pub fn new(
        protected_files: BTreeMap<String, ArtifactEntry>,
        required_check_ids: Vec<String>,
        trusted_command: Vec<String>,
    ) -> Result<Self, VerifierError> {
        let digest = suite_digest(&protected_files, &required_check_ids, &trusted_command);
        let suite = Self {
            protected_files,
            required_check_ids,
            trusted_command,
            digest,
        };
        suite.validate()?;
        Ok(suite)
    }

    pub(super) fn validate(&self) -> Result<(), VerifierError> {
        validate_entries(&self.protected_files)?;
        let mut ids = BTreeSet::new();
        for id in &self.required_check_ids {
            if id.is_empty() || id.trim() != id || !ids.insert(id) {
                return Err(violation("invalid or duplicate required check ID"));
            }
        }
        if self.trusted_command.iter().any(|arg| arg.contains('\0')) {
            return Err(violation("trusted command contains a NUL byte"));
        }
        if let Some(program) = self.trusted_command.first() {
            let program_path = Path::new(program);
            if !program_path.is_absolute()
                && (program.contains(['/', '\\']) || program_path.has_root())
                && !self
                    .protected_files
                    .contains_key(program.strip_prefix("./").unwrap_or(program))
            {
                return Err(violation(
                    "workspace runner entrypoint must be a protected file",
                ));
            }
        }
        if self.digest_for(&self.protected_files) != self.digest {
            return Err(violation("test suite manifest digest mismatch"));
        }
        Ok(())
    }

    fn digest_for(&self, entries: &BTreeMap<String, ArtifactEntry>) -> TestManifestDigest {
        suite_digest(entries, &self.required_check_ids, &self.trusted_command)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FrozenSpec {
    pub intent: IntentRevision,
    pub clauses: BTreeMap<ClauseId, String>,
    pub digest: FrozenSpecDigest,
}

impl FrozenSpec {
    pub fn new(
        intent: IntentRevision,
        clauses: BTreeMap<ClauseId, String>,
    ) -> Result<Self, VerifierError> {
        let digest = spec_digest(intent, &clauses)?;
        Ok(Self {
            intent,
            clauses,
            digest,
        })
    }

    pub(super) fn validate(&self) -> Result<(), VerifierError> {
        if spec_digest(self.intent, &self.clauses)? != self.digest {
            return Err(violation("frozen spec digest mismatch"));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EnvironmentFingerprint {
    pub os: String,
    pub arch: String,
    pub toolchain: String,
    pub env_allowlist: BTreeMap<String, String>,
    pub digest: EnvironmentDigest,
}

impl EnvironmentFingerprint {
    pub fn new(
        os: impl Into<String>,
        arch: impl Into<String>,
        toolchain: impl Into<String>,
        env_allowlist: BTreeMap<String, String>,
    ) -> Self {
        let (os, arch, toolchain) = (os.into(), arch.into(), toolchain.into());
        let digest = environment_digest(&os, &arch, &toolchain, &env_allowlist);
        Self {
            os,
            arch,
            toolchain,
            env_allowlist,
            digest,
        }
    }

    pub(super) fn validate(&self) -> Result<(), VerifierError> {
        if environment_digest(&self.os, &self.arch, &self.toolchain, &self.env_allowlist)
            != self.digest
        {
            return Err(violation("environment fingerprint digest mismatch"));
        }
        Ok(())
    }
}

fn baseline_entries(
    files: &BaseFiles,
    cancel: &CancellationToken,
) -> Result<BTreeMap<String, ArtifactEntry>, VerifierError> {
    let mut entries = BTreeMap::new();
    for (path, file) in files {
        check_cancelled(cancel)?;
        let mut hash = Sha256::new();
        for chunk in file.bytes.chunks(64 * 1024) {
            check_cancelled(cancel)?;
            hash.update(chunk);
        }
        let entry = ArtifactEntry {
            rel_path: path.clone(),
            sha256: Digest(hex::encode(hash.finalize())),
            byte_len: file.bytes.len() as u64,
            executable: file.executable,
        };
        entries.insert(path.clone(), entry);
    }
    validate_entries(&entries)?;
    Ok(entries)
}

pub fn baseline_digest(
    files: &BaseFiles,
    cancel: &CancellationToken,
) -> Result<WorkspaceDigest, VerifierError> {
    check_cancelled(cancel)?;
    let entries = baseline_entries(files, cancel)?;
    Ok(WorkspaceDigest(artifact_digest(&entries).0))
}

fn artifact_digest(entries: &BTreeMap<String, ArtifactEntry>) -> ArtifactManifestDigest {
    ArtifactManifestDigest(canonical_json_digest(&serde_json::json!(entries)))
}

fn suite_digest(
    entries: &BTreeMap<String, ArtifactEntry>,
    required_check_ids: &[String],
    trusted_command: &[String],
) -> TestManifestDigest {
    TestManifestDigest(canonical_json_digest(&serde_json::json!({
        "protectedFiles": entries,
        "requiredCheckIds": required_check_ids,
        "trustedCommand": trusted_command,
    })))
}

fn spec_digest(
    intent: IntentRevision,
    clauses: &BTreeMap<ClauseId, String>,
) -> Result<FrozenSpecDigest, VerifierError> {
    if intent.0 > MAX_JSON_INTEGER {
        return Err(violation(
            "intent revision exceeds the JSON safe integer range",
        ));
    }
    for (id, clause) in clauses {
        ClauseId::new(id.as_str()).map_err(violation)?;
        if clause.trim().is_empty() {
            return Err(violation(format!("empty frozen clause: {id}")));
        }
    }
    Ok(FrozenSpecDigest(canonical_json_digest(
        &serde_json::json!({
            "intent": intent,
            "clauses": clauses,
        }),
    )))
}

fn environment_digest(
    os: &str,
    arch: &str,
    toolchain: &str,
    env_allowlist: &BTreeMap<String, String>,
) -> EnvironmentDigest {
    EnvironmentDigest(canonical_json_digest(&serde_json::json!({
        "os": os,
        "arch": arch,
        "toolchain": toolchain,
        "envAllowlist": env_allowlist,
    })))
}

fn parents(path: &str) -> impl Iterator<Item = String> + '_ {
    path.match_indices('/')
        .map(|(index, _)| path[..index].to_owned())
}

fn validate_entries(entries: &BTreeMap<String, ArtifactEntry>) -> Result<(), VerifierError> {
    let mut layout = BTreeMap::new();
    for (path, entry) in entries {
        if path != &entry.rel_path || entry.byte_len > MAX_JSON_INTEGER {
            return Err(violation(format!("invalid manifest entry: {path:?}")));
        }
        Digest::parse(entry.sha256.as_str()).map_err(violation)?;
        validate_relative_path(path)?;
        for (name, is_file) in parents(path)
            .map(|parent| (parent, false))
            .chain(std::iter::once((path.clone(), true)))
        {
            if let Some(previous) = layout.insert(name.to_lowercase(), (name.clone(), is_file))
                && previous != (name, is_file)
            {
                return Err(violation(format!(
                    "workspace paths overlap or alias: {path}"
                )));
            }
        }
    }
    Ok(())
}

fn validate_relative_path(path: &str) -> Result<(), VerifierError> {
    for (index, part) in path.split('/').enumerate() {
        let stem = part
            .split('.')
            .next()
            .unwrap_or_default()
            .to_ascii_uppercase();
        let device = matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
            || stem
                .strip_prefix("COM")
                .or_else(|| stem.strip_prefix("LPT"))
                .is_some_and(|suffix| {
                    matches!(
                        suffix,
                        "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
                    )
                });
        if part.is_empty()
            || part.ends_with(['.', ' '])
            || part.contains(['\\', ':', '<', '>', '"', '|', '?', '*'])
            || part.chars().any(char::is_control)
            || device
            || (index == 0 && part.eq_ignore_ascii_case(SCRATCH_DIR))
        {
            return Err(violation(format!("unsafe workspace path: {path:?}")));
        }
    }
    Ok(())
}

fn validate_blobs(
    entries: &BTreeMap<String, ArtifactEntry>,
    blobs: &ArtifactBlobs,
) -> Result<(), VerifierError> {
    let declared: BTreeSet<_> = entries.values().map(|entry| &entry.sha256).collect();
    if !declared.into_iter().eq(blobs.keys()) {
        return Err(violation(
            "blob set does not match declared manifest inputs",
        ));
    }
    Ok(())
}

pub(super) fn check_cancelled(cancel: &CancellationToken) -> Result<(), VerifierError> {
    if cancel.is_cancelled() {
        return Err(VerifierError::Cancelled);
    }
    Ok(())
}

fn violation(message: impl Into<String>) -> VerifierError {
    VerifierError::WorkspaceViolation(message.into())
}

fn io_violation(path: &Path, error: io::Error) -> VerifierError {
    violation(format!("{}: {error}", path.display()))
}

fn check_root_path(path: &Path) -> Result<(), VerifierError> {
    let mut prefix = PathBuf::new();
    for component in path.components() {
        prefix.push(component.as_os_str());
        match component {
            Component::Prefix(_) => continue,
            Component::RootDir | Component::Normal(_) => (),
            _ => return Err(violation("workspace root has an unsafe path component")),
        }
        check_directory(&prefix, false).map_err(|error| io_violation(&prefix, error))?;
    }
    Ok(())
}

fn is_link(metadata: &Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if metadata.file_attributes() & 0x400 != 0 {
            return true;
        }
    }
    metadata.file_type().is_symlink()
}

fn check_directory(path: &Path, frozen: bool) -> io::Result<Metadata> {
    let metadata = fs::symlink_metadata(path)?;
    if !metadata.is_dir() || is_link(&metadata) {
        return Err(io::Error::other("path is not a regular directory"));
    }
    #[cfg(unix)]
    if frozen {
        use std::os::unix::fs::PermissionsExt;
        if metadata.permissions().mode() & 0o7777 != 0o555 {
            return Err(io::Error::other("directory is not frozen"));
        }
    }
    #[cfg(not(unix))]
    let _ = frozen;
    Ok(metadata)
}

fn freeze_dir(path: &Path) -> Result<(), VerifierError> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o555))
            .map_err(|error| io_violation(path, error))?;
    }
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}

fn write_entry(
    path: &Path,
    entry: &ArtifactEntry,
    bytes: &[u8],
    cancel: &CancellationToken,
) -> Result<(), VerifierError> {
    if bytes.len() as u64 != entry.byte_len {
        return Err(violation(format!(
            "blob length mismatch: {}",
            entry.rel_path
        )));
    }
    let mut file = File::create_new(path).map_err(|error| io_violation(path, error))?;
    for chunk in bytes.chunks(64 * 1024) {
        check_cancelled(cancel)?;
        file.write_all(chunk)
            .map_err(|error| io_violation(path, error))?;
    }
    let mut permissions = file
        .metadata()
        .map_err(|error| io_violation(path, error))?
        .permissions();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        permissions.set_mode(if entry.executable { 0o555 } else { 0o444 });
    }
    #[cfg(not(unix))]
    permissions.set_readonly(true);
    file.set_permissions(permissions)
        .map_err(|error| io_violation(path, error))
}

#[derive(Debug, PartialEq, Eq)]
struct FileStamp {
    modified: Option<std::time::SystemTime>,
    created: Option<std::time::SystemTime>,
    #[cfg(unix)]
    identity: (u64, u64, i64, i64),
}

impl FileStamp {
    fn from_metadata(metadata: &Metadata) -> Self {
        #[cfg(unix)]
        use std::os::unix::fs::MetadataExt;
        Self {
            modified: metadata.modified().ok(),
            created: metadata.created().ok(),
            #[cfg(unix)]
            identity: (
                metadata.dev(),
                metadata.ino(),
                metadata.ctime(),
                metadata.ctime_nsec(),
            ),
        }
    }
}

fn read_entry(
    path: &Path,
    expected: &ArtifactEntry,
    cancel: &CancellationToken,
) -> Result<(ArtifactEntry, FileStamp), VerifierError> {
    let inspect = |metadata: &Metadata| -> Result<(), VerifierError> {
        if !metadata.is_file() || is_link(metadata) || metadata.len() > MAX_JSON_INTEGER {
            return Err(violation("declared path is not a regular hashable file"));
        }
        if !metadata.permissions().readonly() {
            return Err(violation("declared file is writable"));
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::{MetadataExt, PermissionsExt};
            let mode = if expected.executable { 0o555 } else { 0o444 };
            if metadata.nlink() != 1 || metadata.permissions().mode() & 0o7777 != mode {
                return Err(violation("declared file permissions or link count changed"));
            }
        }
        Ok(())
    };

    let metadata = fs::symlink_metadata(path).map_err(|error| io_violation(path, error))?;
    inspect(&metadata)?;
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let mut file = options
        .open(path)
        .map_err(|error| io_violation(path, error))?;
    let opened = file.metadata().map_err(|error| io_violation(path, error))?;
    inspect(&opened)?;
    let stamp = FileStamp::from_metadata(&opened);
    if FileStamp::from_metadata(&metadata) != stamp {
        return Err(violation("declared file changed while opening"));
    }

    let mut hash = Sha256::new();
    let mut byte_len = 0;
    let mut buf = [0; 64 * 1024];
    loop {
        check_cancelled(cancel)?;
        let count = file
            .read(&mut buf)
            .map_err(|error| io_violation(path, error))?;
        if count == 0 {
            break;
        }
        byte_len += count as u64;
        if byte_len > opened.len() {
            return Err(violation("declared file grew while hashing"));
        }
        hash.update(&buf[..count]);
    }
    let after = fs::symlink_metadata(path).map_err(|error| io_violation(path, error))?;
    inspect(&after)?;
    if FileStamp::from_metadata(&after) != stamp || after.len() != byte_len {
        return Err(violation("declared file changed while hashing"));
    }
    Ok((
        ArtifactEntry {
            rel_path: expected.rel_path.clone(),
            sha256: Digest(hex::encode(hash.finalize())),
            byte_len,
            executable: expected.executable,
        },
        stamp,
    ))
}

// 先恢复目录的删除权限。清理不跟随候选创建的链接。
fn prepare_cleanup(path: &Path) {
    let Ok(metadata) = fs::symlink_metadata(path) else {
        return;
    };
    if is_link(&metadata) {
        return;
    }
    #[cfg(unix)]
    if metadata.is_dir() {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o700));
    }
    if metadata.is_dir()
        && let Ok(entries) = fs::read_dir(path)
    {
        for entry in entries.flatten() {
            prepare_cleanup(&entry.path());
        }
    }
}
