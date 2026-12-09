//! Canonical, signed tool execution receipts for audit consumers.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::Path;

use ed25519_dalek::{Signature, Signer, SigningKey, VerifyingKey};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::subagent::result::{sha256_hex, sha256_json};

const WORK_RECEIPT_KEY_NAME: &str = "work-receipt.key";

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

pub(crate) struct ReceiptSigner {
    key: SigningKey,
    key_id: String,
}

impl ReceiptSigner {
    pub(crate) fn load_or_create(agent_dir: &Path) -> io::Result<Self> {
        let directory = agent_dir.join("keys");
        let key = match read_signing_key(&directory) {
            Ok(key) => key,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                let mut builder = fs::DirBuilder::new();
                builder.recursive(true);
                #[cfg(unix)]
                {
                    use std::os::unix::fs::DirBuilderExt;
                    builder.mode(0o700);
                }
                builder.create(&directory)?;
                check_key_directory(&directory)?;
                let mut seed = [0; 32];
                getrandom::fill(&mut seed).map_err(io::Error::other)?;
                let mut temporary = tempfile::NamedTempFile::new_in(&directory)?;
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
                        File::open(&directory)?.sync_all()?;
                        SigningKey::from_bytes(&seed)
                    }
                    Err(error) if error.error.kind() == io::ErrorKind::AlreadyExists => {
                        read_signing_key(&directory)?
                    }
                    Err(error) => return Err(error.error),
                }
            }
            Err(error) => return Err(error),
        };
        let key_id = key_id(&key.verifying_key());
        Ok(Self { key, key_id })
    }

    pub(crate) fn verifying_key(&self) -> VerifyingKey {
        self.key.verifying_key()
    }

    pub(crate) fn sign(&self, session_id: &str, binding: &ReceiptBinding<'_>) -> ToolReceipt {
        sign_tool_receipt(
            ToolReceipt {
                receipt_id: binding.tool_call_id.to_owned(),
                session_id: session_id.to_owned(),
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

pub(crate) fn load_receipt_verifying_key(agent_dir: &Path) -> io::Result<VerifyingKey> {
    read_signing_key(&agent_dir.join("keys")).map(|key| key.verifying_key())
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
    let path = directory.join(WORK_RECEIPT_KEY_NAME);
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
    let mut file: File = options.open(path)?;
    let metadata = file.metadata()?;
    if !metadata.is_file() || metadata.len() != 32 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid Work receipt key file",
        ));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if metadata.permissions().mode() & 0o777 != 0o600 {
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

fn key_id(key: &VerifyingKey) -> String {
    sha256_hex(key.as_bytes())
}

pub(crate) struct ReceiptBinding<'a> {
    pub(crate) seq: u64,
    pub(crate) tool: &'a str,
    pub(crate) tool_call_id: &'a str,
    pub(crate) args_sha256: &'a str,
    pub(crate) output_sha256: &'a str,
    pub(crate) status: &'a str,
    pub(crate) host_builtin: Option<bool>,
}

impl ReceiptBinding<'_> {
    fn decision_digest(&self) -> String {
        sha256_json(&json!({
            "kind": "host_tool_dispatch",
            "hostBuiltin": self.host_builtin,
            "seq": self.seq,
            "status": self.status,
        }))
    }

    pub(crate) fn verify(&self, receipt: &ToolReceipt, key: &VerifyingKey) -> bool {
        receipt.signer_key_id == key_id(key)
            && receipt.receipt_id == self.tool_call_id
            && receipt.tool_name == self.tool
            && receipt.args_sha256 == self.args_sha256
            && receipt.output_sha256 == self.output_sha256
            && receipt.decision_digest == self.decision_digest()
            && verify_tool_receipt(receipt, key).is_ok()
    }
}
