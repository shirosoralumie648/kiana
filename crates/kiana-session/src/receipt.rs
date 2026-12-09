//! Canonical, signed tool execution receipts for audit consumers.

use ed25519_dalek::{Signature, Signer, SigningKey, VerifyingKey};
use serde::{Deserialize, Serialize};
use serde_json::json;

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
