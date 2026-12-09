use ed25519_dalek::SigningKey;
use kiana_session::receipt::{
    ToolReceipt, ToolReceiptError, sign_tool_receipt, verify_tool_receipt,
};

fn fixture() -> ToolReceipt {
    ToolReceipt {
        receipt_id: "receipt-1".to_owned(),
        session_id: "session-1".to_owned(),
        tool_name: "read".to_owned(),
        args_sha256: "a".repeat(64),
        output_sha256: "b".repeat(64),
        decision_digest: "c".repeat(64),
        timestamp_ms: (1_u64 << 53) + 1,
        signer_key_id: "audit-key-1".to_owned(),
        signature_hex: String::new(),
    }
}

#[test]
fn signed_receipt_round_trips_and_rejects_the_wrong_key() {
    let key = SigningKey::from_bytes(&[7; 32]);
    let receipt = sign_tool_receipt(fixture(), &key);
    assert_eq!(receipt.signature_hex.len(), 128);
    assert_eq!(receipt, sign_tool_receipt(fixture(), &key));

    let wire = kiana_json::stringify_canonical_lexical(&serde_json::to_value(&receipt).unwrap());
    let decoded = serde_json::from_value(kiana_json::parse_native(&wire).unwrap()).unwrap();
    assert_eq!(receipt, decoded);
    assert_eq!(verify_tool_receipt(&decoded, &key.verifying_key()), Ok(()));
    let wrong_key = SigningKey::from_bytes(&[8; 32]).verifying_key();
    assert_eq!(
        verify_tool_receipt(&decoded, &wrong_key),
        Err(ToolReceiptError::InvalidSignature)
    );
}

#[test]
fn tampering_with_any_receipt_field_invalidates_the_signature() {
    let key = SigningKey::from_bytes(&[7; 32]);
    let receipt = sign_tool_receipt(fixture(), &key);
    let public_key = key.verifying_key();
    let edit_each_field: [fn(&mut ToolReceipt); 9] = [
        |receipt| receipt.receipt_id.push('x'),
        |receipt| receipt.session_id.push('x'),
        |receipt| receipt.tool_name.push('x'),
        |receipt| receipt.args_sha256.replace_range(..1, "0"),
        |receipt| receipt.output_sha256.replace_range(..1, "0"),
        |receipt| receipt.decision_digest.replace_range(..1, "0"),
        |receipt| receipt.timestamp_ms += 1,
        |receipt| receipt.signer_key_id.push('x'),
        |receipt| {
            let replacement = if receipt.signature_hex.starts_with('0') {
                "1"
            } else {
                "0"
            };
            receipt.signature_hex.replace_range(..1, replacement);
        },
    ];
    for edit in edit_each_field {
        let mut tampered = receipt.clone();
        edit(&mut tampered);
        assert_eq!(
            verify_tool_receipt(&tampered, &public_key),
            Err(ToolReceiptError::InvalidSignature)
        );
    }

    let mut tampered = receipt.clone();
    tampered.signature_hex.make_ascii_uppercase();
    assert_ne!(tampered.signature_hex, receipt.signature_hex);
    assert_eq!(
        verify_tool_receipt(&tampered, &public_key),
        Err(ToolReceiptError::InvalidSignatureEncoding)
    );
}
