//! Canonical, signed tool execution receipts for audit consumers.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::Path;

use ed25519_dalek::{Signature, Signer, SigningKey, VerifyingKey};
use serde::{Deserialize, Serialize};
use serde_json::json;
mod workspace;
pub(crate) use workspace::valid_revision;
pub use workspace::workspace_fingerprint;

use crate::subagent::result::{sha256_hex, sha256_json};

const WORK_RECEIPT_KEY_NAME: &str = "work-receipt.key";
const WORK_RECEIPT_PUBLIC_KEY_NAME: &str = "work-receipt.pub";

/// A receipt binds an action, its result and the authorization decision to one signer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ToolReceipt {
    pub receipt_id: String,
    pub session_id: String,
    pub tool_name: String,
    pub args_sha256: String,
    pub output_sha256: String,
    pub decision_digest: String,
    pub timestamp_ms: u64,
    pub signer_key_id: String,
    pub signature_hex: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum ToolReceiptError {
    #[error("tool receipt signature must be 64 bytes encoded as lowercase hex")]
    InvalidSignatureEncoding,
    #[error("tool receipt signature does not match the payload and verification key")]
    InvalidSignature,
}

/// Sign every receipt field except `signature_hex`, replacing any prior signature.
pub fn sign_tool_receipt(mut receipt: ToolReceipt, key: &SigningKey) -> ToolReceipt {
    let signature = key.sign(signing_payload(&receipt).as_bytes());
    receipt.signature_hex = hex::encode(signature.to_bytes());
    receipt
}

/// Verify against a trusted public key. Resolve `signer_key_id` from the caller's key registry.
pub fn verify_tool_receipt(
    receipt: &ToolReceipt,
    key: &VerifyingKey,
) -> Result<(), ToolReceiptError> {
    let mut bytes = [0; 64];
    if receipt
        .signature_hex
        .bytes()
        .any(|byte| byte.is_ascii_uppercase())
    {
        return Err(ToolReceiptError::InvalidSignatureEncoding);
    }
    hex::decode_to_slice(&receipt.signature_hex, &mut bytes)
        .map_err(|_| ToolReceiptError::InvalidSignatureEncoding)?;
    key.verify_strict(
        signing_payload(receipt).as_bytes(),
        &Signature::from_bytes(&bytes),
    )
    .map_err(|_| ToolReceiptError::InvalidSignature)
}

fn signing_payload(receipt: &ToolReceipt) -> String {
    kiana_json::stringify_canonical_lexical(&json!({
        "type": "kiana.tool_receipt.v1",
        "receipt_id": receipt.receipt_id,
        "session_id": receipt.session_id,
        "tool_name": receipt.tool_name,
        "args_sha256": receipt.args_sha256,
        "output_sha256": receipt.output_sha256,
        "decision_digest": receipt.decision_digest,
        "timestamp_ms": receipt.timestamp_ms,
        "signer_key_id": receipt.signer_key_id,
    }))
}

/// Host signing identity for tool execution receipts.
pub struct ReceiptSigner {
    key: SigningKey,
    key_id: String,
}

impl ReceiptSigner {
    /// Load the private key and export its matching public key, creating them when absent.
    pub fn load_or_create(agent_dir: &Path) -> io::Result<Self> {
        let directory = agent_dir.join("keys");
        let key = match read_signing_key(&directory) {
            Ok(key) => key,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                create_signing_key(&directory)?
            }
            Err(error) => return Err(error),
        };
        let verifying_key = key.verifying_key();
        export_public_key(&directory, &verifying_key)?;
        let key_id = key_id(&verifying_key);
        Ok(Self { key, key_id })
    }

    pub fn verifying_key(&self) -> VerifyingKey {
        self.key.verifying_key()
    }

    pub fn sign(&self, binding: &ReceiptBinding<'_>) -> ToolReceipt {
        sign_tool_receipt(
            ToolReceipt {
                receipt_id: binding.tool_call_id.to_owned(),
                session_id: binding.context.child_session_id.clone(),
                tool_name: binding.tool.to_owned(),
                args_sha256: binding.args_sha256.to_owned(),
                output_sha256: binding.output_sha256.to_owned(),
                decision_digest: binding.decision_digest(),
                timestamp_ms: crate::approval_broker::now_ms(),
                signer_key_id: self.key_id.clone(),
                signature_hex: String::new(),
            },
            &self.key,
        )
    }
}

fn create_signing_key(directory: &Path) -> io::Result<SigningKey> {
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(directory)?;
    match read_public_key(directory) {
        // A concurrent signer may have installed the pair. A public-only directory cannot mint.
        Ok(_) => return read_signing_key(directory),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    let mut seed = [0; 32];
    getrandom::fill(&mut seed).map_err(io::Error::other)?;
    let mut temporary = tempfile::NamedTempFile::new_in(directory)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        temporary
            .as_file()
            .set_permissions(fs::Permissions::from_mode(0o600))?;
    }
    temporary.write_all(&seed)?;
    temporary.as_file().sync_all()?;
    match temporary.persist_noclobber(directory.join(WORK_RECEIPT_KEY_NAME)) {
        Ok(_) => {
            #[cfg(unix)]
            File::open(directory)?.sync_all()?;
            Ok(SigningKey::from_bytes(&seed))
        }
        Err(error) if error.error.kind() == io::ErrorKind::AlreadyExists => {
            read_signing_key(directory)
        }
        Err(error) => Err(error.error),
    }
}

pub(crate) fn load_receipt_verifying_key(agent_dir: &Path) -> io::Result<VerifyingKey> {
    let directory = agent_dir.join("keys");
    match read_public_key(&directory) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            read_signing_key(&directory).map(|key| key.verifying_key())
        }
        key => key,
    }
}

fn check_key_directory(directory: &Path) -> io::Result<()> {
    if fs::symlink_metadata(directory)?.is_dir() {
        Ok(())
    } else {
        Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Work receipt key directory must be a real directory",
        ))
    }
}

fn read_signing_key(directory: &Path) -> io::Result<SigningKey> {
    check_key_directory(directory)?;
    let mut file = open_key_file(directory, WORK_RECEIPT_KEY_NAME)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if file.metadata()?.permissions().mode() & 0o777 != 0o600 {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "Work receipt key must have mode 0600",
            ));
        }
    }
    let mut seed = [0; 32];
    file.read_exact(&mut seed)?;
    Ok(SigningKey::from_bytes(&seed))
}

fn open_key_file(directory: &Path, name: &str) -> io::Result<File> {
    let path = directory.join(name);
    #[cfg(not(unix))]
    if fs::symlink_metadata(&path)?.file_type().is_symlink() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Work receipt key must be a regular file",
        ));
    }
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let file = options.open(path)?;
    let metadata = file.metadata()?;
    if !metadata.is_file() || metadata.len() != 32 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid Work receipt key file",
        ));
    }
    Ok(file)
}

fn read_public_key(directory: &Path) -> io::Result<VerifyingKey> {
    check_key_directory(directory)?;
    let mut file = open_key_file(directory, WORK_RECEIPT_PUBLIC_KEY_NAME)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if file.metadata()?.permissions().mode() & 0o022 != 0 {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "Work receipt public key must not be writable by group or others",
            ));
        }
    }
    let mut bytes = [0; 32];
    file.read_exact(&mut bytes)?;
    VerifyingKey::from_bytes(&bytes)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))
}

fn export_public_key(directory: &Path, key: &VerifyingKey) -> io::Result<()> {
    match read_public_key(directory) {
        Ok(existing) if &existing == key => return Ok(()),
        Ok(_) => {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Work receipt public key does not match the signing key",
            ));
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    let mut temporary = tempfile::NamedTempFile::new_in(directory)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        temporary
            .as_file()
            .set_permissions(fs::Permissions::from_mode(0o644))?;
    }
    temporary.write_all(key.as_bytes())?;
    temporary.as_file().sync_all()?;
    match temporary.persist_noclobber(directory.join(WORK_RECEIPT_PUBLIC_KEY_NAME)) {
        Ok(_) => {
            #[cfg(unix)]
            File::open(directory)?.sync_all()?;
            Ok(())
        }
        Err(error) if error.error.kind() == io::ErrorKind::AlreadyExists => {
            if read_public_key(directory)? == *key {
                Ok(())
            } else {
                Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "Work receipt public key does not match the signing key",
                ))
            }
        }
        Err(error) => Err(error.error),
    }
}

fn key_id(key: &VerifyingKey) -> String {
    sha256_hex(key.as_bytes())
}

/// Host context for an execution. Work fields are absent for a standalone session.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReceiptContext {
    pub work_uid: Option<String>,
    pub work_id: Option<i64>,
    pub run_id: Option<String>,
    pub parent_session_id: String,
    pub child_session_id: String,
    pub workdir: String,
    pub workspace_revision: Option<String>,
    /// A shell receipt can only prove tests if dispatch and completion saw the same tree.
    /// Older receipts omit this field and retain their original signature encoding.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace_revision_before: Option<String>,
}

impl ReceiptContext {
    /// Capture the host session identity and its canonical working directory.
    pub fn for_session(parent: &str, child: &str, workdir: &Path) -> Self {
        Self {
            work_uid: None,
            work_id: None,
            run_id: None,
            parent_session_id: parent.to_owned(),
            child_session_id: child.to_owned(),
            workdir: canonical_workdir(workdir),
            workspace_revision: None,
            workspace_revision_before: None,
        }
    }

    /// Bind the admitted Work and Run and record the checkout's current working-tree-aware
    /// Git revision fingerprint, if available.
    pub fn bind_work(&mut self, work_uid: &str, work_id: i64, run_id: &str) {
        self.work_uid = Some(work_uid.to_owned());
        self.work_id = Some(work_id);
        self.run_id = Some(run_id.to_owned());
        self.workspace_revision = workspace_fingerprint(Path::new(&self.workdir));
    }
}

pub(crate) fn canonical_workdir(workdir: &Path) -> String {
    workdir
        .canonicalize()
        .or_else(|_| std::path::absolute(workdir))
        .unwrap_or_else(|_| workdir.to_path_buf())
        .to_string_lossy()
        .into_owned()
}

/// Observe a candidate without blocking the session thread or holding a
/// portfolio lock. Failed observations never establish a baseline.
pub(crate) async fn git_workspace_revision(workdir: &Path) -> Option<String> {
    let workdir = workdir.to_path_buf();
    tokio::task::spawn_blocking(move || workspace_fingerprint(&workdir))
        .await
        .ok()
        .flatten()
}

pub(crate) fn workspace_head(workdir: &Path) -> Option<String> {
    workspace_fingerprint(workdir)
}

/// Expected receipt context for the sequence range issued by one Work worker.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkReceiptScope {
    pub first_seq: u64,
    pub last_seq: u64,
    pub context: ReceiptContext,
}

/// Execution claims authenticated by the receipt, including the expected session and workspace.
pub struct ReceiptBinding<'a> {
    pub context: &'a ReceiptContext,
    pub seq: u64,
    pub tool: &'a str,
    pub tool_call_id: &'a str,
    pub args_sha256: &'a str,
    pub output_sha256: &'a str,
    pub status: &'a str,
    pub host_builtin: Option<bool>,
}

impl ReceiptBinding<'_> {
    fn decision_digest(&self) -> String {
        let mut decision = json!({
            "kind": "host_tool_dispatch",
            "hostBuiltin": self.host_builtin,
            "seq": self.seq,
            "status": self.status,
            "workUid": self.context.work_uid,
            "workId": self.context.work_id,
            "runId": self.context.run_id,
            "parentSessionId": self.context.parent_session_id,
            "childSessionId": self.context.child_session_id,
            "workdir": self.context.workdir,
            "workspaceRevision": self.context.workspace_revision,
        });
        if let Some(before) = &self.context.workspace_revision_before {
            decision["workspaceRevisionBefore"] = json!(before);
        }
        sha256_json(&decision)
    }

    pub(crate) fn verify(&self, receipt: &ToolReceipt, key: &VerifyingKey) -> bool {
        receipt.signer_key_id == key_id(key)
            && receipt.session_id == self.context.child_session_id
            && receipt.receipt_id == self.tool_call_id
            && receipt.tool_name == self.tool
            && receipt.args_sha256 == self.args_sha256
            && receipt.output_sha256 == self.output_sha256
            && receipt.decision_digest == self.decision_digest()
            && verify_tool_receipt(receipt, key).is_ok()
    }
}
