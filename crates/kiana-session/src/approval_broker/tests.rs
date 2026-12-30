use super::*;

fn request_entry(id: &str, approval_id: &str, expires_at_ms: u64) -> SessionEntry {
    serde_json::from_value(serde_json::json!({
        "type": "custom",
        "customType": APPROVAL_REQUEST_CUSTOM_TYPE,
        "id": id,
        "data": {
            "approvalId": approval_id,
            "workUid": "uid-1",
            "workId": 1,
            "runId": "run-1",
            "toolCallId": "call-1",
            "tool": "bash",
            "prompt": "first",
            "reason": "policy",
            "argsDigest": "digest",
            "resourceScope": {},
            "policyVersion": 1,
            "profileHash": null,
            "permissionMode": "workspace",
            "createdAtMs": 10,
            "expiresAtMs": expires_at_ms
        }
    }))
    .expect("request entry")
}

fn decision_entry(id: &str, approval_id: &str, decision: &str, at: u64) -> SessionEntry {
    serde_json::from_value(serde_json::json!({
        "type": "custom",
        "customType": APPROVAL_DECISION_CUSTOM_TYPE,
        "id": id,
        "data": {
            "approvalId": approval_id,
            "decision": decision,
            "decidedBy": "user",
            "decidedAtMs": at,
            "reason": null
        }
    }))
    .expect("decision entry")
}

#[test]
fn fold_keeps_the_first_request_and_first_decision() {
    let entries = vec![
        request_entry("e1", "a", 100),
        request_entry("e2", "a", 200),
        decision_entry("e3", "a", "denied", 30),
        decision_entry("e4", "a", "approved", 40),
        request_entry("e5", "b", 100),
    ];
    let views = fold_approvals(&entries, 50);
    let a = views
        .iter()
        .find(|view| view.record.approval_id == "a")
        .expect("a");
    assert_eq!(a.record.prompt, "first");
    assert_eq!(a.record.expires_at_ms, 100);
    assert_eq!(a.status, ApprovalStatus::Denied);
    assert_eq!(
        a.decision.as_ref().map(|decision| decision.decision),
        Some(ApprovalDecisionKind::Denied)
    );

    let expired = fold_approvals(&entries, 150)
        .into_iter()
        .find(|view| view.record.approval_id == "b")
        .expect("b");
    assert_eq!(expired.status, ApprovalStatus::Expired);
    assert!(expired.decision.is_none());
}

#[test]
fn args_digest_is_canonical_and_sensitive() {
    let first: JsonValue = serde_json::json!({"b": 1, "a": "x"});
    // 同一参数值稳定；不同参数（含数字语义）必须不同。
    assert_eq!(args_digest(&first), args_digest(&first.clone()));
    assert_ne!(
        args_digest(&first),
        args_digest(&serde_json::json!({"a": "x", "b": 2}))
    );
    // JS 数字规则：1 与 1.0 序列化相同，摘要一致。
    assert_eq!(
        args_digest(&serde_json::json!({"n": 1})),
        args_digest(&serde_json::json!({"n": 1.0}))
    );
    assert_eq!(args_digest(&first).len(), 64);
}

#[test]
fn standing_approval_matches_only_the_same_scope_until_the_original_deadline() {
    let request = request_entry("e1", "a", 100);
    let mut matching = parse_request(&request).unwrap();
    matching.approval_id = "b".into();
    matching.tool_call_id = "call-2".into();
    let entries = [
        request.clone(),
        decision_entry("e2", "a", "approved_always", 20),
    ];
    assert_eq!(
        standing_grant::find(&entries, &entries, &matching, 30),
        Some(("a".into(), 100))
    );
    assert_eq!(
        standing_grant::find(&entries, &entries, &matching, 100),
        None
    );
    assert_eq!(
        standing_grant::find(
            &[request, decision_entry("e2", "a", "approved", 20)],
            &entries,
            &matching,
            30
        ),
        None
    );
    matching.run_id = "run-2".into();
    assert_eq!(
        standing_grant::find(&entries, &entries, &matching, 30),
        None
    );
    matching.run_id = "run-1".into();
    matching.args_digest = "different".into();
    assert_eq!(
        standing_grant::find(&entries, &entries, &matching, 30),
        None
    );
}

#[test]
fn standing_approval_cannot_be_reused_after_another_branch_revokes_it() {
    let request = request_entry("e1", "original", 100);
    let mut later = parse_request(&request).unwrap();
    later.approval_id = "later".into();
    let mut auto = decision_entry("e3", "later", "approved", 23);
    if let SessionEntry::Custom(entry) = &mut auto {
        entry.data.as_mut().unwrap()["decidedBy"] = serde_json::json!("standing-grant:original");
    }
    let branch = vec![
        request,
        decision_entry("e2", "original", "approved_always", 20),
        auto,
    ];
    let revocation = serde_json::from_value(serde_json::json!({
        "type": "custom", "customType": APPROVAL_GRANT_REVOKED_CUSTOM_TYPE, "id": "e4",
        "data": {"grantId": "original", "effectiveAtMs": 25}
    }))
    .unwrap();
    let mut entries = branch.clone();
    entries.push(revocation);
    assert_eq!(standing_grant::find(&branch, &entries, &later, 30), None);
    assert!(grant_revoked_for_dispatch(&branch, &entries, "later"));
    assert!(!grant_revoked_for_dispatch(&branch, &entries, "original"));
}

#[test]
fn concurrent_approval_expiry_needs_the_winning_stop_and_the_same_run() {
    fn expiry(approval_id: &str) -> SessionEntry {
        let mut entry = decision_entry("e4", approval_id, "expired", 100);
        let SessionEntry::Custom(custom) = &mut entry else {
            unreachable!()
        };
        custom.data.as_mut().unwrap()["decidedBy"] = "policy".into();
        entry
    }
    let stopped = |entries: &[SessionEntry], stop, run| {
        run_stopped_by_expiry(Some(stop), "uid-1", 1, run, || entries.to_vec())
    };
    let mut entries = vec![
        request_entry("e1", "a", 100),
        request_entry("e2", "b", 100),
        decision_entry("e3", "b", "approved", 40),
    ];
    assert!(!stopped(&entries, "approval_expired", "run-1"));
    entries.push(expiry("a"));
    assert!(stopped(&entries, "approval_expired", "run-1"));
    assert!(!stopped(&entries, "approval_expired", "run-2"));
    entries[2] = decision_entry("e3", "a", "denied", 40);
    entries[3] = expiry("b");
    assert!(!stopped(&entries, "permission_denied", "run-1"));
}
