use kiana_interactive::render_core::approval::{
    ApprovalCard, ApprovalDecision, ApprovalKey, ApprovalOutcome, ApprovalSuggestionKind,
    WorkApprovalBinding, WorkApprovalMetadata, WorkApprovalQueue, WorkApprovalRequest,
};
use kiana_interactive::render_core::i18n::{Translator, builtin_pack};
use kiana_session::work_d0::Decision;

fn translator() -> Translator {
    let en = builtin_pack("en").expect("English language pack");
    Translator::new(en.clone(), en)
}

fn request(decision_seq: u64) -> WorkApprovalRequest {
    WorkApprovalRequest {
        metadata: WorkApprovalMetadata {
            work_uid: "work-abc".into(),
            run_id: "run-12".into(),
            decision_seq,
            binding_digest: format!("binding-{decision_seq}"),
            effect_summary: "Upload the build manifest".into(),
            trust_label: "trusted_project".into(),
            egress_target: Some("https://files.example:8443/v1/build".into()),
        },
        dangerous: true,
    }
}

#[test]
fn work_d4_tui_approval_card_dangerous_default_reject_and_blocks_enter() {
    let mut card = ApprovalCard::build_work_localized(&request(7), &translator());
    assert_eq!(
        card.focused_suggestion().unwrap().kind,
        ApprovalSuggestionKind::Reject
    );
    assert_eq!(
        card.handle_key(ApprovalKey::Enter),
        ApprovalOutcome::Ignored
    );
    assert_eq!(card.handle_key(ApprovalKey::Up), ApprovalOutcome::Moved);
    assert_eq!(
        card.focused_suggestion().unwrap().kind,
        ApprovalSuggestionKind::AllowOnce
    );
    assert_eq!(
        card.handle_key(ApprovalKey::Enter),
        ApprovalOutcome::Ignored
    );
    assert_eq!(
        card.handle_key(ApprovalKey::Char('1')),
        ApprovalOutcome::Ignored
    );
    assert_eq!(card.confirm_dangerous(), Some(ApprovalDecision::AllowOnce));
    assert_eq!(card.handle_key(ApprovalKey::Down), ApprovalOutcome::Moved);
    assert_eq!(
        card.confirm_dangerous(),
        Some(ApprovalDecision::Reject { reason: None })
    );
    let text = card.render_lines(120).join("\n");
    assert!(text.contains("> 2. Reject"), "{text}");
    assert!(!text.contains("Always allow"), "{text}");
}

#[test]
fn work_d4_tui_approval_queue_strict_fifo_and_decision_seq_binding() {
    let translator = translator();
    let mut queue = WorkApprovalQueue::default();
    let mut bindings = Vec::new();
    for sequence in 5..=8 {
        let request = request(sequence);
        bindings.push(WorkApprovalBinding::from(&request.metadata));
        queue.push(&request, &translator);
    }
    let [first, second, third, fourth] = bindings.as_slice() else {
        unreachable!("four queued bindings");
    };
    assert!(queue.resolve(second, Decision::ApproveOnce).is_none());
    assert_eq!(
        queue.handle_key(second, ApprovalKey::Up),
        ApprovalOutcome::Ignored
    );
    let mut stale = first.clone();
    stale.decision_seq -= 1;
    assert!(queue.resolve(&stale, Decision::Deny).is_none());
    stale.decision_seq = first.decision_seq;
    stale.binding_digest = "changed".into();
    assert!(queue.resolve(&stale, Decision::ApproveOnce).is_none());
    assert!(queue.resolve(&stale, Decision::Cancel).is_none());
    let mut stale = first.clone();
    stale.run_id = "old-run".into();
    assert!(queue.resolve(&stale, Decision::ApproveOnce).is_none());
    let mut stale = first.clone();
    stale.work_uid = "another-work".into();
    assert!(queue.resolve(&stale, Decision::Deny).is_none());

    let cancelled = queue.resolve(third, Decision::Cancel).unwrap();
    assert_eq!(
        (&cancelled.binding, cancelled.decision),
        (third, Decision::Cancel)
    );
    assert_eq!(queue.front().unwrap().0, first);
    let approved = queue.resolve(first, Decision::ApproveOnce).unwrap();
    assert_eq!(
        (&approved.binding, approved.decision),
        (first, Decision::ApproveOnce)
    );
    assert!(queue.resolve(first, Decision::Deny).is_none());
    assert_eq!(queue.front().unwrap().0, second);
    let denied = queue.resolve(second, Decision::Deny).unwrap();
    assert_eq!((&denied.binding, denied.decision), (second, Decision::Deny));
    assert_eq!(queue.front().unwrap().0, fourth);
    let expired = queue.resolve(fourth, Decision::Expire).unwrap();
    assert_eq!(
        (&expired.binding, expired.decision),
        (fourth, Decision::Expire)
    );
    assert!(queue.front().is_none());
}

#[test]
fn work_d4_tui_approval_card_redacts_secrets_and_shows_work_context() {
    let mut request = request(7);
    request.metadata.egress_target = Some(
        "https://account:private@files.example:8443/v1/build?token=query-value#fragment-value"
            .into(),
    );
    let translator = translator();
    let text = ApprovalCard::build_work_localized(&request, &translator)
        .render_lines(120)
        .join("\n");
    for expected in [
        "Work: work-abc",
        "Run: run-12",
        "Decision sequence: 7",
        "Trust: trusted_project",
        "Effect: Upload the build manifest",
        "Egress: files.example:8443/v1/build",
    ] {
        assert!(text.contains(expected), "{text}");
    }
    for secret in [
        "account",
        "private",
        "token=",
        "query-value",
        "fragment-value",
        "binding-7",
    ] {
        assert!(!text.contains(secret), "{text}");
    }

    for summary in [
        "Send Authorization: Bearer ab",
        "Send Cookie: sid=cd",
        "Run --access-token ef",
        "Send {'token': 'gh'}",
        "Send {'clientSecret': 'ab'}",
        "Download https://files.example/reports?key=ij",
    ] {
        request.metadata.effect_summary = summary.into();
        let text = ApprovalCard::build_work_localized(&request, &translator)
            .render_lines(120)
            .join("\n");
        assert!(text.contains("Effect: [REDACTED]"), "{text}");
        assert!(!text.contains(summary), "{text}");
    }
}
