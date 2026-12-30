//! A separate local attestation links the write tool's byte hashes to one
//! signed receipt. Never add this data to the tool output or Work protocol.
use super::{ReceiptStatus, ToolReceipt, WorkEvidence};
use crate::receipt::{ReceiptBinding, ReceiptContext, ReceiptSigner};
use ed25519_dalek::VerifyingKey;
use kiana_tools::write_evidence::WriteEvidence;
use serde::{Deserialize, Serialize};
use std::path::Path;

const KIND: &str = "kiana.work.local_write.v1";
pub(crate) const LIMIT: usize = 128;

/// Interpret a signed name relative to the signed working directory, not
/// to the target of a link created later. Existing links only veto display.
pub(crate) fn local_path(cwd: &Path, raw: &str) -> Option<String> {
    let input = Path::new(raw);
    let relative = if input.is_absolute() {
        input.strip_prefix(cwd).ok()?
    } else {
        input
    };
    // Only pass relative input: absolute normalization resolves today's symlinks.
    let name = crate::provenance::normalize_workspace_relative(cwd, relative).ok()?;
    let target = cwd.join(&name);
    if kiana_tools::path_utils::resolve_to_cwd(raw, cwd.to_str()?) != target {
        return None;
    }
    let mut path = cwd.to_path_buf();
    for component in Path::new(&name).components() {
        path.push(component);
        match path.symlink_metadata() {
            Ok(metadata) if metadata.file_type().is_symlink() => return None,
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => break,
            Err(_) => return None,
        }
    }
    if kiana_policy::sensitive_path_reason(&target, &[]).is_some()
        || kiana_core::artifact_store::redact_secrets(&name).1
    {
        return None;
    }
    Some(name)
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct WriteProof {
    created: bool,
    receipt: crate::receipt::ToolReceipt,
}

fn binding<'a>(
    original: ReceiptBinding<'a>,
    receipt_hash: &'a str,
    before: Option<&'a str>,
    after: &'a str,
) -> ReceiptBinding<'a> {
    ReceiptBinding {
        tool: KIND,
        tool_call_id: receipt_hash,
        status: if before.is_some() {
            "modified"
        } else {
            "created"
        },
        args_sha256: before.unwrap_or(original.args_sha256),
        output_sha256: after,
        ..original
    }
}

impl WriteProof {
    pub(crate) fn capture(
        signer: &ReceiptSigner,
        context: &ReceiptContext,
        original: &ToolReceipt,
        effect: &WriteEvidence,
    ) -> Option<Self> {
        if original.tool != "write"
            || original.host_builtin != Some(true)
            || original.status != ReceiptStatus::Succeeded
            || context.work_uid.is_none()
            || context.run_id.is_none()
        {
            return None;
        }
        let signature = &original.signed_receipt.as_ref()?.signature_hex;
        let id = super::result::sha256_hex(signature.as_bytes());
        let receipt = signer.sign(&binding(
            original.binding(context),
            &id,
            effect.before_sha.as_deref(),
            &effect.after_sha,
        ));
        Some(Self {
            created: effect.before_sha.is_none(),
            receipt,
        })
    }

    /// The caller has authenticated the original evidence and checked its
    /// Run, directory, worker and tool origin. Bind both digests to it.
    pub(crate) fn verified<'a>(
        &'a self,
        item: &WorkEvidence,
        context: &ReceiptContext,
        key: &VerifyingKey,
    ) -> Option<(Option<&'a str>, &'a str)> {
        let signature = &item.signed_receipt.as_ref()?.signature_hex;
        let id = super::result::sha256_hex(signature.as_bytes());
        if self.receipt.receipt_id != id
            || item.tool != "write"
            || item.host_builtin != Some(true)
            || item.status != "succeeded"
        {
            return None;
        }
        let before = (!self.created).then_some(self.receipt.args_sha256.as_str());
        let after = self.receipt.output_sha256.as_str();
        binding(item.binding(context), &id, before, after)
            .verify(&self.receipt, key)
            .then_some((before, after))
    }
}
