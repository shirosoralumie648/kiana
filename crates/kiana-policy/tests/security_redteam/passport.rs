use ed25519_dalek::SigningKey;
use kiana_policy::oap_passport::{
    AgentPassport, AssuranceLevel, OapError, PassportStatus, SignedPermissionReceipt,
};
use kiana_policy::{PermissionDecision, PermissionRequest, RuleDecision};
use serde_json::json;

#[test]
fn passport_delegation_cannot_raise_assurance_or_escape_ancestor_status() {
    let lead = AgentPassport::issue("lead", PassportStatus::Active, AssuranceLevel::L3).unwrap();
    let worker = lead.delegate("worker", AssuranceLevel::L2).unwrap();
    let assistant = worker.delegate("assistant", AssuranceLevel::L1).unwrap();
    assert_eq!(assistant.parent_agent_id(), Some("worker"));
    assert_eq!(assistant.assurance_level(), AssuranceLevel::L1);
    assert!(matches!(
        worker.delegate("new-worker", AssuranceLevel::L3),
        Err(OapError::AssuranceEscalation)
    ));
    assert!(matches!(
        assistant.delegate("lead", AssuranceLevel::L0),
        Err(OapError::InvalidAgentId)
    ));

    lead.set_status(PassportStatus::Suspended).unwrap();
    assert_eq!(assistant.status(), PassportStatus::Suspended);
    assert!(matches!(
        worker.delegate("new-worker", AssuranceLevel::L0),
        Err(OapError::InactivePassport)
    ));
    let signing = SigningKey::from_bytes(&[33; 32]);
    let request = PermissionRequest::from_tool_call("read", &json!({"path": "README.md"}), ".");
    let decision = PermissionDecision::Allow {
        reason: "workspace read".into(),
    };
    assert_eq!(
        SignedPermissionReceipt::sign(&signing, &assistant, "call-1", &request, &decision),
        Err(OapError::InactivePassport)
    );

    lead.set_status(PassportStatus::Active).unwrap();
    let receipt =
        SignedPermissionReceipt::sign(&signing, &assistant, "call-1", &request, &decision).unwrap();
    lead.set_status(PassportStatus::Revoked).unwrap();
    assert_eq!(assistant.status(), PassportStatus::Revoked);
    assert_eq!(
        lead.set_status(PassportStatus::Active),
        Err(OapError::InactivePassport)
    );
    assert_eq!(
        SignedPermissionReceipt::sign(&signing, &assistant, "call-2", &request, &decision),
        Err(OapError::InactivePassport)
    );
    receipt.verify(&signing.verifying_key()).unwrap();
}

#[test]
fn permission_receipt_binds_call_and_request() {
    let signing = SigningKey::from_bytes(&[41; 32]);
    let verifying = signing.verifying_key();
    let lead = AgentPassport::issue("lead", PassportStatus::Active, AssuranceLevel::L3).unwrap();
    let request = PermissionRequest::from_tool_call(
        "read",
        &json!({"path": "README.md", "options": {"offset": 1, "limit": 10}}),
        ".",
    );
    let reordered = PermissionRequest::from_tool_call(
        "read",
        &json!({"options": {"limit": 10, "offset": 1}, "path": "README.md"}),
        ".",
    );
    let decision = PermissionDecision::Allow {
        reason: "workspace read".into(),
    };
    let receipt =
        SignedPermissionReceipt::sign(&signing, &lead, "call-1", &request, &decision).unwrap();
    let payload = receipt.verify(&verifying).unwrap();
    assert_eq!(payload.decision, RuleDecision::Allow);
    assert_eq!(
        receipt,
        SignedPermissionReceipt::sign(&signing, &lead, "call-1", &reordered, &decision).unwrap()
    );
    assert!(payload.matches_call("lead", "call-1", &request));
    assert!(!payload.matches_call("lead", "call-2", &request));
    assert!(!payload.matches_call("worker", "call-1", &request));
    let mut changed = request.clone();
    changed.args["options"]["limit"] = json!(100);
    assert!(!payload.matches_call("lead", "call-1", &changed));
    changed.args["options"]["limit"] = json!(10.0);
    assert!(!payload.matches_call("lead", "call-1", &changed));
    changed = request.clone();
    changed.builtin = false;
    assert!(!payload.matches_call("lead", "call-1", &changed));
}

#[test]
fn permission_receipt_round_trip_rejects_tampering_and_wrong_key() {
    let signing = SigningKey::from_bytes(&[57; 32]);
    let verifying = signing.verifying_key();
    let lead = AgentPassport::issue("lead", PassportStatus::Revoked, AssuranceLevel::L2).unwrap();
    let request = PermissionRequest::from_tool_call("read", &json!({"path": "README.md"}), ".");
    let decision = PermissionDecision::Deny {
        reason: "passport revoked".into(),
    };
    let receipt =
        SignedPermissionReceipt::sign(&signing, &lead, "call-1", &request, &decision).unwrap();
    assert_eq!(
        receipt.verify(&verifying).unwrap().status,
        PassportStatus::Revoked
    );
    let wire = serde_json::to_value(&receipt).unwrap();
    let decoded: SignedPermissionReceipt = serde_json::from_value(wire.clone()).unwrap();
    decoded.verify(&verifying).unwrap();
    let wrong_key = SigningKey::from_bytes(&[21; 32]).verifying_key();
    assert_eq!(decoded.verify(&wrong_key), Err(OapError::InvalidSignature));

    for (field, value) in [
        ("decision", json!("allow")),
        ("reason", json!("modified")),
        ("status", json!("active")),
        ("assurance_level", json!("l4fin")),
        ("request_sha256", json!("modified")),
    ] {
        let mut tampered = wire.clone();
        tampered["payload"][field] = value;
        let decoded: SignedPermissionReceipt = serde_json::from_value(tampered).unwrap();
        assert_eq!(decoded.verify(&verifying), Err(OapError::InvalidSignature));
    }
    let mut tampered = wire;
    tampered["signature"] = json!("00".repeat(64));
    let decoded: SignedPermissionReceipt = serde_json::from_value(tampered).unwrap();
    assert_eq!(decoded.verify(&verifying), Err(OapError::InvalidSignature));
}
