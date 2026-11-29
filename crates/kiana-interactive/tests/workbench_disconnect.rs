use kiana_interactive::workbench::operations;

use kiana_session_core::work_protocol::{
    SCHEMA_VERSION,
    commands::{ApprovalRequest, RecoveryAction, RecoveryProposal, WriteState},
    errors::{ErrorCode, ProtocolError},
    foreground::{FocusResolution, ForegroundDelta, ForegroundSnapshot, ReplayState},
};
use operations::{
    focus::{DisconnectGuard, RecoverySelection},
    i18n::Locale,
};

fn snapshot(sequence: u64) -> ForegroundSnapshot {
    ForegroundSnapshot {
        schema_version: SCHEMA_VERSION,
        session_id: "s1".into(),
        watermark_seq: sequence,
        focus: FocusResolution::None,
        candidates: vec![],
        inbox_counts: Default::default(),
        work_views: vec![],
        incomplete: false,
    }
}

#[test]
fn transport_loss_is_not_failure() {
    let mut client = DisconnectGuard::new(true, false);
    client.install(snapshot(11)).unwrap();
    client.disconnected();
    assert_eq!(
        client.banner(Locale::En).as_deref(),
        Some("Read-only / offline / data may be stale")
    );
    client.configure(false, false);
    assert!(client.banner(Locale::En).is_none());
    client.configure(true, false);
    assert_eq!(
        client.begin_write("w".into(), "w1"),
        Err(ErrorCode::CapabilityDenied)
    );
    assert_eq!(client.replay().snapshot().unwrap().watermark_seq, 11);
}

#[test]
fn reconnect_under_5s() {
    let mut client = DisconnectGuard::new(true, false);
    client.install(snapshot(11)).unwrap();
    client.disconnected();
    let mut clock_ms = 0;
    for attempt in 0..3 {
        clock_ms += DisconnectGuard::retry_after_ms(attempt);
    }
    client.reconnected(clock_ms);
    assert!(!client.can_write("w1"));
    clock_ms += 100;
    client.install(snapshot(12)).unwrap();
    assert!(client.can_write("w1") && clock_ms <= 5_000);
    client.configure(true, true);
    assert!(!client.can_write("w1"));
    assert_eq!(client.banner(Locale::En).as_deref(), Some("Read-only"));
}

#[test]
fn pending_write_not_confirmed() {
    let mut client = DisconnectGuard::new(true, false);
    client.install(snapshot(11)).unwrap();
    client.begin_write("send".into(), "w1").unwrap();
    client.server_restarted(10);
    assert_eq!(client.write_state("send"), Some(WriteState::Unknown));
    assert!(!client.confirm_restart());
    client.install(snapshot(1)).unwrap();
    assert!(!client.can_write("w1"));
    assert!(client.confirm_restart());
    assert_eq!(client.write_state("send"), Some(WriteState::Unknown));
    assert_eq!(
        client.begin_write("send".into(), "w1"),
        Err(ErrorCode::Conflict)
    );
    client.settle_write("send", Err(&ProtocolError::new(ErrorCode::Timeout)));
    assert_eq!(client.write_state("send"), Some(WriteState::Unknown));
    client.settle_write("send", Ok(()));
    assert_eq!(client.write_state("send"), Some(WriteState::Committed));
}

#[test]
fn gap_triggers_full_resync() {
    let mut client = DisconnectGuard::new(true, false);
    client.install(snapshot(1)).unwrap();
    assert_eq!(
        client.apply_delta(ForegroundDelta {
            from_seq: 513,
            to_seq: 520,
            events: vec![]
        }),
        Err(ErrorCode::ResyncRequired)
    );
    assert_eq!(client.replay().state(), ReplayState::ResnapshotRequired);
    assert!(!client.can_write("w1"));
    client.install(snapshot(520)).unwrap();
    assert!(client.can_write("w1"));
}

#[test]
fn recovery_actions_map() {
    let fixture = include_str!("../../../protocol/fixtures/ui-contract/recovery.json");
    let proposals: Vec<RecoveryProposal> = serde_json::from_str(fixture).unwrap();
    assert_eq!(
        proposals
            .iter()
            .map(|proposal| proposal.action)
            .collect::<Vec<_>>(),
        RecoveryAction::ALL
    );
    let mut default_cancel = RecoverySelection::new(&proposals, 100);
    assert_eq!(default_cancel.confirm(1, 0), Err(ErrorCode::InvalidParams));
    for proposal in &proposals {
        let mut selection = RecoverySelection::new(&proposals, 100);
        selection.choose(proposal.action).unwrap();
        assert_eq!(selection.confirm(0, 0), Err(ErrorCode::InvalidParams));
        assert_eq!(
            selection.confirm(proposal.confirmations, 100),
            Err(ErrorCode::Conflict)
        );
        assert_eq!(
            selection.confirm(proposal.confirmations, 99),
            Ok(proposal.action)
        );
        assert_eq!(
            selection.choose(RecoveryAction::MarkExecuted),
            Err(ErrorCode::Conflict)
        );
        assert_eq!(
            selection.confirm(proposal.confirmations, 99),
            Err(ErrorCode::Conflict)
        );
    }
}

#[test]
fn expired_approval_stays_readonly_on_reconnect() {
    let wire: serde_json::Value = include_str!("../../../protocol/fixtures/methods/methods.jsonl")
        .lines()
        .map(|line| serde_json::from_str::<serde_json::Value>(line).unwrap())
        .find(|frame| frame["method"] == "approval.request")
        .unwrap();
    let mut approval: ApprovalRequest = serde_json::from_value(wire["params"].clone()).unwrap();
    approval.deadline_at_ms = 100;
    let mut client = DisconnectGuard::new(true, false);
    client.install(snapshot(9)).unwrap();
    assert!(client.approval_actionable(&approval, 99));
    client.disconnected();
    assert!(!client.approval_actionable(&approval, 99));
    client.reconnected(101);
    client.install(snapshot(10)).unwrap();
    assert!(!client.approval_actionable(&approval, 101));
}
