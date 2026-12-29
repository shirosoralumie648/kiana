//! Crash/reconnect state must not re-enable a job or evict another receipt.
use super::{
    journal::{Entry, Files, Journal},
    *,
};

fn pending(n: usize) -> Entry {
    let id = format!("task-{n}");
    Entry {
        terminal: Some(tickets::reject(id.clone(), "test")),
        task_id: id,
        ticket_id: None,
        project: None,
        expires_at: now_ms() + 60_000,
        acknowledged: false,
        sent_at: now_ms(),
    }
}

#[test]
fn the_outbox_only_evicts_finished_deliveries() {
    let mut journal = Journal::default();
    for n in 0..kiana_server::mesh_client::MAX_PENDING_TASKS {
        assert!(journal.room());
        journal.tasks.push(pending(n));
    }
    assert!(!journal.room());
    journal.tasks[0].terminal = None;
    journal.tasks[0].expires_at = 0;
    assert!(!journal.room());
    journal.tasks[1].acknowledged = true;
    assert!(journal.room());
    assert!(journal.find("task-0").is_some());
    assert!(journal.find("task-1").is_none());
    assert_eq!(journal.tasks[0].label(false), "needs_review");
}

#[test]
fn reopening_clears_only_transient_connection_state() {
    let dir = tempfile::tempdir().unwrap();
    let files = Files::new(dir.path()).unwrap();
    let mut journal = Journal {
        online: true,
        tasks: vec![pending(1), pending(2)],
        ..Default::default()
    };
    journal.tasks[0].acknowledged = true;
    files.save(&mut journal).unwrap();
    files.control("pause").unwrap();
    let view: Value = serde_json::from_str(&files.status(true).unwrap()).unwrap();
    assert_eq!(view["online"], false);
    assert_eq!(view["paused"], true);
    let copy = files.load().unwrap();
    assert!(!copy.tasks[0].waiting());
    assert!(copy.tasks[1].waiting());
    assert_eq!(copy.tasks[1].sent_at, 0);
    files.begin().unwrap();
    assert!(files.paused().unwrap());
    files.control("resume").unwrap();
    assert!(!files.paused().unwrap());
}

fn config_for(root: &std::path::Path, allow_write: bool) -> Config {
    Config {
        agent: root.to_path_buf(),
        custom: None,
        root: root.to_path_buf(),
        ceiling: kiana_server::mesh_client::MeshLocalCeiling {
            allow_write,
            ..Default::default()
        },
        names: Vec::new(),
        projects: BTreeMap::new(),
        descriptions: BTreeMap::new(),
    }
}

#[test]
fn expired_oauth_credentials_are_detected_before_use() {
    use kiana_ai::auth::types::{ApiKeyCredential, Credential, OAuthCredential};
    let expired = Credential::OAuth(OAuthCredential::new("access", "refresh", 1_000.0));
    assert!(readiness::credential_expired(&expired, 1_000.0));
    assert!(readiness::credential_expired(&expired, 2_000.0));
    assert!(!readiness::credential_expired(&expired, 999.0));
    let no_expiry = Credential::OAuth(OAuthCredential::new("access", "refresh", 0.0));
    assert!(!readiness::credential_expired(&no_expiry, 2_000.0));
    let api_key = Credential::ApiKey(ApiKeyCredential::default());
    assert!(!readiness::credential_expired(&api_key, 2_000.0));
}

#[test]
fn status_reports_current_model_and_not_ready_reason() {
    let dir = tempfile::tempdir().unwrap();
    let files = Files::new(dir.path()).unwrap();
    let mut journal = Journal {
        projects: vec!["docs".into()],
        model: Some("fixture/local-test".into()),
        ready: Some(false),
        reason: Some("no_model".into()),
        ..Default::default()
    };
    files.save(&mut journal).unwrap();
    let text = files.status(false).unwrap();
    assert!(text.contains("执行者使用 fixture/local-test 模型"));
    assert!(text.contains("未就绪：没有可用模型"));
    let view: Value = serde_json::from_str(&files.status(true).unwrap()).unwrap();
    assert_eq!(view["model"], "fixture/local-test");
    assert_eq!(view["ready"], false);
    assert_eq!(view["reason"], "no_model");

    let empty = tempfile::tempdir().unwrap();
    let fresh = Files::new(empty.path()).unwrap();
    let text = fresh.status(false).unwrap();
    assert!(text.contains("执行者使用 未设置 的模型"));
    assert!(!text.contains("就绪状态"));
    let view: Value = serde_json::from_str(&fresh.status(true).unwrap()).unwrap();
    assert_eq!(view["ready"], true);
    assert_eq!(view["reason"], Value::Null);
}

#[test]
fn readiness_report_lists_fixed_reason_and_fix_hint() {
    let report = readiness::Report {
        model: Some("fixture/local-test".into()),
        problems: vec![readiness::Problem::new(
            kiana_pm_core::reasons::MODEL_AUTH_FAILED,
            "本地凭据已过期",
        )],
    };
    assert!(!report.ready());
    assert_eq!(
        report.reason(),
        Some(kiana_pm_core::reasons::MODEL_AUTH_FAILED)
    );
    let lines = report.lines();
    assert_eq!(lines.len(), 1);
    assert!(lines[0].contains("模型鉴权失败"));
    assert!(lines[0].contains("修复："));
    assert!(lines[0].contains("kiana auth login"));
    assert!(lines[0].contains("本地凭据已过期"));
    let ready = readiness::Report {
        model: Some("fixture/local-test".into()),
        problems: Vec::new(),
    };
    assert!(ready.ready());
    assert_eq!(ready.reason(), None);
    assert!(ready.lines().is_empty());
}

#[test]
fn workspace_check_reports_missing_root_and_cleans_write_probe() {
    let dir = tempfile::tempdir().unwrap();
    let mut config = config_for(dir.path(), false);
    config.ceiling.allowed_workspace_roots = vec![dir.path().join("missing")];
    let problem = readiness::check_workspaces(&config).unwrap();
    assert_eq!(problem.code, kiana_pm_core::reasons::WORKSPACE_UNAVAILABLE);
    assert!(problem.fix.contains("--allow-root"));

    config.ceiling.allowed_workspace_roots = vec![dir.path().to_path_buf()];
    assert!(readiness::check_workspaces(&config).is_none());
    config.ceiling.allow_write = true;
    assert!(readiness::check_workspaces(&config).is_none());
    let leftovers = std::fs::read_dir(dir.path())
        .unwrap()
        .filter_map(Result::ok)
        .filter(|entry| {
            entry
                .file_name()
                .to_string_lossy()
                .starts_with(".kiana-write-check-")
        })
        .count();
    assert_eq!(leftovers, 0);
}

#[test]
fn approval_outbox_reopens_unknown_and_never_stores_reason() {
    use super::journal::{ApprovalOutbox, ApprovalReceipt};
    use kiana_protocol::mesh_sync::relay::work::WorkApprovalOutcome;
    let dir = tempfile::tempdir().unwrap();
    let files = Files::new(dir.path()).unwrap();
    let mut outbox = ApprovalOutbox {
        version: 1,
        owner: "a".repeat(64),
        watermark: 0,
        receipts: vec![ApprovalReceipt {
            task_id: "task".into(),
            request_id: "request".into(),
            decision_id: "decision".into(),
            instance_id: "instance".into(),
            outcome: WorkApprovalOutcome::Unknown,
            decision: kiana_protocol::mesh_sync::relay::work::WorkDecision::Deny,
            expires_at: now_ms() + 60_000,
            acknowledged: false,
        }],
    };
    files.save_approvals(&outbox).unwrap();
    let reopened = files.load_approvals(&outbox.owner).unwrap();
    assert_eq!(reopened.receipts[0].outcome, WorkApprovalOutcome::Unknown);
    assert!(!reopened.receipts[0].acknowledged);
    outbox.receipts[0].outcome = WorkApprovalOutcome::Applied;
    files.save_approvals(&outbox).unwrap();
    assert_eq!(
        files.load_approvals(&outbox.owner).unwrap().receipts[0].outcome,
        WorkApprovalOutcome::Applied
    );
    let raw = std::fs::read_to_string(dir.path().join(format!(
        "executor/approval-receipts-v1-{}.json",
        outbox.owner
    )))
    .unwrap();
    assert!(!raw.contains("reason"));
}

#[test]
fn approval_outbox_is_isolated_by_account_and_expiry() {
    use super::journal::{ApprovalOutbox, ApprovalReceipt};
    use kiana_protocol::mesh_sync::relay::work::{WorkApprovalOutcome, WorkDecision};
    let dir = tempfile::tempdir().unwrap();
    let files = Files::new(dir.path()).unwrap();
    let owner = "a".repeat(64);
    let other = "b".repeat(64);
    let mut outbox = ApprovalOutbox {
        version: 1,
        owner: owner.clone(),
        watermark: 0,
        receipts: vec![ApprovalReceipt {
            task_id: "task".into(),
            request_id: "request".into(),
            decision_id: "decision".into(),
            instance_id: "instance".into(),
            outcome: WorkApprovalOutcome::Unknown,
            decision: WorkDecision::Deny,
            expires_at: 100,
            acknowledged: false,
        }],
    };
    files.save_approvals(&outbox).unwrap();
    assert!(files.load_approvals(&other).unwrap().receipts.is_empty());
    use super::journal::Replay;
    assert_eq!(
        outbox.replay(
            "task",
            "request",
            "decision",
            "instance",
            WorkDecision::Deny
        ),
        Replay::Repeat
    );
    assert_eq!(
        outbox.replay(
            "task",
            "request",
            "decision",
            "instance",
            WorkDecision::Once
        ),
        Replay::Conflict
    );
    assert_eq!(
        outbox.replay("task", "request", "other", "instance", WorkDecision::Deny),
        Replay::Conflict
    );
    assert_eq!(
        outbox.replay("task", "other", "decision", "instance", WorkDecision::Deny),
        Replay::New
    );
    assert_eq!(
        outbox.replay(
            "task",
            "request",
            "decision",
            "different-instance",
            WorkDecision::Deny
        ),
        Replay::Conflict
    );
    assert!(outbox.prune_expired(99));
    assert!(!outbox.prune_expired(50));
    assert_eq!(outbox.watermark, 99);
    assert!(outbox.prune_expired(100));
    assert!(outbox.receipts.is_empty());
    assert_eq!(files.load_approvals(&owner).unwrap().receipts.len(), 1);
}
