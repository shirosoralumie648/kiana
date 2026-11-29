use kiana_interactive::workbench::review;

use kiana_ext_api::ui::{PermissionCardRequest, PermissionScopeKind};
use kiana_session::approval_broker::args_digest;
use kiana_session_core::work_protocol::{
    commands::{
        ApprovalBinding, ApprovalCas, ApprovalDecideBatch, ApprovalDecision, ApprovalGate,
        ApprovalPayload, ApprovalRequest, ApprovalState, GrantPreview, Reversibility, RiskLevel,
    },
    errors::{ErrorCode, ProtocolError, UiState},
};
use review::ReviewAction;
use review::approval::{
    APPROVAL_BANNER, ApprovalCard, ApprovalCenterView, DEFAULT_TTL_MS, PreparedApproval,
    batch_request, decision_request,
};
use serde_json::{Value, json};

const SECRET: &str = "sk-SECRET-DO-NOT-LEAK";
const F5: &str = "\x1b[15~";
const ESCAPE: &str = "\x1b";

fn approval(status: ApprovalState) -> ApprovalRequest {
    ApprovalRequest {
        binding: ApprovalBinding {
            approval_id: "a1".into(),
            work_uid: "work-1".into(),
            run_id: "run-1".into(),
            tool_call_id: "tool-1".into(),
            attempt: 2,
            owner_epoch: 9,
            tool_fingerprint: "tool-hash".into(),
            args_digest: "argument-hash".into(),
            resource_scope_digest: "resource-hash".into(),
            policy_hash: "policy-hash".into(),
            policy_seq: 8,
            grant_id: None,
            principal_id: "principal".into(),
            agent_chain: vec!["pm".into(), "worker".into()],
            binding_version: 3,
            request_digest: "request-hash".into(),
        },
        status: status.into(),
        decision_seq: 0,
        deadline_at_ms: DEFAULT_TTL_MS,
        risk: RiskLevel::High.into(),
        message_key: "permission.request".into(),
        message_args: vec![SECRET.into()],
        reversibility: Reversibility::Reversible.into(),
        affected_resources: vec!["workspace\x1b[31m/file".into()],
        payload: ApprovalPayload {
            size: 8080,
            truncated: true,
            full_ref: Some("payload/1".into()),
            pages: 2,
        },
        secret_uses: Vec::new(),
        grant_preview: Some(GrantPreview {
            resource_scope: vec!["workspace".into()],
            expires_at_ms: 900_000,
        }),
        actions: ApprovalDecision::ALL.to_vec(),
        legacy_user_rule: None,
        recovery: Vec::new(),
    }
}

fn open(cards: Vec<ApprovalCard<'_>>) -> ApprovalCenterView<'_> {
    let mut center = ApprovalCenterView::new(cards);
    assert!(center.handle_key(F5));
    center
}

fn ready(action: ReviewAction<PreparedApproval>) -> PreparedApproval {
    let ReviewAction::Ready(decision) = action else {
        panic!("decision requires confirmation");
    };
    decision
}

#[test]
fn nine_states() {
    let expected = [
        "Pending",
        "Approved · Pending execution",
        "Executing",
        "Executed",
        "Failed",
        "Denied",
        "Expired",
        "Invalidated",
        "Outcome unknown",
    ];
    assert_eq!(ApprovalState::ALL.len(), expected.len());
    for (&status, label) in ApprovalState::ALL.iter().zip(expected) {
        let card = ApprovalCard::from_request(approval(status)).unwrap();
        let summary = card.render_summary(0);
        assert_eq!(summary.split(" · decision_seq").next(), Some(label));
        assert!(!summary.contains(SECRET));
    }
}

#[test]
fn full_payload_and_binding_are_inspectable_without_leaking_into_overlay() {
    let mut record = approval(ApprovalState::Pending);
    let long = "x".repeat(10_000);
    let card = PermissionCardRequest {
        tool_name: "shell\x1b[31m".into(),
        args: json!({"value": SECRET, "long": long, "terminal": "\u{202e}\x1b]52;c;hidden\x07safe"}),
        cwd: ".".into(),
        decision_reason: SECRET.into(),
        always_scopes: vec![PermissionScopeKind::Session],
        dangerous: false,
    };
    record.secret_uses = vec![kiana_session_core::work_protocol::commands::SecretUse {
        purpose: "api_auth".into(),
        scope: "workspace".into(),
    }];
    record.binding.args_digest = args_digest(&card.args);
    let card = ApprovalCard::from_request(record)
        .unwrap()
        .with_permission_card(&card)
        .unwrap();
    let mut center = open(vec![card]);
    let overlay = center.render(0).unwrap();
    assert!(!overlay.contains(SECRET));
    assert_eq!(center.scope_options(0), &[PermissionScopeKind::Session]);
    let decision = ready(
        center
            .begin_decision(ApprovalDecision::AllowOnce, None, "decision", 0)
            .unwrap(),
    );
    let request = decision_request("rpc", &decision).unwrap();
    let wire = kiana_session_core::work_protocol::framing::encode_frame(&request).unwrap();
    assert!(!wire.contains(SECRET));
    assert!(!wire.contains("\"args\""));
    insta::assert_snapshot!("center", overlay);
    assert!(center.handle_key("v"));
    let binding = center.render(0).unwrap();
    for field in [
        "approval_id",
        "work_uid",
        "run_id",
        "tool_call_id",
        "attempt",
        "owner_epoch",
        "tool_fingerprint",
        "args_digest",
        "resource_scope_digest",
        "policy_hash",
        "policy_seq",
        "grant_id",
        "principal_id",
        "agent_chain",
        "binding_version",
        "request_digest",
    ] {
        assert!(
            binding
                .lines()
                .any(|row| row.starts_with(&format!("{field}:"))),
            "{field}"
        );
    }
    assert!(binding.contains("workspace/file"));
    assert!(binding.contains("Full payload reference: payload/1"));
    assert!(binding.contains("Secret uses: api_auth (workspace)"));
    assert!(!binding.contains(SECRET));
    assert!(center.handle_key(ESCAPE));
    assert!(center.handle_key("e"));
    let arguments = center.render(0).unwrap();
    assert!(!arguments.contains(SECRET));
    assert!(arguments.contains("[redacted]"));
    assert!(arguments.contains(&long));
    assert!(arguments.contains("safe"));
    assert!(!arguments.contains('\x1b'));
    assert!(!arguments.contains("hidden"));
    assert!(!arguments.contains('\u{202e}'));
}

#[test]
fn default_deny_and_keys_only_when_focused() {
    let card = ApprovalCard::from_request(approval(ApprovalState::Pending)).unwrap();
    let mut center = ApprovalCenterView::new(vec![card]);
    assert!(!center.handle_key("v"));
    assert!(!center.handle_key("e"));
    assert!(center.actions(0).is_empty());
    assert!(center.handle_key(F5));
    assert_eq!(center.default_focus(), ApprovalDecision::Deny);
    assert!(center.render(0).unwrap().contains(APPROVAL_BANNER));
    assert!(center.handle_key("v"));
    assert!(center.actions(0).is_empty());
    assert!(center.handle_key(ESCAPE));
    assert!(center.actions(0).contains(&ApprovalDecision::Deny));
    assert!(center.handle_key(ESCAPE));
    assert!(center.render(0).is_none());
}

#[test]
fn server_ttl_boundaries_disable_every_decision() {
    assert_eq!(DEFAULT_TTL_MS, 600_000);
    for deadline in [60_000, DEFAULT_TTL_MS, 3_600_000] {
        let mut record = approval(ApprovalState::Pending);
        record.deadline_at_ms = deadline;
        let center = open(vec![ApprovalCard::from_request(record).unwrap()]);
        assert!(
            center
                .render(deadline - 1)
                .unwrap()
                .contains("1 ms remaining")
        );
        for now in [deadline, deadline + 1] {
            assert!(center.actions(now).is_empty());
            assert!(center.render(now).unwrap().contains("Expired"));
            for &decision in ApprovalDecision::ALL {
                assert!(center.begin_decision(decision, None, "write", now).is_err());
            }
            assert!(
                center
                    .build_batch(&[0], ApprovalDecision::Deny, "batch", now)
                    .is_err()
            );
        }
    }
}

#[test]
fn allow_always_requires_explicit_scope() {
    let center = open(vec![
        ApprovalCard::from_request(approval(ApprovalState::Pending)).unwrap(),
    ]);
    assert!(
        center
            .begin_decision(ApprovalDecision::AllowAlways, None, "write", 0)
            .is_err()
    );
    for scope in [
        PermissionScopeKind::Session,
        PermissionScopeKind::Local,
        PermissionScopeKind::Project,
    ] {
        let action = ready(
            center
                .begin_decision(ApprovalDecision::AllowAlways, Some(scope), "write", 0)
                .unwrap(),
        );
        assert_eq!(action.standing_scope(), Some(scope));
        let request = decision_request("rpc", &action).unwrap();
        assert_eq!(request.method, "approval.decide");
        assert_eq!(
            request.params["scope"]["resource_scope"],
            json!(["workspace"])
        );
        assert_eq!(request.params["decision_seq"], 0);
    }
}

#[test]
fn irreversible_requires_two_acknowledgments_and_rechecks_expiry() {
    let mut record = approval(ApprovalState::Pending);
    record.reversibility = Reversibility::Irreversible.into();
    let center = open(vec![ApprovalCard::from_request(record).unwrap()]);
    let prepare = || {
        let ReviewAction::Confirm(confirmation) = center
            .begin_decision(ApprovalDecision::AllowOnce, None, "write", 0)
            .unwrap()
        else {
            panic!("irreversible decision was immediately ready")
        };
        confirmation
    };
    let mut confirmation = prepare();
    assert!(confirmation.render().contains("Confirm 1/2"));
    assert!(
        center
            .confirm_decision(&mut confirmation, 0)
            .unwrap()
            .is_none()
    );
    assert!(confirmation.render().contains("Confirm 2/2"));
    assert!(
        center
            .confirm_decision(&mut confirmation, 1)
            .unwrap()
            .is_some()
    );
    assert!(
        center
            .confirm_decision(&mut confirmation, 1)
            .unwrap()
            .is_none()
    );
    let mut expired = prepare();
    assert!(center.confirm_decision(&mut expired, 0).unwrap().is_none());
    assert!(matches!(
        center.confirm_decision(&mut expired, DEFAULT_TTL_MS),
        Err(ErrorCode::Conflict)
    ));
}

#[test]
fn first_decision_wins_and_conflict_projects_only_the_winner() {
    for (first, second, winning_status) in [
        (
            ApprovalDecision::AllowOnce,
            ApprovalDecision::Deny,
            ApprovalState::ApprovedPendingExecution,
        ),
        (
            ApprovalDecision::Deny,
            ApprovalDecision::AllowOnce,
            ApprovalState::Denied,
        ),
    ] {
        let record = approval(ApprovalState::Pending);
        let mut center = open(vec![ApprovalCard::from_request(record.clone()).unwrap()]);
        let first = ready(center.begin_decision(first, None, "first", 0).unwrap());
        let second = ready(center.begin_decision(second, None, "second", 0).unwrap());
        let mut gate = ApprovalGate::new(record.binding.approval_id, record.deadline_at_ms);
        let winner = gate.decide(first.decision(), 1).unwrap();
        assert_eq!(winner.status, winning_status);
        assert_eq!(winner.decision_seq, 1);
        assert_eq!(gate.decide(first.decision(), 1).unwrap(), winner);
        let mut error = gate.decide(second.decision(), 1).unwrap_err();
        error.message_key = SECRET.into();
        error.data.as_mut().unwrap()["args"] = json!(SECRET);
        let ui_error = center
            .apply_conflict(second.decision(), &error, SECRET)
            .unwrap();
        assert_eq!(ui_error.state, UiState::Conflict);
        assert_eq!(ui_error.reason, "stale_decision");
        let error = serde_json::to_value(ui_error).unwrap();
        assert_eq!(error.as_object().unwrap().len(), 8);
        assert_eq!(error["message_args"][1], 1);
        assert!(!kiana_json::js_object::stringify(&error).contains(SECRET));
        assert!(center.actions(1).is_empty());
        assert_eq!(gate.decide(first.decision(), 2).unwrap(), winner);
    }
}

#[test]
fn invalidation_is_read_only_and_batch_selection_only_denies() {
    let pending = approval(ApprovalState::Pending);
    let mut invalidated = approval(ApprovalState::Invalidated);
    invalidated.binding.approval_id = "a2".into();
    let mut center = open(vec![
        ApprovalCard::from_request(pending).unwrap(),
        ApprovalCard::from_request(invalidated).unwrap(),
    ]);
    assert_eq!(center.batch_actions(&[0], 0), &[ApprovalDecision::Deny]);
    assert!(center.batch_actions(&[1], 0).is_empty());
    assert!(center.batch_actions(&[0], DEFAULT_TTL_MS).is_empty());
    for decision in [ApprovalDecision::AllowOnce, ApprovalDecision::AllowAlways] {
        let error = center.build_batch(&[0], decision, "batch", 0).unwrap_err();
        assert_eq!(error.code, ErrorCode::InvalidParams);
        assert_eq!(error.data.unwrap()["reason"], "batch_approve_forbidden");
    }
    assert!(center.select(1));
    assert!(center.actions(0).is_empty());
    for selection in [&[1][..], &[0, 1], &[0, 0], &[2], &[]] {
        assert!(
            center
                .build_batch(selection, ApprovalDecision::Deny, "batch", 0)
                .is_err()
        );
    }
    let decision = center
        .build_batch(&[0], ApprovalDecision::Deny, "batch", 0)
        .unwrap();
    let wire = batch_request("rpc", &decision).unwrap();
    assert_eq!(wire.method, "approval.decide_batch");
    assert_eq!(
        wire.params["items"],
        json!([{"approval_id": "a1", "decision_seq": 0}])
    );
    assert!(!wire.params.contains_key("decision"));
    let mut params = serde_json::to_value(decision).unwrap();
    params["decision"] = json!("allow_once");
    assert!(serde_json::from_value::<ApprovalDecideBatch>(params).is_err());
}

#[test]
fn malformed_input_never_yields_a_decision_or_echoes_arguments() {
    let valid = approval(ApprovalState::Pending);
    let mut missing_cas = serde_json::to_value(&valid).unwrap();
    missing_cas.as_object_mut().unwrap().remove("decision_seq");
    assert!(matches!(
        ApprovalCard::decode(missing_cas),
        Err(ErrorCode::InvalidParams)
    ));
    let mut invalid = serde_json::to_value(&valid).unwrap();
    invalid["binding"]["request_digest"] = Value::Null;
    invalid["args"] = json!(SECRET);
    assert!(matches!(
        ApprovalCard::decode(invalid),
        Err(ErrorCode::InvalidParams)
    ));
    let bad = PermissionCardRequest {
        tool_name: "".into(),
        args: json!(SECRET),
        cwd: "".into(),
        decision_reason: SECRET.into(),
        always_scopes: Vec::new(),
        dangerous: false,
    };
    let card = ApprovalCard::from_request(valid).unwrap();
    assert!(matches!(
        card.with_permission_card(&bad),
        Err(ErrorCode::InvalidParams)
    ));
    assert!(open(vec![]).actions(0).is_empty());
}

#[test]
fn unrelated_or_malformed_conflicts_are_ignored() {
    let mut center = open(vec![
        ApprovalCard::from_request(approval(ApprovalState::Pending)).unwrap(),
    ]);
    let action = ready(
        center
            .begin_decision(ApprovalDecision::Deny, None, "decision", 0)
            .unwrap(),
    );
    for error in [
        ProtocolError::new(ErrorCode::NotFound),
        ProtocolError::with_data(
            ErrorCode::Conflict,
            json!({"current": {"status": SECRET, "decision_seq": 1}}),
        ),
        ProtocolError::with_data(
            ErrorCode::Conflict,
            json!({"current": {"approval_id": "different", "status": "Denied", "decision_seq": 1}}),
        ),
    ] {
        assert!(
            center
                .apply_conflict(action.decision(), &error, "trace")
                .is_none()
        );
    }
    assert!(center.actions(0).contains(&ApprovalDecision::Deny));
}

#[test]
fn a_late_cas_response_cannot_roll_back_execution() {
    let card = ApprovalCard::from_request(approval(ApprovalState::Pending)).unwrap();
    let mut center = open(vec![card]);
    for status in [
        ApprovalState::ApprovedPendingExecution,
        ApprovalState::Executing,
        ApprovalState::Executed,
        ApprovalState::ApprovedPendingExecution,
        ApprovalState::Pending,
    ] {
        center.apply_current(&ApprovalCas {
            approval_id: "a1".into(),
            status,
            decision_seq: 1,
        });
    }
    assert!(
        center
            .render(0)
            .unwrap()
            .contains("Executed · decision_seq: 1")
    );
    assert!(center.actions(0).is_empty());
}
