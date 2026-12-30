use super::*;
use crate::subagent::work::{
    WorkAcceptancePolicy, WorkApproval, WorkEvidence, WorkMode, WorkRecovery, WorkTerminal,
};

fn request(work_id: i64, run_id: &str) -> WorkRequest {
    WorkRequest {
        protocol: crate::subagent::work::WORK_PROTOCOL_VERSION,
        work_id: WorkId(work_id),
        run_id: RunId::new(run_id),
        plan_id: None,
        profile: "general-purpose".to_string(),
        prompt: "do the work".to_string(),
        mode: WorkMode::Task,
        approval: WorkApproval::Headless,
        recovery: WorkRecovery::Fail,
        acceptance_policy: WorkAcceptancePolicy::ReportOnly,
        acceptance_criteria: Vec::new(),
        workdir: None,
        isolation: None,
        depth: 1,
        max_turns: None,
        token_budget: None,
        timeout_seconds: None,
        max_calls: None,
        read_only: false,
        resumable: false,
        profile_hash: None,
    }
}

fn failure(work_id: i64, run_id: &str) -> WorkResult {
    WorkResult::failure(
        &request(work_id, run_id),
        "boom",
        1_700_000_000_000,
        1_700_000_000_001,
    )
}

#[test]
fn records_mut_rejects_a_non_object_records_field() {
    let mut value = JsonObject::new();
    value.insert("records".to_owned(), JsonValue::Bool(true));
    assert!(records_mut(&mut value).is_err());
}

#[test]
fn records_mut_rejects_a_missing_records_field() {
    let mut value = JsonObject::new();
    assert!(
        records_mut(&mut value).is_err(),
        "写路径不能静默重建损坏账本的 records 表"
    );
}

struct MissingRecords;

#[async_trait]
impl SessionChange for MissingRecords {
    async fn run(&self, tx: &dyn Tx) -> Result<Box<dyn std::any::Any + Send>, BoxError> {
        let mut draft = tx.doc(&work_target()).await?;
        draft.value_mut().shift_remove("records");
        Ok(Box::new(()))
    }
}

#[tokio::test]
async fn begin_fails_closed_when_the_records_map_is_missing() {
    let temp = tempfile::tempdir().expect("tempdir");
    let store = DurableWorkStore::new(temp.path());
    store
        .store
        .commit("session-missing", &MissingRecords)
        .await
        .expect("corrupt");

    let record = WorkRecord::new(request(1, "run-1"), "session-missing", None, None, 1);
    assert!(
        store.begin(record).await.is_err(),
        "begin must not rebuild a corrupt ledger or accept a duplicate id"
    );
    assert!(
        store.list_for_session("session-missing").await.is_err(),
        "reads and writes must fail closed on the same corruption"
    );
    assert!(
        store.allocate_work_id("session-missing").await.is_err(),
        "id allocation must not succeed against a corrupt ledger"
    );
}

mod execution;
mod ledger_cost;

#[test]
fn invalid_resumed_from_fails_closed() {
    assert!(resumed_from_of(&serde_json::json!({"resumedFrom": "nope"})).is_err());
    assert!(resumed_from_of(&serde_json::json!({"resumedFrom": 1.5})).is_err());
    assert!(resumed_from_of(&serde_json::json!({"resumedFrom": {}})).is_err());
    assert_eq!(
        resumed_from_of(&serde_json::json!({"resumedFrom": "5"})).expect("valid"),
        Some(WorkId(5))
    );
    assert_eq!(
        resumed_from_of(&serde_json::json!({})).expect("absent"),
        None
    );
    assert_eq!(
        resumed_from_of(&serde_json::json!({"resumedFrom": null})).expect("null"),
        None
    );
}

struct CorruptRecord;

#[async_trait]
impl SessionChange for CorruptRecord {
    async fn run(&self, tx: &dyn Tx) -> Result<Box<dyn std::any::Any + Send>, BoxError> {
        let mut draft = tx.doc(&work_target()).await?;
        records_mut(&mut draft.value_mut())?.insert("corrupt".to_owned(), JsonValue::Bool(true));
        Ok(Box::new(()))
    }
}

#[tokio::test]
async fn list_fails_closed_on_a_corrupt_record() {
    let temp = tempfile::tempdir().expect("tempdir");
    let store = DurableWorkStore::new(temp.path());
    store
        .begin(WorkRecord::new(
            request(1, "run-1"),
            "session-bad",
            None,
            None,
            1,
        ))
        .await
        .expect("begin");
    store
        .store
        .commit("session-bad", &CorruptRecord)
        .await
        .expect("corrupt");
    assert!(
        store.list_for_session("session-bad").await.is_err(),
        "a corrupt authoritative record must not be silently dropped"
    );
}

#[tokio::test]
async fn explicit_work_ids_advance_the_allocation_counter() {
    let temp = tempfile::tempdir().expect("tempdir");
    let store = DurableWorkStore::new(temp.path());
    store
        .begin(WorkRecord::new(
            request(100, "run-100"),
            "session-explicit",
            None,
            None,
            1,
        ))
        .await
        .expect("begin explicit");
    assert_eq!(
        store
            .allocate_work_id("session-explicit")
            .await
            .expect("allocate after explicit"),
        WorkId(101)
    );

    let error = store
        .begin(WorkRecord::new(
            request(i64::MAX, "run-max"),
            "session-max",
            None,
            None,
            1,
        ))
        .await
        .expect_err("i64::MAX has no room for a counter");
    assert!(error.to_string().contains("work id exhausted"), "{error}");
    // 其余 begin/allocate 不受影响：账本不能因为一次越界请求永久卡死。
    assert!(store.allocate_work_id("session-max").await.is_ok());
    store
        .begin(WorkRecord::new(
            request(i64::MAX - 1, "run-max-1"),
            "session-max",
            None,
            None,
            2,
        ))
        .await
        .expect("the id below i64::MAX is still valid");
    assert!(
        store.allocate_work_id("session-max").await.is_err(),
        "allocation must report exhaustion instead of repeating i64::MAX"
    );
}

#[tokio::test]
async fn a_resume_anchor_can_only_have_one_successor() {
    let temp = tempfile::tempdir().expect("tempdir");
    let store = DurableWorkStore::new(temp.path());
    let first = WorkRecord::new(request(10, "run-10"), "session-resume", None, None, 1)
        .with_resumed_from(WorkId(1));
    assert!(matches!(
        store.begin(first).await.expect("first"),
        WorkBegin::Started(_)
    ));

    let second = WorkRecord::new(request(11, "run-11"), "session-resume", None, None, 2)
        .with_resumed_from(WorkId(1));
    match store.begin(second).await.expect("second") {
        WorkBegin::AlreadyResumed(existing) => assert_eq!(existing.work_id, WorkId(10)),
        other => panic!("expected AlreadyResumed, got {other:?}"),
    }
}

#[tokio::test]
async fn releasing_a_resume_claim_allows_a_retry() {
    let temp = tempfile::tempdir().expect("tempdir");
    let store = DurableWorkStore::new(temp.path());
    store
        .begin(WorkRecord::new(
            request(1, "run-1"),
            "session-release",
            None,
            None,
            1,
        ))
        .await
        .expect("anchor");
    let successor = WorkRecord::new(request(2, "run-2"), "session-release", None, None, 2)
        .with_resumed_from(WorkId(1));
    assert!(matches!(
        store.begin(successor).await.expect("successor"),
        WorkBegin::Started(_)
    ));

    let retry = WorkRecord::new(request(3, "run-3"), "session-release", None, None, 3)
        .with_resumed_from(WorkId(1));
    assert!(matches!(
        store.begin(retry.clone()).await.expect("blocked"),
        WorkBegin::AlreadyResumed(_)
    ));
    assert!(
        store
            .release_resume("session-release", WorkId(2), &RunId::new("run-2"))
            .await
            .expect("release")
    );
    assert!(
        !store
            .release_resume("session-release", WorkId(2), &RunId::new("run-2"))
            .await
            .expect("second release"),
        "releasing twice is a no-op"
    );
    assert!(matches!(
        store.begin(retry).await.expect("retry"),
        WorkBegin::Started(_)
    ));
}

/// 回归（round-17 finding #1）：归还锚点必须在事务内复查“该记录仍有后继”。
/// 否则 W1→W2→W3 的链里，W3 还在运行时归还 W2 会让 W1 被并发恢复。
#[tokio::test]
async fn a_resume_claim_cannot_be_released_while_a_successor_claims_the_record() {
    let temp = tempfile::tempdir().expect("tempdir");
    let store = DurableWorkStore::new(temp.path());
    for (id, run, resumed_from) in [
        (1_i64, "run-1", None),
        (2_i64, "run-2", Some(WorkId(1))),
        (3_i64, "run-3", Some(WorkId(2))),
    ] {
        let mut record = WorkRecord::new(request(id, run), "session-chain", None, None, id as u64);
        if let Some(origin) = resumed_from {
            record = record.with_resumed_from(origin);
        }
        store.begin(record).await.expect("begin");
    }

    assert!(
        !store
            .release_resume("session-chain", WorkId(2), &RunId::new("run-2"))
            .await
            .expect("release blocked"),
        "W3 still claims W2; releasing W1 would allow a concurrent resume"
    );
    assert!(
        store
            .release_resume("session-chain", WorkId(3), &RunId::new("run-3"))
            .await
            .expect("release 3"),
        "W3 has no successor"
    );
    assert!(
        store
            .release_resume("session-chain", WorkId(2), &RunId::new("run-2"))
            .await
            .expect("release 2"),
        "after W3 is released, W2 can release W1"
    );
}

#[tokio::test]
async fn list_all_sessions_sees_every_ledger() {
    let temp = tempfile::tempdir().expect("tempdir");
    let store = DurableWorkStore::new(temp.path());
    for (session, work_id) in [("session-a", 21), ("session-b", 22)] {
        store
            .begin(WorkRecord::new(
                request(work_id, &format!("run-{work_id}")),
                session,
                None,
                None,
                1,
            ))
            .await
            .expect("begin");
    }
    let (records, skipped) = store.list_all_sessions().await.expect("scan");
    assert_eq!(skipped, 0);
    let mut work_ids = records
        .into_iter()
        .map(|record| record.work_id.0)
        .collect::<Vec<_>>();
    work_ids.sort_unstable();
    assert_eq!(work_ids, vec![21, 22]);
}

#[tokio::test]
async fn finish_accepts_a_result_without_a_run_id() {
    let temp = tempfile::tempdir().expect("tempdir");
    let store = DurableWorkStore::new(temp.path());
    store
        .begin(WorkRecord::new(
            request(12, "run-12"),
            "session-skip",
            None,
            None,
            1,
        ))
        .await
        .expect("begin");
    let mut result = failure(12, "run-12");
    result.run_id = None;

    match store.finish("session-skip", &result).await.expect("finish") {
        WorkFinish::Finished(record) => assert!(record.is_terminal()),
        other => panic!("expected Finished, got {other:?}"),
    }
}

#[test]
fn work_state_fields_use_camel_case() {
    let running = serde_json::to_value(WorkState::Running {
        session_file: Some("child.jsonl".to_string()),
    })
    .expect("running value");
    assert_eq!(
        running,
        serde_json::json!({"status": "running", "sessionFile": "child.jsonl"})
    );

    let terminal = serde_json::to_value(WorkState::Terminal {
        result: Box::new(failure(7, "run-7")),
        terminal_seq: 1,
    })
    .expect("terminal value");
    assert_eq!(terminal["status"], "terminal");
    assert_eq!(terminal["terminalSeq"], 1);
    assert!(terminal.get("terminal_seq").is_none());
}

#[tokio::test]
async fn work_id_counter_is_stored_as_a_string() {
    let temp = tempfile::tempdir().expect("tempdir");
    let store = DurableWorkStore::new(temp.path());
    store
        .allocate_work_id("session-counter")
        .await
        .expect("allocate");
    let value = store
        .store
        .snapshot("session-counter", &work_target())
        .await
        .expect("snapshot")
        .expect("document");
    assert!(
        value["nextWorkId"].is_string(),
        "the durable counter must not lose precision above 2^53"
    );
}

fn ledger(counter: Option<JsonValue>, record_keys: &[&str]) -> JsonObject {
    let mut value = JsonObject::new();
    if let Some(counter) = counter {
        value.insert("nextWorkId".to_owned(), counter);
    }
    let mut records = Map::new();
    for key in record_keys {
        records.insert((*key).to_string(), JsonValue::Object(Map::new()));
    }
    value.insert("records".to_owned(), JsonValue::Object(records));
    value
}

#[test]
fn next_work_id_accepts_numeric_and_string_forms() {
    let mut value = ledger(Some(JsonValue::from(7_i64)), &[]);
    assert_eq!(next_work_id_of(&value).expect("numeric"), 7);

    let large = (1_i64 << 53) + 3;
    value.insert(
        "nextWorkId".to_owned(),
        JsonValue::String(large.to_string()),
    );
    assert_eq!(next_work_id_of(&value).expect("string"), large);
}

/// 回归（round-17 finding #4）：旧版文档缺 `nextWorkId` 时从已有记录之后发号；
/// 字段存在但非法或落后于记录时必须 fail closed，不能回落 1 复用旧 id。
#[test]
fn next_work_id_fails_closed_instead_of_reusing_record_ids() {
    let legacy = ledger(None, &["2", "9"]);
    assert_eq!(
        next_work_id_of(&legacy).expect("legacy fallback"),
        10,
        "a legacy document without a counter must continue after its records"
    );

    for counter in [
        JsonValue::Bool(true),
        JsonValue::String("not-a-number".to_string()),
        JsonValue::from(0_i64),
        JsonValue::from(-3_i64),
    ] {
        let value = ledger(Some(counter.clone()), &[]);
        assert!(next_work_id_of(&value).is_err(), "must reject {counter:?}");
    }

    let behind = ledger(Some(JsonValue::from(3_i64)), &["2", "9"]);
    let error = next_work_id_of(&behind).expect_err("counter behind records");
    assert!(
        error.to_string().contains("behind existing records"),
        "{error}"
    );

    let non_numeric = ledger(Some(JsonValue::from(4_i64)), &["not-an-id"]);
    assert!(next_work_id_of(&non_numeric).is_err());
}

#[tokio::test]
async fn large_work_ids_survive_the_durable_round_trip() {
    let temp = tempfile::tempdir().expect("tempdir");
    let store = DurableWorkStore::new(temp.path());
    let work_id = WorkId((1_i64 << 53) + 1);
    let resumed_from = WorkId((1_i64 << 53) + 2);
    let record = WorkRecord::new(
        request(work_id.0, "run-large"),
        "session-large",
        None,
        None,
        1_700_000_000_000,
    )
    .with_resumed_from(resumed_from);
    store.begin(record).await.expect("begin");

    let loaded = store
        .load("session-large", work_id)
        .await
        .expect("load")
        .expect("record");
    assert_eq!(loaded.work_id, work_id);
    assert_eq!(loaded.request.work_id, work_id);
    assert_eq!(loaded.resumed_from, Some(resumed_from));

    store
        .finish("session-large", &failure(work_id.0, "run-large"))
        .await
        .expect("finish");
    let loaded = store
        .load("session-large", work_id)
        .await
        .expect("load terminal")
        .expect("record");
    let result = loaded.terminal_result().expect("terminal result");
    assert_eq!(result.work_id, work_id);
}

#[test]
fn live_guard_marks_work_as_live() {
    let session_id = "live-guard-session";
    let work_id = WorkId(9_999_999);
    let run_id = RunId::new("live-guard-run");
    assert!(!work_is_live(session_id, work_id, &run_id));

    let guard = WorkLiveGuard::register(session_id, work_id, &run_id);
    assert!(work_is_live(session_id, work_id, &run_id));
    drop(guard);
    assert!(!work_is_live(session_id, work_id, &run_id));
}

#[tokio::test]
async fn list_for_session_returns_all_records_sorted_and_scoped() {
    let temp = tempfile::tempdir().expect("tempdir");
    let store = DurableWorkStore::new(temp.path());
    // 故意乱序写入：读取必须按 createdAtMs/workId 升序，而不是插入顺序。
    store
        .begin(WorkRecord::new(
            request(12, "run-12"),
            "session-a",
            None,
            None,
            2_000,
        ))
        .await
        .expect("begin 12");
    store
        .begin(WorkRecord::new(
            request(11, "run-11"),
            "session-a",
            None,
            None,
            1_000,
        ))
        .await
        .expect("begin 11");
    store
        .begin(WorkRecord::new(
            request(13, "run-13"),
            "session-b",
            None,
            None,
            1_500,
        ))
        .await
        .expect("begin 13");
    store
        .finish("session-a", &failure(12, "run-12"))
        .await
        .expect("finish 12");

    let all = store
        .list_for_session("session-a")
        .await
        .expect("list session-a");
    assert_eq!(
        all.iter()
            .map(|record| record.work_id.0)
            .collect::<Vec<_>>(),
        vec![11, 12]
    );
    assert!(
        all.iter()
            .all(|record| record.parent_session_id == "session-a")
    );

    let recoverable = store
        .list_recoverable("session-a")
        .await
        .expect("list recoverable session-a");
    assert_eq!(
        recoverable
            .iter()
            .map(|record| record.work_id.0)
            .collect::<Vec<_>>(),
        vec![11]
    );
    assert!(!recoverable.iter().any(WorkRecord::is_terminal));

    let other = store
        .list_for_session("session-b")
        .await
        .expect("list session-b");
    assert_eq!(other.len(), 1);
    assert_eq!(other[0].work_id, WorkId(13));
}

/// Phase 3：账本提交产生编排层 span；遥测失败不影响提交结果。
#[tokio::test]
async fn work_commits_emit_orchestration_spans() {
    let temp = tempfile::tempdir().expect("tempdir");
    let store = DurableWorkStore::new(temp.path());
    let telemetry = Arc::new(kiana_telemetry::InMemoryTelemetryContext::new());
    store.set_telemetry(telemetry.clone());
    store
        .begin(WorkRecord::new(
            request(21, "run-21"),
            "session-1",
            None,
            None,
            1,
        ))
        .await
        .expect("begin");

    let spans = telemetry.get_spans();
    let span = spans
        .iter()
        .find(|span| span.name == "kiana.work.commit")
        .expect("work commit span");
    assert!(span.settled);
    assert_eq!(
        span.attributes.get("kiana.work.operation"),
        Some(&kiana_telemetry::AttributeValue::String(
            "begin".to_string()
        ))
    );
    assert_eq!(
        span.attributes.get("kiana.work.id"),
        Some(&kiana_telemetry::AttributeValue::String("21".to_string()))
    );
    assert_eq!(
        span.attributes.get("kiana.work.run_id"),
        Some(&kiana_telemetry::AttributeValue::String(
            "run-21".to_string()
        ))
    );
    assert!(matches!(span.status, kiana_telemetry::SpanStatus::Ok));
}

#[tokio::test]
async fn work_ids_are_allocated_durably_and_survive_reopen() {
    let temp = tempfile::tempdir().expect("tempdir");
    let first = DurableWorkStore::new(temp.path());
    let id1 = first.allocate_work_id("session-a").await.expect("id1");
    let id2 = first.allocate_work_id("session-a").await.expect("id2");
    assert!(id1.0 > 0);
    assert!(id2.0 > id1.0);

    let reopened = DurableWorkStore::new(temp.path());
    let id3 = reopened.allocate_work_id("session-a").await.expect("id3");
    assert!(id3.0 > id2.0, "counter must survive a new store instance");
}

#[tokio::test]
async fn begin_is_idempotent_and_finish_is_a_cas() {
    let temp = tempfile::tempdir().expect("tempdir");
    let store = DurableWorkStore::new(temp.path());
    let record = WorkRecord::new(
        request(7, "run-7"),
        "session-a",
        None,
        Some(std::process::id()),
        1_700_000_000_000,
    );
    assert!(matches!(
        store.begin(record.clone()).await.expect("begin"),
        WorkBegin::Started(_)
    ));
    let existing = store.begin(record).await.expect("begin again");
    assert!(matches!(existing, WorkBegin::Existing(_)));

    let result = failure(7, "run-7");
    let won = store.finish("session-a", &result).await.expect("finish");
    let WorkFinish::Finished(finished) = won else {
        panic!("first finish must win: {won:?}");
    };
    assert!(finished.is_terminal());
    assert_eq!(finished.terminal_seq(), 1);
    assert!(matches!(
        store
            .finish("session-a", &result)
            .await
            .expect("finish again"),
        WorkFinish::NotApplied(_)
    ));

    let reopened = DurableWorkStore::new(temp.path());
    let loaded = reopened
        .load("session-a", WorkId(7))
        .await
        .expect("load")
        .expect("record");
    assert!(loaded.is_terminal());
    assert!(matches!(
        loaded.terminal_result().map(|result| &result.terminal),
        Some(WorkTerminal::Failed { .. })
    ));
}

#[tokio::test]
async fn attach_session_is_durable_and_recoverable() {
    let temp = tempfile::tempdir().expect("tempdir");
    let store = DurableWorkStore::new(temp.path());
    let record = WorkRecord::new(request(8, "run-8"), "session-a", None, None, 100);
    store.begin(record).await.expect("begin");
    store
        .attach_session(
            "session-a",
            WorkId(8),
            &RunId::new("run-8"),
            "/tmp/child.jsonl",
        )
        .await
        .expect("attach");

    let reopened = DurableWorkStore::new(temp.path());
    let loaded = reopened
        .load("session-a", WorkId(8))
        .await
        .expect("load")
        .expect("record");
    assert_eq!(loaded.session_file(), Some("/tmp/child.jsonl"));
    assert_eq!(
        reopened
            .list_recoverable("session-a")
            .await
            .expect("list")
            .len(),
        1
    );
}

#[tokio::test]
async fn finish_without_a_running_record_reports_missing_or_not_applied() {
    let temp = tempfile::tempdir().expect("tempdir");
    let store = DurableWorkStore::new(temp.path());
    let result = failure(9, "run-9");
    assert!(matches!(
        store.finish("session-a", &result).await.expect("finish"),
        WorkFinish::Missing
    ));

    let record = WorkRecord::new(request(9, "run-9"), "session-a", None, None, 100);
    store.begin(record).await.expect("begin");
    let other = failure(9, "run-other");
    assert!(matches!(
        store.finish("session-a", &other).await.expect("finish"),
        WorkFinish::NotApplied(_)
    ));
}

#[test]
fn duplicate_live_guards_share_one_registration() {
    let session_id = "live-guard-refcount";
    let work_id = WorkId(9_999_998);
    let run_id = RunId::new("live-guard-refcount-run");
    let first = WorkLiveGuard::register(session_id, work_id, &run_id);
    let second = WorkLiveGuard::register(session_id, work_id, &run_id);
    drop(second);
    assert!(
        work_is_live(session_id, work_id, &run_id),
        "the loser's guard must not unregister the live run"
    );
    drop(first);
    assert!(!work_is_live(session_id, work_id, &run_id));
}

#[tokio::test]
async fn large_u64_fields_survive_the_durable_round_trip() {
    let temp = tempfile::tempdir().expect("tempdir");
    let store = DurableWorkStore::new(temp.path());
    let mut request = request(51, "run-51");
    request.token_budget = Some(u64::MAX);
    request.timeout_seconds = Some(u64::MAX - 1);
    request.max_calls = Some(u64::MAX - 2);
    store
        .begin(WorkRecord::new(
            request,
            "session-u64",
            None,
            None,
            u64::MAX - 3,
        ))
        .await
        .expect("begin");

    let mut result = failure(51, "run-51");
    result.usage.input_tokens = u64::MAX;
    result.usage.output_tokens = u64::MAX - 1;
    result.usage.cache_read_tokens = u64::MAX - 2;
    result.usage.cache_write_tokens = u64::MAX - 3;
    result.usage.total_tokens = u64::MAX - 4;
    result.usage.tool_calls = u64::MAX - 5;
    result.usage.turns = Some(u64::MAX - 6);
    result.started_at_ms = u64::MAX - 7;
    result.finished_at_ms = u64::MAX - 8;
    result.evidence.push(WorkEvidence {
        seq: u64::MAX - 9,
        tool: "bash".to_string(),
        tool_call_id: Some("call-1".to_string()),
        args_sha256: "args".to_string(),
        output_sha256: "output".to_string(),
        arguments: None,
        output: None,
        args_artifact: None,
        output_artifact: None,
        status: "completed".to_string(),
        failure_stage: None,
        host_builtin: Some(true),
        signed_receipt: None,
    });
    store.finish("session-u64", &result).await.expect("finish");

    let loaded = store
        .load("session-u64", WorkId(51))
        .await
        .expect("load")
        .expect("record");
    assert_eq!(loaded.created_at_ms, u64::MAX - 3);
    assert_eq!(loaded.request.token_budget, Some(u64::MAX));
    assert_eq!(loaded.request.timeout_seconds, Some(u64::MAX - 1));
    assert_eq!(loaded.request.max_calls, Some(u64::MAX - 2));
    let stored = loaded.terminal_result().expect("terminal result");
    assert_eq!(stored.started_at_ms, u64::MAX - 7);
    assert_eq!(stored.finished_at_ms, u64::MAX - 8);
    assert_eq!(stored.evidence[0].seq, u64::MAX - 9);
    assert_eq!(stored.usage.input_tokens, u64::MAX);
    assert_eq!(stored.usage.output_tokens, u64::MAX - 1);
    assert_eq!(stored.usage.cache_read_tokens, u64::MAX - 2);
    assert_eq!(stored.usage.cache_write_tokens, u64::MAX - 3);
    assert_eq!(stored.usage.total_tokens, u64::MAX - 4);
    assert_eq!(stored.usage.tool_calls, u64::MAX - 5);
    assert_eq!(stored.usage.turns, Some(u64::MAX - 6));
}

struct DropRecords;

#[async_trait]
impl SessionChange for DropRecords {
    async fn run(&self, tx: &dyn Tx) -> Result<Box<dyn std::any::Any + Send>, BoxError> {
        let mut draft = tx.doc(&work_target()).await?;
        draft.value_mut().shift_remove("records");
        Ok(Box::new(()))
    }
}

#[tokio::test]
async fn list_and_load_fail_closed_on_a_missing_records_field() {
    let temp = tempfile::tempdir().expect("tempdir");
    let store = DurableWorkStore::new(temp.path());
    store
        .begin(WorkRecord::new(
            request(61, "run-61"),
            "session-missing",
            None,
            None,
            1,
        ))
        .await
        .expect("begin");
    store
        .store
        .commit("session-missing", &DropRecords)
        .await
        .expect("drop records");
    assert!(store.list_for_session("session-missing").await.is_err());
    assert!(store.load("session-missing", WorkId(61)).await.is_err());
}
fn v2_header(work_id: i64, owner: &str) -> WorkHeader {
    WorkHeader {
        revision: 1,
        owner_epoch: 1,
        reconciliation: Vec::new(),
        control: WorkControl::default(),
        work_uid: new_work_uid(),
        work_id: WorkId(work_id),
        conversation_id: owner.to_string(),
        owner_conversation_id: owner.to_string(),
        reference_only: false,
        forked_from: None,
        objective: "ship the release".to_string(),
        constraints: Vec::new(),
        acceptance_criteria: vec!["tests_passed:cargo test".to_string()],
        default_profile: "general-purpose".to_string(),
        state: WorkLifecycle::Open,
        active_run_id: None,
        created_at_ms: 1,
        updated_at_ms: 1,
        created_by: "user".to_string(),
        legacy_resumed_from: None,
        detached: false,
        runs: BTreeMap::new(),
    }
}

#[tokio::test]
async fn create_work_supports_multiple_runs_with_a_stable_work_id() {
    let temp = tempfile::tempdir().expect("tempdir");
    let store = DurableWorkStore::new(temp.path());
    let created = store
        .create_work(v2_header(5, "session-v2"))
        .await
        .expect("create");
    assert_eq!(created.state, WorkLifecycle::Open);
    assert!(created.runs.is_empty(), "zero-run work");

    assert!(matches!(
        store
            .begin_run(WorkRecord::new(
                request(5, "run-a"),
                "session-v2",
                None,
                None,
                10,
            ))
            .await
            .expect("first run"),
        WorkBegin::Started(_)
    ));
    store
        .finish("session-v2", &failure(5, "run-a"))
        .await
        .expect("finish first");

    assert!(matches!(
        store
            .begin_run(
                WorkRecord::new(request(5, "run-b"), "session-v2", None, None, 20)
                    .with_resumed_from(WorkId(5))
            )
            .await
            .expect("second run"),
        WorkBegin::Started(_)
    ));
    let loaded = store
        .load_work("session-v2", WorkId(5))
        .await
        .expect("load")
        .expect("header");
    assert_eq!(loaded.work_id, WorkId(5), "the Work id must stay stable");
    assert_eq!(loaded.runs.len(), 2, "both runs are retained");
    assert_eq!(loaded.state, WorkLifecycle::Running);
    assert_eq!(
        loaded.active_run_id.as_ref().map(|run| run.0.as_str()),
        Some("run-b")
    );
    // v1 适配器读到的仍是 tip run（同一 WorkId）。
    let tip = store
        .load("session-v2", WorkId(5))
        .await
        .expect("load v1 adapter")
        .expect("tip");
    assert_eq!(tip.run_id, RunId::new("run-b"));
}

#[test]
fn non_owner_cannot_append_runs() {
    // 事务 helper 直接验证 owner 守卫：非 owner 的 record 即使能看到同一账本
    // 也不能追加 Run（存储目录隔离是另一层）。
    let mut value = JsonObject::new();
    value.insert("version".to_owned(), JsonValue::from(2_u32));
    value.insert("nextWorkId".to_owned(), JsonValue::from(1_i64));
    value.insert("records".to_owned(), JsonValue::Object(Map::new()));
    value.insert("works".to_owned(), JsonValue::Object(Map::new()));
    let owner = WorkRecord::new(request(7, "run-owner"), "owner-session", None, None, 1);
    assert!(matches!(
        begin_record(&mut value, &owner, false).expect("owner begin"),
        WorkBegin::Started(_)
    ));
    let intruder = WorkRecord::new(
        request(7, "run-intruder"),
        "intruder-session",
        None,
        None,
        2,
    );
    let error = begin_record(&mut value, &intruder, false).expect_err("non-owner must be rejected");
    assert!(
        error.to_string().contains("owned by conversation"),
        "{error}"
    );
}

#[tokio::test]
async fn fork_copy_allocates_a_new_uid_and_keeps_runs() {
    let temp = tempfile::tempdir().expect("tempdir");
    let store = DurableWorkStore::new(temp.path());
    let original = store
        .create_work(v2_header(3, "session-fork"))
        .await
        .expect("create");
    store
        .begin_run(WorkRecord::new(
            request(3, "run-3"),
            "session-fork",
            None,
            None,
            1,
        ))
        .await
        .expect("begin");
    store
        .finish("session-fork", &failure(3, "run-3"))
        .await
        .expect("finish");

    let forked = store
        .fork_work("session-fork", WorkId(3), None)
        .await
        .expect("fork");
    assert_ne!(forked.work_uid, original.work_uid);
    assert_eq!(
        forked.forked_from.as_deref(),
        Some(original.work_uid.as_str())
    );
    assert_ne!(forked.work_id, original.work_id);
    assert_eq!(forked.runs.len(), 1, "runs snapshot is copied");
    assert_eq!(forked.owner_conversation_id, "session-fork");
    for run in forked.runs.values() {
        assert_eq!(
            run.work_id, forked.work_id,
            "forked run must belong to the new Work"
        );
        assert_eq!(
            run.parent_session_id, "session-fork",
            "forked run must belong to the new owner conversation"
        );
        assert_eq!(
            run.resumed_from, None,
            "forked runs must not keep a resume anchor"
        );
    }

    // 运行中的 Work 不能 fork（否则会出现第二个 running 权威）。
    assert!(matches!(
        store
            .begin_run(
                WorkRecord::new(
                    request(forked.work_id.0, "run-fork-live"),
                    "session-fork",
                    None,
                    None,
                    3,
                )
                .with_resumed_from(forked.work_id)
            )
            .await
            .expect("begin on the fork"),
        WorkBegin::Started(_)
    ));
    let error = store
        .fork_work("session-fork", forked.work_id, None)
        .await
        .expect_err("running work must not fork");
    assert!(error.to_string().contains("while it is running"), "{error}");
    // fork_copy 必须生成新 uid：显式传入原 uid 必须拒绝。
    assert!(
        store
            .fork_work("session-fork", WorkId(3), Some(original.work_uid.clone()))
            .await
            .is_err()
    );
}

#[tokio::test]
async fn work_state_transitions_are_owner_checked_and_close_rejects_running() {
    let temp = tempfile::tempdir().expect("tempdir");
    let store = DurableWorkStore::new(temp.path());
    store
        .create_work(v2_header(8, "session-state"))
        .await
        .expect("create");
    store
        .begin_run(WorkRecord::new(
            request(8, "run-8"),
            "session-state",
            None,
            None,
            1,
        ))
        .await
        .expect("begin");
    assert!(
        store
            .set_work_state(
                "session-state",
                WorkId(8),
                &[WorkLifecycle::Submitted],
                WorkLifecycle::Closed
            )
            .await
            .is_err()
    );
    let header = store
        .load_work("session-state", WorkId(8))
        .await
        .expect("load")
        .expect("header");
    assert!(!header.is_writable_by("intruder"));
    assert!(header.is_writable_by("session-state"));
    store
        .finish("session-state", &failure(8, "run-8"))
        .await
        .expect("finish");
    let accepted = store
        .set_work_state(
            "session-state",
            WorkId(8),
            &[WorkLifecycle::Submitted],
            WorkLifecycle::Accepted,
        )
        .await
        .expect("accept");
    assert_eq!(accepted.state, WorkLifecycle::Accepted);
}

struct SeedV1(WorkRecord);

#[async_trait]
impl SessionChange for SeedV1 {
    async fn run(&self, tx: &dyn Tx) -> Result<Box<dyn std::any::Any + Send>, BoxError> {
        let mut draft = tx.doc(&work_target()).await?;
        let encoded = encode_record(&self.0)?;
        let value = &mut *draft.value_mut();
        value.clear();
        value.insert("version".to_owned(), JsonValue::from(1_u32));
        value.insert("nextWorkId".to_owned(), JsonValue::String("6".to_owned()));
        let mut records = Map::new();
        records.insert(self.0.work_id.0.to_string(), encoded);
        value.insert("records".to_owned(), JsonValue::Object(records));
        Ok(Box::new(()))
    }
}

#[tokio::test]
async fn v2_work_id_uid_and_runs_survive_reopen() {
    let temp = tempfile::tempdir().expect("tempdir");
    let store = DurableWorkStore::new(temp.path());
    let work = store
        .create_work(v2_header(11, "session-reopen"))
        .await
        .expect("create");
    store
        .begin_run(WorkRecord::new(
            request(11, "run-11"),
            "session-reopen",
            None,
            None,
            1,
        ))
        .await
        .expect("begin");
    store
        .finish("session-reopen", &failure(11, "run-11"))
        .await
        .expect("finish");
    drop(store);

    let reopened = DurableWorkStore::new(temp.path());
    let loaded = reopened
        .load_work("session-reopen", WorkId(11))
        .await
        .expect("load")
        .expect("header");
    assert_eq!(loaded.work_id, work.work_id);
    assert_eq!(loaded.work_uid, work.work_uid, "workUid survives restart");
    assert_eq!(loaded.runs.len(), 1);
    assert_eq!(loaded.state, WorkLifecycle::Submitted);
}

#[tokio::test]
async fn v1_records_are_readable_and_migrate_on_the_next_write() {
    let temp = tempfile::tempdir().expect("tempdir");
    let store = DurableWorkStore::new(temp.path());
    let legacy = WorkRecord::new(request(5, "run-5"), "session-v1", None, None, 1);
    store
        .store
        .commit("session-v1", &SeedV1(legacy))
        .await
        .expect("seed v1");

    // 读路径：不写盘也能适配成 v2 header。
    let adapted = store
        .load_work("session-v1", WorkId(5))
        .await
        .expect("load v1")
        .expect("header");
    assert_eq!(adapted.work_id, WorkId(5));
    assert_eq!(adapted.objective, "do the work");
    assert_eq!(adapted.created_by, "migration");

    // 第一次写事务触发迁移：works + legacyBackup + migration 记录。
    let allocated = store
        .allocate_work_id("session-v1")
        .await
        .expect("allocate triggers migration");
    assert_eq!(allocated, WorkId(6));
    let value = store
        .store
        .snapshot("session-v1", &work_target())
        .await
        .expect("snapshot")
        .expect("doc");
    assert_eq!(value.get("version").and_then(JsonValue::as_u64), Some(2));
    assert!(works_of(&value).is_some_and(|works| works.contains_key("5")));
    assert!(
        value
            .get("legacyBackup")
            .and_then(JsonValue::as_object)
            .is_some_and(|backup| backup.contains_key("5"))
    );
    assert_eq!(
        value
            .get("migration")
            .and_then(|migration| migration.get("fromVersion"))
            .and_then(JsonValue::as_u64),
        Some(1)
    );
    // 迁移后的 header 保持同一 work id / uid 稳定。
    let after = store
        .load_work("session-v1", WorkId(5))
        .await
        .expect("load after")
        .expect("header");
    assert_eq!(after.work_uid, adapted.work_uid);
}
