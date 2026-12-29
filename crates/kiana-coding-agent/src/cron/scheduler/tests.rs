use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};

use super::super::schedule::ScheduleSpec;
use super::super::store::{FileCronStore, MemoryCronStore, resolve_script_path};
use super::*;

pub(super) fn at(text: &str) -> i64 {
    super::super::time::parse_iso8601(text).expect("timestamp")
}

#[derive(Default)]
pub(super) struct RecordingDispatcher {
    pub(super) seen: Mutex<Vec<DispatchRequest>>,
    fail: bool,
}

#[async_trait]
impl JobDispatcher for RecordingDispatcher {
    async fn dispatch(&self, request: DispatchRequest) -> Result<(), String> {
        self.seen.lock().expect("seen").push(request);
        if self.fail {
            Err("dispatch failed".to_string())
        } else {
            Ok(())
        }
    }
}

struct InspectingDispatcher {
    store: Arc<MemoryCronStore>,
    seen: Mutex<Vec<(Option<i64>, Option<i64>)>>,
}

#[async_trait]
impl JobDispatcher for InspectingDispatcher {
    async fn dispatch(&self, _request: DispatchRequest) -> Result<(), String> {
        let jobs = self.store.list_jobs().expect("jobs");
        let job = jobs.first().expect("job");
        self.seen
            .lock()
            .expect("seen")
            .push((job.next_run_at, job.pending_slot));
        Ok(())
    }
}

pub(super) fn job(id: &str, spec: ScheduleSpec, next_run_at: i64) -> CronJob {
    let mut job = CronJob::new(id, "prompt", spec);
    job.next_run_at = Some(next_run_at);
    job.grace_minutes = 5;
    job
}

fn scheduler(
    store: Arc<MemoryCronStore>,
    dispatcher: Arc<dyn JobDispatcher>,
    clock: Arc<AtomicI64>,
) -> CronScheduler<MemoryCronStore> {
    CronScheduler::new(
        store,
        ProcessFingerprint::current(),
        CronConfig::default(),
        dispatcher,
    )
    .with_clock(move || clock.load(Ordering::SeqCst))
}

pub(super) fn fixed_scheduler(
    store: Arc<MemoryCronStore>,
    dispatcher: Arc<dyn JobDispatcher>,
    now: i64,
) -> CronScheduler<MemoryCronStore> {
    scheduler(store, dispatcher, Arc::new(AtomicI64::new(now)))
}

#[tokio::test]
async fn impossible_cron_is_reported_and_never_dispatched() {
    let store = Arc::new(MemoryCronStore::new());
    let dispatcher = Arc::new(RecordingDispatcher::default());
    let now = at("2028-02-29T09:00:00Z");
    let task = job("impossible", ScheduleSpec::cron("0 9 31 2 *"), now);
    store.insert_legacy_job(&task);
    let scheduler = fixed_scheduler(store.clone(), dispatcher.clone(), now);
    for time in [now, now + 120, now + 86_400] {
        let report = scheduler.tick(time).await.expect("tick");
        assert!(report.dispatched.is_empty());
        assert!(
            report
                .warnings
                .iter()
                .any(|reason| reason.contains("cannot occur"))
        );
    }
    assert!(dispatcher.seen.lock().unwrap().is_empty());
}

#[tokio::test]
async fn leap_day_dispatch_does_not_repeat_after_restart() {
    let store = Arc::new(MemoryCronStore::new());
    let dispatcher = Arc::new(RecordingDispatcher::default());
    let slot = at("2028-02-29T09:00:00Z");
    let mut task = job("leap", ScheduleSpec::cron("0 9 29 2 *"), slot);
    task.grace_minutes = 1;
    task.next_run_at = None;
    store.insert_legacy_job(&task);
    let first = fixed_scheduler(store.clone(), dispatcher.clone(), slot);
    let initialized = first.tick(at("2026-01-01T00:00:00Z")).await.unwrap();
    assert_eq!(initialized.initialized, vec!["leap"]);
    assert_eq!(
        store.get_job("leap").unwrap().unwrap().next_run_at,
        Some(slot)
    );
    assert_eq!(first.tick(slot).await.unwrap().dispatched, vec!["leap"]);
    assert_eq!(
        store.get_job("leap").unwrap().unwrap().next_run_at,
        Some(at("2032-02-29T09:00:00Z"))
    );
    let restarted = fixed_scheduler(store.clone(), dispatcher.clone(), slot + 120);
    for now in [slot + 120, slot + 86_400] {
        assert!(restarted.tick(now).await.unwrap().dispatched.is_empty());
    }
    assert_eq!(dispatcher.seen.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn one_shot_fires_once_and_stops() {
    let store = Arc::new(MemoryCronStore::new());
    let dispatcher = Arc::new(RecordingDispatcher::default());
    let now = at("2026-11-07T10:00:00Z");
    store
        .save_job(&job(
            "once",
            ScheduleSpec::at("2026-11-07T09:59:00Z"),
            now - 60,
        ))
        .expect("save");
    let scheduler = fixed_scheduler(store.clone(), dispatcher.clone(), now);
    let report = scheduler.tick(now).await.expect("tick");
    assert_eq!(report.dispatched, vec!["once"]);
    assert_eq!(dispatcher.seen.lock().expect("seen").len(), 1);
    let stored = store.get_job("once").expect("get").expect("some");
    assert_eq!(stored.pending_slot, None);
    assert_eq!(stored.next_run_at, None);
    assert!(!stored.enabled, "one-shot must disable itself after firing");

    let report = scheduler.tick(now + 10).await.expect("tick again");
    assert!(report.dispatched.is_empty());
    let report = scheduler.tick(now + 10_000).await.expect("tick much later");
    assert!(report.dispatched.is_empty());
    assert_eq!(dispatcher.seen.lock().expect("seen").len(), 1);
    assert!(
        store
            .list_executions()
            .expect("executions")
            .iter()
            .all(|execution| { execution.status != ExecutionStatus::Missed })
    );
}

#[tokio::test]
async fn next_run_at_and_pending_slot_are_persisted_before_dispatch() {
    let store = Arc::new(MemoryCronStore::new());
    let dispatcher = Arc::new(InspectingDispatcher {
        store: store.clone(),
        seen: Mutex::new(Vec::new()),
    });
    let now = at("2026-11-07T10:00:00Z");
    store
        .save_job(&job("hourly", ScheduleSpec::duration("1h"), now))
        .expect("save");
    let scheduler = fixed_scheduler(store.clone(), dispatcher.clone(), now);
    let report = scheduler.tick(now).await.expect("tick");
    assert_eq!(report.dispatched, vec!["hourly"]);
    assert_eq!(
        dispatcher.seen.lock().expect("seen").as_slice(),
        &[(Some(now + 3_600), Some(now))]
    );
    let stored = store.get_job("hourly").expect("get").expect("some");
    assert_eq!(stored.next_run_at, Some(now + 3_600));
    assert_eq!(stored.pending_slot, None);
    assert_eq!(stored.pending_owner, None);
    assert_eq!(stored.last_run_at, Some(now));
    let executions = store.list_executions().expect("executions");
    assert_eq!(executions.len(), 1);
    assert_eq!(executions[0].status, ExecutionStatus::Completed);
}

#[tokio::test]
async fn pending_slot_without_execution_is_recovered_exactly_once() {
    let store = Arc::new(MemoryCronStore::new());
    let dispatcher = Arc::new(RecordingDispatcher::default());
    let now = at("2026-11-07T10:00:00Z");
    let mut job = job("recover", ScheduleSpec::duration("1h"), now + 3_600);
    job.pending_slot = Some(now - 10);
    job.pending_owner = Some(ProcessFingerprint::for_pid(999_999_999));
    store.save_job(&job).expect("save");
    let scheduler = fixed_scheduler(store.clone(), dispatcher.clone(), now);
    let report = scheduler.tick(now).await.expect("tick");
    assert_eq!(report.dispatched, vec!["recover"]);
    assert_eq!(report.recovered, vec!["recover"]);
    assert_eq!(dispatcher.seen.lock().expect("seen").len(), 1);

    let stored = store.get_job("recover").expect("get").expect("some");
    assert_eq!(stored.pending_slot, None);
    assert_eq!(stored.next_run_at, Some(now + 3_600));

    let second = scheduler.tick(now + 1).await.expect("second tick");
    assert!(second.dispatched.is_empty());
    assert_eq!(dispatcher.seen.lock().expect("seen").len(), 1);
}

#[tokio::test]
async fn expired_pending_slot_is_missed_not_dispatched() {
    let store = Arc::new(MemoryCronStore::new());
    let dispatcher = Arc::new(RecordingDispatcher::default());
    let now = at("2026-11-07T10:00:00Z");
    let mut job = job("expired", ScheduleSpec::duration("1h"), now + 3_600);
    job.grace_minutes = 0;
    job.pending_slot = Some(now - 1_000);
    job.pending_owner = Some(ProcessFingerprint::for_pid(999_999_999));
    store.save_job(&job).expect("save");
    let scheduler = fixed_scheduler(store.clone(), dispatcher.clone(), now);
    let report = scheduler.tick(now).await.expect("tick");
    assert!(report.dispatched.is_empty());
    assert_eq!(report.missed, vec!["expired"]);
    assert_eq!(dispatcher.seen.lock().expect("seen").len(), 0);
    let executions = store.list_executions().expect("executions");
    assert_eq!(executions[0].status, ExecutionStatus::Missed);
}

#[tokio::test]
async fn dead_owner_execution_becomes_unknown_and_is_never_redelivered() {
    let store = Arc::new(MemoryCronStore::new());
    let dispatcher = Arc::new(RecordingDispatcher::default());
    let now = at("2026-11-07T10:00:00Z");
    let slot = now - 10;
    let mut job = job("dead", ScheduleSpec::duration("1h"), now + 3_600);
    job.pending_slot = Some(slot);
    job.pending_owner = Some(ProcessFingerprint::for_pid(999_999_999));
    store.save_job(&job).expect("save");
    let mut execution = CronExecution::claimed(
        "run-dead",
        &job,
        slot,
        ProcessFingerprint::for_pid(999_999_999),
        slot,
    );
    execution.status = ExecutionStatus::Running;
    execution.delivery = Some(DeliveryRecord {
        claim_token: "token".to_string(),
        claimed_at: slot,
        delivered_at: None,
        unknown: false,
    });
    store.save_execution(&execution).expect("save execution");

    let scheduler = fixed_scheduler(store.clone(), dispatcher.clone(), now);
    let report = scheduler.tick(now).await.expect("tick");
    assert!(report.dispatched.is_empty());
    assert_eq!(report.unknown, vec!["run-dead"]);
    let stored = store.get_execution("run-dead").expect("get").expect("some");
    assert_eq!(stored.status, ExecutionStatus::Unknown);
    assert!(stored.delivery.as_ref().expect("delivery").unknown);

    let second = scheduler.tick(now + 1).await.expect("second");
    assert!(second.dispatched.is_empty());
    assert_eq!(dispatcher.seen.lock().expect("seen").len(), 0);
    let stored = store.get_job("dead").expect("get").expect("some");
    assert_eq!(stored.pending_slot, Some(slot));
    assert!(!second.warnings.is_empty());
}

#[tokio::test]
async fn live_owner_execution_is_left_alone() {
    let store = Arc::new(MemoryCronStore::new());
    let dispatcher = Arc::new(RecordingDispatcher::default());
    let now = at("2026-11-07T10:00:00Z");
    let slot = now - 10;
    let mut job = job("live", ScheduleSpec::duration("1h"), now + 3_600);
    job.pending_slot = Some(slot);
    job.pending_owner = Some(ProcessFingerprint::current());
    store.save_job(&job).expect("save");
    let mut execution =
        CronExecution::claimed("run-live", &job, slot, ProcessFingerprint::current(), slot);
    execution.status = ExecutionStatus::Running;
    store.save_execution(&execution).expect("save");

    let scheduler = fixed_scheduler(store.clone(), dispatcher, now);
    let report = scheduler.tick(now).await.expect("tick");
    assert!(report.dispatched.is_empty());
    assert_eq!(
        store
            .get_execution("run-live")
            .expect("get")
            .expect("some")
            .status,
        ExecutionStatus::Running
    );
}

#[tokio::test]
async fn overdue_jobs_are_missed_and_next_run_uses_catch_up_clamp() {
    let store = Arc::new(MemoryCronStore::new());
    let dispatcher = Arc::new(RecordingDispatcher::default());
    let now = at("2026-11-07T10:00:00Z");
    let mut short = job("short", ScheduleSpec::duration("10s"), now - 100_000);
    short.grace_minutes = 0;
    let mut long = job("long", ScheduleSpec::duration("8h"), now - 100_000);
    long.grace_minutes = 0;
    store.save_job(&short).expect("save");
    store.save_job(&long).expect("save");
    let scheduler = fixed_scheduler(store.clone(), dispatcher.clone(), now);
    let report = scheduler.tick(now).await.expect("tick");
    assert_eq!(report.missed.len(), 2);
    assert!(report.dispatched.is_empty());

    let short = store.get_job("short").expect("get").expect("some");
    assert_eq!(short.next_run_at, Some(now + 120), "half 5s clamps to 120s");
    let long = store.get_job("long").expect("get").expect("some");
    assert_eq!(long.next_run_at, Some(now + 7_200), "half 4h clamps to 2h");
}

#[tokio::test]
async fn missing_next_run_is_initialized_on_first_tick() {
    let store = Arc::new(MemoryCronStore::new());
    let dispatcher = Arc::new(RecordingDispatcher::default());
    let now = at("2026-11-07T10:00:00Z");
    let mut job = CronJob::new("cron", "prompt", ScheduleSpec::cron("0 9 * * *"));
    job.next_run_at = None;
    store.insert_legacy_job(&job);
    let scheduler = fixed_scheduler(store.clone(), dispatcher, now);
    let report = scheduler.tick(now).await.expect("tick");
    assert_eq!(report.initialized, vec!["cron"]);
    let stored = store.get_job("cron").expect("get").expect("some");
    assert_eq!(stored.next_run_at, Some(at("2026-11-08T09:00:00Z")));
}

#[tokio::test]
async fn dispatch_failure_is_recorded_as_failed() {
    let store = Arc::new(MemoryCronStore::new());
    let dispatcher = Arc::new(RecordingDispatcher {
        seen: Mutex::new(Vec::new()),
        fail: true,
    });
    let now = at("2026-11-07T10:00:00Z");
    store
        .save_job(&job("fails", ScheduleSpec::duration("1h"), now))
        .expect("save");
    let scheduler = fixed_scheduler(store.clone(), dispatcher, now);
    let report = scheduler.tick(now).await.expect("tick");
    assert_eq!(report.failed, vec!["fails"]);
    let executions = store.list_executions().expect("executions");
    assert_eq!(executions[0].status, ExecutionStatus::Failed);
    assert_eq!(executions[0].error.as_deref(), Some("dispatch failed"));
}

#[tokio::test]
async fn delivery_is_claimed_once_and_unknown_after_owner_death() {
    let store = Arc::new(MemoryCronStore::new());
    let now = at("2026-11-07T10:00:00Z");
    let job = job("delivery", ScheduleSpec::duration("1h"), now);
    store.save_job(&job).expect("save");
    let execution = CronExecution::claimed(
        "run-delivery",
        &job,
        now,
        ProcessFingerprint::for_pid(999_999_999),
        now,
    );
    store.save_execution(&execution).expect("save");
    let scheduler = fixed_scheduler(store.clone(), Arc::new(RecordingDispatcher::default()), now);

    let record = scheduler
        .claim_delivery("run-delivery", "token")
        .expect("claim");
    assert_eq!(record.claim_token, "token");
    let error = scheduler
        .claim_delivery("run-delivery", "second")
        .expect_err("second claim");
    assert!(matches!(error, CronError::DeliveryAlreadyClaimed(_)));

    scheduler
        .recover_orphaned_executions(now + 1)
        .expect("recover");
    let stored = store
        .get_execution("run-delivery")
        .expect("get")
        .expect("some");
    assert_eq!(stored.status, ExecutionStatus::Unknown);
    assert!(stored.delivery.as_ref().expect("delivery").unknown);
    let error = scheduler
        .mark_delivered("run-delivery", "token", now + 2)
        .expect_err("unknown delivery");
    assert!(matches!(error, CronError::DeliveryUnknown(_)));
}

#[tokio::test]
async fn script_escaping_managed_directory_is_rejected_by_validation() {
    let dir = std::env::temp_dir().join(format!(
        "kiana-cron-scripts-{}-{}",
        std::process::id(),
        now_secs()
    ));
    std::fs::create_dir_all(&dir).expect("mkdir");
    let mut job = CronJob::new("script", "prompt", ScheduleSpec::duration("1h"));
    job.script = Some("../escape.sh".to_string());
    assert!(job.validate(Some(&dir)).is_err());
    assert!(resolve_script_path(&dir, "../escape.sh").is_err());
}

/// 可控 dispatcher：执行 `slow_job` 时把共享时钟推进 `delta` 秒（不 sleep），记录调用顺序。
struct ClockStepDispatcher {
    clock: Arc<AtomicI64>,
    slow_job: &'static str,
    delta: i64,
    seen: Mutex<Vec<String>>,
}

impl ClockStepDispatcher {
    fn new(clock: &Arc<AtomicI64>, slow_job: &'static str, delta: i64) -> Arc<Self> {
        Arc::new(Self {
            clock: clock.clone(),
            slow_job,
            delta,
            seen: Mutex::new(Vec::new()),
        })
    }

    fn seen(&self) -> Vec<String> {
        self.seen.lock().expect("seen").clone()
    }
}

#[async_trait]
impl JobDispatcher for ClockStepDispatcher {
    async fn dispatch(&self, request: DispatchRequest) -> Result<(), String> {
        self.seen.lock().expect("seen").push(request.job.id.clone());
        if request.job.id == self.slow_job {
            self.clock.fetch_add(self.delta, Ordering::SeqCst);
        }
        Ok(())
    }
}

fn missed_error(store: &MemoryCronStore, job_id: &str) -> String {
    let executions = store.list_executions().expect("executions");
    let missed: Vec<_> = executions
        .iter()
        .filter(|execution| execution.job_id == job_id)
        .collect();
    assert_eq!(
        missed.len(),
        1,
        "expected exactly one missed record for {job_id}"
    );
    assert_eq!(missed[0].status, ExecutionStatus::Missed);
    assert_eq!(missed[0].finished_at, Some(missed[0].claimed_at));
    missed[0].error.clone().expect("missed reason")
}

#[tokio::test]
async fn grace_one_minute_is_checked_again_before_each_claim() {
    let base = at("2026-11-07T10:00:00Z");

    // 排在慢任务后面：B 扫描时只晚 58s，A 跑了 2s 后 B 恰好晚 60s（= grace），仍可启动。
    // 任务按 id 字典序执行；两种保存顺序都保证 a-slow 先于 b-target。
    let slow_id = "a-slow";
    let target_id = "b-target";
    for save_target_first in [false, true] {
        let store = Arc::new(MemoryCronStore::new());
        let clock = Arc::new(AtomicI64::new(base));
        let dispatcher = ClockStepDispatcher::new(&clock, slow_id, 2);
        let mut slow = job(slow_id, ScheduleSpec::duration("1h"), base);
        slow.grace_minutes = 1;
        let mut target = job(target_id, ScheduleSpec::duration("1h"), base - 58);
        target.grace_minutes = 1;
        if save_target_first {
            store.save_job(&target).expect("save target");
            store.save_job(&slow).expect("save slow");
        } else {
            store.save_job(&slow).expect("save slow");
            store.save_job(&target).expect("save target");
        }
        let scheduler = scheduler(store.clone(), dispatcher.clone(), clock.clone());
        let report = scheduler.tick(base).await.expect("tick");
        assert!(
            report.missed.is_empty(),
            "60s late must still start: {report:?}"
        );
        assert_eq!(dispatcher.seen(), vec![slow_id, target_id]);
        let target_exec: Vec<_> = store
            .list_executions()
            .expect("executions")
            .into_iter()
            .filter(|execution| execution.job_id == target_id)
            .collect();
        assert_eq!(target_exec[0].status, ExecutionStatus::Completed);
    }

    // 同样排在慢任务后面：B 扫描时晚 59s（未超 grace），A 跑 2s 后 B 晚 61s，只记一次 missed。
    let slow_id = "a-slow";
    let target_id = "b-target";
    for save_target_first in [false, true] {
        let store = Arc::new(MemoryCronStore::new());
        let clock = Arc::new(AtomicI64::new(base));
        let dispatcher = ClockStepDispatcher::new(&clock, slow_id, 2);
        let mut slow = job(slow_id, ScheduleSpec::duration("1h"), base);
        slow.grace_minutes = 1;
        let mut target = job(target_id, ScheduleSpec::duration("1h"), base - 59);
        target.grace_minutes = 1;
        if save_target_first {
            store.save_job(&target).expect("save target");
            store.save_job(&slow).expect("save slow");
        } else {
            store.save_job(&slow).expect("save slow");
            store.save_job(&target).expect("save target");
        }
        let scheduler = scheduler(store.clone(), dispatcher.clone(), clock.clone());
        let report = scheduler.tick(base).await.expect("tick");
        assert_eq!(report.dispatched, vec![slow_id.to_string()]);
        assert_eq!(report.missed, vec![target_id.to_string()]);
        assert_eq!(dispatcher.seen(), vec![slow_id.to_string()]);
        let error = missed_error(&store, target_id);
        assert!(error.contains("exceeded grace after queueing"), "{error}");
        assert!(error.contains("late by 61s"), "{error}");
    }

    // 交换顺序后先跑晚 59s 的目标：它排在慢任务前面，时钟还没被推进，正常启动。
    let store = Arc::new(MemoryCronStore::new());
    let clock = Arc::new(AtomicI64::new(base));
    let dispatcher = ClockStepDispatcher::new(&clock, "b-slow", 2);
    let mut target = job("a-target", ScheduleSpec::duration("1h"), base - 59);
    target.grace_minutes = 1;
    store.save_job(&target).expect("save target");
    let mut slow = job("b-slow", ScheduleSpec::duration("1h"), base);
    slow.grace_minutes = 1;
    store.save_job(&slow).expect("save slow");
    let first = scheduler(store, dispatcher.clone(), clock);
    let report = first.tick(base).await.expect("tick");
    assert!(report.missed.is_empty());
    assert_eq!(dispatcher.seen(), vec!["a-target", "b-slow"]);

    // 单独检查时晚 61s：扫描阶段即超 grace，不 dispatch。
    let store = Arc::new(MemoryCronStore::new());
    let clock = Arc::new(AtomicI64::new(base));
    let dispatcher = ClockStepDispatcher::new(&clock, "unused", 2);
    let mut only = job("only", ScheduleSpec::duration("1h"), base - 61);
    only.grace_minutes = 1;
    store.save_job(&only).expect("save");
    let scheduler = scheduler(store.clone(), dispatcher.clone(), clock);
    let report = scheduler.tick(base).await.expect("tick");
    assert_eq!(report.missed, vec!["only"]);
    assert!(report.dispatched.is_empty());
    assert!(dispatcher.seen().is_empty());
    let error = missed_error(&store, "only");
    assert!(error.contains("exceeded grace at scan"), "{error}");
    assert!(!error.contains("after queueing"), "{error}");
}

#[tokio::test]
async fn grace_zero_distinguishes_on_time_and_two_seconds_late() {
    let base = at("2026-11-07T10:00:00Z");
    for late in [0, 2] {
        let store = Arc::new(MemoryCronStore::new());
        let clock = Arc::new(AtomicI64::new(base));
        let dispatcher = ClockStepDispatcher::new(&clock, "unused", 0);
        let mut only = job("only", ScheduleSpec::duration("1h"), base - late);
        only.grace_minutes = 0;
        store.save_job(&only).expect("save");
        let scheduler = scheduler(store.clone(), dispatcher.clone(), clock);
        let report = scheduler.tick(base).await.expect("tick");
        if late == 0 {
            assert_eq!(report.dispatched, vec!["only"]);
            assert!(report.missed.is_empty());
        } else {
            assert_eq!(report.missed, vec!["only"]);
            assert!(report.dispatched.is_empty());
            assert!(missed_error(&store, "only").contains("exceeded grace at scan"));
        }
        assert_eq!(dispatcher.seen().len(), if late == 0 { 1 } else { 0 });
    }

    // 刚好到期排在慢任务 A 后面，A 运行让时钟前进 2 秒：B 晚 2s，按认领时刻记 missed。
    let store = Arc::new(MemoryCronStore::new());
    let clock = Arc::new(AtomicI64::new(base));
    let dispatcher = ClockStepDispatcher::new(&clock, "a-slow", 2);
    let mut slow = job("a-slow", ScheduleSpec::duration("1h"), base);
    slow.grace_minutes = 0;
    let mut queued = job("b-queued", ScheduleSpec::duration("1h"), base);
    queued.grace_minutes = 0;
    store.save_job(&slow).expect("save slow");
    store.save_job(&queued).expect("save queued");
    let scheduler = scheduler(store.clone(), dispatcher.clone(), clock);
    let report = scheduler.tick(base).await.expect("tick");
    assert_eq!(report.dispatched, vec!["a-slow"]);
    assert_eq!(report.missed, vec!["b-queued"]);
    assert_eq!(dispatcher.seen(), vec!["a-slow"]);
    let error = missed_error(&store, "b-queued");
    assert!(error.contains("exceeded grace after queueing"), "{error}");
}

#[tokio::test]
async fn started_job_finishes_past_grace_and_missed_slot_is_not_replayed_after_restart() {
    let base = at("2026-11-07T10:00:00Z");
    let store = Arc::new(MemoryCronStore::new());
    let clock = Arc::new(AtomicI64::new(base));
    // A 在宽限内启动，但运行了 120s 跨过自己的 60s 宽限线；B 排在后面被拖过 grace=0 截止线。
    // A 用 2h 周期，重启后 tick 落在 B 的下一槽位（+1h）时 A 不会再次到期。
    let dispatcher = ClockStepDispatcher::new(&clock, "a-runner", 120);
    let mut runner = job("a-runner", ScheduleSpec::duration("2h"), base);
    runner.grace_minutes = 1;
    let mut queued = job("b-queued", ScheduleSpec::duration("1h"), base);
    queued.grace_minutes = 0;
    store.save_job(&runner).expect("save runner");
    store.save_job(&queued).expect("save queued");
    let initial = scheduler(store.clone(), dispatcher.clone(), clock.clone());

    let report = initial.tick(base).await.expect("tick");
    assert_eq!(report.dispatched, vec!["a-runner"]);
    assert_eq!(report.missed, vec!["b-queued"]);
    let executions = store.list_executions().expect("executions");
    let runner_exec = executions
        .iter()
        .find(|execution| execution.job_id == "a-runner")
        .expect("runner execution");
    assert_eq!(runner_exec.status, ExecutionStatus::Completed);
    assert_eq!(runner_exec.started_at, Some(base));
    assert_eq!(runner_exec.finished_at, Some(base + 120));
    assert!(runner_exec.error.is_none());
    let missed_before_restart = missed_error(&store, "b-queued");
    assert!(
        missed_before_restart.contains("exceeded grace after queueing"),
        "{missed_before_restart}"
    );

    // B 被推进到下一槽位；模拟重启换新 scheduler 实例，时钟拨到 B 下一槽位：
    // 既不补发错过的旧槽位（旧槽位 missed 记录仍只有 1 条），也不跳过下一次正常任务。
    let next_slot = store
        .get_job("b-queued")
        .expect("get")
        .expect("job")
        .next_run_at
        .expect("next_run_at");
    assert_eq!(next_slot, base + 3_600);
    clock.store(next_slot, Ordering::SeqCst);
    let restarted_dispatcher = ClockStepDispatcher::new(&clock, "unused", 0);
    let restarted = scheduler(store.clone(), restarted_dispatcher.clone(), clock);
    let report = restarted.tick(next_slot).await.expect("tick after restart");
    assert_eq!(report.dispatched, vec!["b-queued"]);
    assert!(report.missed.is_empty());
    assert_eq!(restarted_dispatcher.seen(), vec!["b-queued"]);
    let queued_executions: Vec<_> = store
        .list_executions()
        .expect("executions")
        .into_iter()
        .filter(|execution| execution.job_id == "b-queued")
        .collect();
    assert_eq!(
        queued_executions.len(),
        2,
        "one missed slot plus one normal run"
    );
    let missed_runs: Vec<_> = queued_executions
        .iter()
        .filter(|execution| execution.status == ExecutionStatus::Missed)
        .collect();
    assert_eq!(missed_runs.len(), 1, "missed slot must not be replayed");
    assert_eq!(
        missed_runs[0].error.as_deref(),
        Some(missed_before_restart.as_str())
    );
    assert!(
        queued_executions
            .iter()
            .any(|execution| execution.status == ExecutionStatus::Completed),
        "next normal slot must still run"
    );
}

#[tokio::test]
async fn pending_recovery_also_rechecks_grace_before_claim() {
    let base = at("2026-11-07T10:00:00Z");
    let store = Arc::new(MemoryCronStore::new());
    let clock = Arc::new(AtomicI64::new(base));
    let dispatcher = ClockStepDispatcher::new(&clock, "a-slow", 2);
    store
        .save_job(&job("a-slow", ScheduleSpec::duration("1h"), base))
        .expect("save slow");

    let mut pending = job("b-pending", ScheduleSpec::duration("1h"), base + 3_600);
    pending.grace_minutes = 1;
    pending.pending_slot = Some(base - 59);
    pending.pending_owner = Some(ProcessFingerprint::for_pid(999_999_999));
    store.save_job(&pending).expect("save pending");

    let scheduler = scheduler(store.clone(), dispatcher.clone(), clock);
    let report = scheduler.tick(base).await.expect("tick");
    assert_eq!(report.dispatched, vec!["a-slow"]);
    assert_eq!(report.missed, vec!["b-pending"]);
    assert!(report.recovered.is_empty());
    assert_eq!(dispatcher.seen(), vec!["a-slow"]);
    assert!(missed_error(&store, "b-pending").contains("exceeded grace after queueing"));
}

/// 返回预设结果的 dispatcher，用来模拟脚本 skip / finish 和失败。
struct OutcomeDispatcher {
    result: Result<DispatchOutcome, String>,
    seen: Mutex<Vec<String>>,
}

impl OutcomeDispatcher {
    fn new(result: Result<DispatchOutcome, String>) -> Arc<Self> {
        Arc::new(Self {
            result,
            seen: Mutex::new(Vec::new()),
        })
    }

    fn seen(&self) -> Vec<String> {
        self.seen.lock().expect("seen").clone()
    }
}

#[async_trait]
impl JobDispatcher for OutcomeDispatcher {
    async fn dispatch(&self, request: DispatchRequest) -> Result<(), String> {
        self.dispatch_with_outcome(request).await.map(|_| ())
    }

    async fn dispatch_with_outcome(
        &self,
        request: DispatchRequest,
    ) -> Result<DispatchOutcome, String> {
        self.seen.lock().expect("seen").push(request.job.id);
        self.result.clone()
    }
}

/// 前若干次失败、之后成功的 dispatcher，用来验证成功会清零连续失败计数。
struct FlakyDispatcher {
    failures: usize,
    calls: Mutex<usize>,
}

#[async_trait]
impl JobDispatcher for FlakyDispatcher {
    async fn dispatch(&self, _request: DispatchRequest) -> Result<(), String> {
        let mut calls = self.calls.lock().expect("calls");
        *calls += 1;
        if *calls <= self.failures {
            Err("dispatch failed".to_string())
        } else {
            Ok(())
        }
    }
}

#[tokio::test]
async fn deadline_stops_enabled_job_and_notifies_once() {
    let base = at("2026-11-07T10:00:00Z");
    let store = Arc::new(MemoryCronStore::new());
    let dispatcher = Arc::new(RecordingDispatcher::default());
    let mut due = job("deadline", ScheduleSpec::duration("10m"), base);
    due.deadline = Some(base + 600);
    store.save_job(&due).expect("save");
    let clock = Arc::new(AtomicI64::new(base));
    let scheduler = scheduler(store.clone(), dispatcher.clone(), clock.clone());

    let report = scheduler.tick(base).await.expect("first tick");
    assert_eq!(report.dispatched, vec!["deadline"]);
    assert!(report.notices.is_empty());
    let stored = store.get_job("deadline").expect("get").expect("some");
    assert_eq!(stored.run_count, 1);
    assert_eq!(stored.status, CronJobStatus::Active);
    assert_eq!(stored.next_run_at, Some(base + 600));

    clock.store(base + 600, Ordering::SeqCst);
    let report = scheduler.tick(base + 600).await.expect("deadline tick");
    assert!(report.dispatched.is_empty());
    assert_eq!(report.notices.len(), 1);
    assert_eq!(report.notices[0].job_id, "deadline");
    assert_eq!(report.notices[0].reason, CronJobReason::DeadlineReached);
    assert!(report.notices[0].message.contains("截止时间"));
    let stored = store.get_job("deadline").expect("get").expect("some");
    assert!(!stored.enabled);
    assert_eq!(stored.status, CronJobStatus::Finished);
    assert_eq!(stored.status_reason, Some(CronJobReason::DeadlineReached));
    assert_eq!(stored.next_run_at, None);
    assert!(stored.stop_notified);
    assert_eq!(stored.run_count, 1);

    clock.store(base + 1_200, Ordering::SeqCst);
    let report = scheduler.tick(base + 1_200).await.expect("later tick");
    assert!(report.notices.is_empty());
    assert_eq!(dispatcher.seen.lock().expect("seen").len(), 1);
}

#[tokio::test]
async fn max_runs_stops_after_limit_and_notifies_once() {
    let base = at("2026-11-07T10:00:00Z");
    let store = Arc::new(MemoryCronStore::new());
    let dispatcher = Arc::new(RecordingDispatcher::default());
    let mut capped = job("max", ScheduleSpec::duration("10m"), base);
    capped.max_runs = Some(2);
    store.save_job(&capped).expect("save");
    let clock = Arc::new(AtomicI64::new(base));
    let scheduler = scheduler(store.clone(), dispatcher.clone(), clock.clone());

    let report = scheduler.tick(base).await.expect("first tick");
    assert_eq!(report.dispatched, vec!["max"]);
    assert!(report.notices.is_empty());
    let stored = store.get_job("max").expect("get").expect("some");
    assert_eq!(stored.run_count, 1);
    assert_eq!(stored.status, CronJobStatus::Active);

    clock.store(base + 600, Ordering::SeqCst);
    let report = scheduler.tick(base + 600).await.expect("second tick");
    assert_eq!(report.dispatched, vec!["max"]);
    assert_eq!(report.notices.len(), 1);
    assert_eq!(report.notices[0].reason, CronJobReason::MaxRunsReached);
    let stored = store.get_job("max").expect("get").expect("some");
    assert!(!stored.enabled);
    assert_eq!(stored.status, CronJobStatus::Finished);
    assert_eq!(stored.status_reason, Some(CronJobReason::MaxRunsReached));
    assert_eq!(stored.run_count, 2);
    assert_eq!(stored.next_run_at, None);
    assert!(stored.stop_notified);

    clock.store(base + 1_200, Ordering::SeqCst);
    let report = scheduler.tick(base + 1_200).await.expect("later tick");
    assert!(report.notices.is_empty());
    assert_eq!(dispatcher.seen.lock().expect("seen").len(), 2);
}

#[tokio::test]
async fn three_consecutive_failures_pause_and_notify_once() {
    let base = at("2026-11-07T10:00:00Z");
    let store = Arc::new(MemoryCronStore::new());
    let dispatcher = Arc::new(RecordingDispatcher {
        seen: Mutex::new(Vec::new()),
        fail: true,
    });
    store
        .save_job(&job("fails", ScheduleSpec::duration("10m"), base))
        .expect("save");
    let clock = Arc::new(AtomicI64::new(base));
    let scheduler = scheduler(store.clone(), dispatcher.clone(), clock.clone());

    for index in 0..2_i64 {
        let at_time = base + index * 600;
        clock.store(at_time, Ordering::SeqCst);
        let report = scheduler.tick(at_time).await.expect("failure tick");
        assert_eq!(report.failed, vec!["fails"]);
        assert!(report.notices.is_empty());
        let stored = store.get_job("fails").expect("get").expect("some");
        assert!(stored.enabled);
        assert_eq!(stored.status, CronJobStatus::Failed);
        assert_eq!(stored.status_reason, Some(CronJobReason::ScriptFailed));
        assert_eq!(stored.consecutive_failures, index as u32 + 1);
    }

    clock.store(base + 1_200, Ordering::SeqCst);
    let report = scheduler.tick(base + 1_200).await.expect("third tick");
    assert_eq!(report.failed, vec!["fails"]);
    assert_eq!(report.notices.len(), 1);
    assert_eq!(report.notices[0].job_id, "fails");
    assert_eq!(report.notices[0].reason, CronJobReason::ConsecutiveFailures);
    assert!(report.notices[0].message.contains("连续失败 3 次"));
    let stored = store.get_job("fails").expect("get").expect("some");
    assert!(!stored.enabled);
    assert_eq!(stored.status, CronJobStatus::Paused);
    assert_eq!(
        stored.status_reason,
        Some(CronJobReason::ConsecutiveFailures)
    );
    assert_eq!(stored.consecutive_failures, 3);
    assert_eq!(stored.last_error.as_deref(), Some("dispatch failed"));
    assert_eq!(stored.run_count, 3);
    assert_eq!(stored.next_run_at, None);
    assert!(stored.stop_notified);

    clock.store(base + 1_800, Ordering::SeqCst);
    let report = scheduler.tick(base + 1_800).await.expect("later tick");
    assert!(report.notices.is_empty());
    assert!(report.failed.is_empty());
    assert_eq!(dispatcher.seen.lock().expect("seen").len(), 3);
    let executions = store.list_executions().expect("executions");
    assert_eq!(executions.len(), 3);
    assert!(
        executions
            .iter()
            .all(|execution| execution.status == ExecutionStatus::Failed)
    );
}

#[tokio::test]
async fn success_resets_consecutive_failures() {
    let base = at("2026-11-07T10:00:00Z");
    let store = Arc::new(MemoryCronStore::new());
    let dispatcher = Arc::new(FlakyDispatcher {
        failures: 2,
        calls: Mutex::new(0),
    });
    store
        .save_job(&job("flaky", ScheduleSpec::duration("1h"), base))
        .expect("save");
    let clock = Arc::new(AtomicI64::new(base));
    let scheduler = scheduler(store.clone(), dispatcher, clock.clone());

    for index in 0..3_i64 {
        let at_time = base + index * 3_600;
        clock.store(at_time, Ordering::SeqCst);
        let report = scheduler.tick(at_time).await.expect("tick");
        assert!(report.notices.is_empty());
    }
    let stored = store.get_job("flaky").expect("get").expect("some");
    assert_eq!(stored.consecutive_failures, 0);
    assert_eq!(stored.last_error, None);
    assert_eq!(stored.status, CronJobStatus::Active);
    assert_eq!(stored.status_reason, None);
    assert!(stored.enabled);
    assert_eq!(stored.run_count, 3);
}

#[tokio::test]
async fn skipped_outcome_records_no_change_with_default_reason() {
    let base = at("2026-11-07T10:00:00Z");
    let store = Arc::new(MemoryCronStore::new());
    let dispatcher = OutcomeDispatcher::new(Ok(DispatchOutcome {
        skipped: true,
        finish: false,
        reason: None,
    }));
    store
        .save_job(&job("skip", ScheduleSpec::duration("1h"), base))
        .expect("save");
    let scheduler = fixed_scheduler(store.clone(), dispatcher.clone(), base);

    let report = scheduler.tick(base).await.expect("tick");
    assert_eq!(report.dispatched, vec!["skip"]);
    assert!(report.failed.is_empty());
    assert!(report.notices.is_empty());
    let executions = store.list_executions().expect("executions");
    assert_eq!(executions.len(), 1);
    assert_eq!(executions[0].status, ExecutionStatus::Completed);
    assert_eq!(
        executions[0].outcome,
        Some(ExecutionOutcome::SkippedNoChange)
    );
    assert_eq!(executions[0].reason.as_deref(), Some("已检查，无变化"));
    let stored = store.get_job("skip").expect("get").expect("some");
    assert_eq!(stored.run_count, 1);
    assert_eq!(stored.status, CronJobStatus::Active);
    assert_eq!(dispatcher.seen(), vec!["skip"]);
}

#[tokio::test]
async fn finish_outcome_stops_job_and_notifies_once() {
    let base = at("2026-11-07T10:00:00Z");
    let store = Arc::new(MemoryCronStore::new());
    let dispatcher = OutcomeDispatcher::new(Ok(DispatchOutcome {
        skipped: false,
        finish: true,
        reason: Some("完成".to_string()),
    }));
    store
        .save_job(&job("finish", ScheduleSpec::duration("1h"), base))
        .expect("save");
    let scheduler = fixed_scheduler(store.clone(), dispatcher.clone(), base);

    let report = scheduler.tick(base).await.expect("tick");
    assert_eq!(report.dispatched, vec!["finish"]);
    assert_eq!(report.notices.len(), 1);
    assert_eq!(report.notices[0].reason, CronJobReason::ScriptFinished);
    assert!(report.notices[0].message.contains("finish"));
    let stored = store.get_job("finish").expect("get").expect("some");
    assert!(!stored.enabled);
    assert_eq!(stored.status, CronJobStatus::Finished);
    assert_eq!(stored.status_reason, Some(CronJobReason::ScriptFinished));
    assert_eq!(stored.next_run_at, None);
    assert_eq!(stored.run_count, 1);
    assert!(stored.stop_notified);
    let executions = store.list_executions().expect("executions");
    assert_eq!(executions.len(), 1);
    assert_eq!(executions[0].status, ExecutionStatus::Completed);
    assert_eq!(executions[0].outcome, Some(ExecutionOutcome::ModelTurn));
    assert_eq!(executions[0].reason.as_deref(), Some("完成"));

    let report = scheduler.tick(base + 3_600).await.expect("later tick");
    assert!(report.notices.is_empty());
    assert!(report.dispatched.is_empty());
    assert_eq!(dispatcher.seen(), vec!["finish"]);
}

#[tokio::test]
async fn legacy_disabled_job_is_classified_as_paused_without_notice() {
    let base = at("2026-11-07T10:00:00Z");
    let store = Arc::new(MemoryCronStore::new());
    let dispatcher = Arc::new(RecordingDispatcher::default());
    let mut legacy = job("legacy", ScheduleSpec::duration("1h"), base + 3_600);
    legacy.enabled = false;
    store.save_job(&legacy).expect("save");
    let scheduler = fixed_scheduler(store.clone(), dispatcher.clone(), base);

    let report = scheduler.tick(base).await.expect("tick");
    assert_eq!(report.skipped, vec!["legacy"]);
    assert!(report.notices.is_empty());
    let stored = store.get_job("legacy").expect("get").expect("some");
    assert_eq!(stored.status, CronJobStatus::Paused);
    assert_eq!(stored.status_reason, Some(CronJobReason::UserPaused));
    assert!(stored.stop_notified);
    assert_eq!(dispatcher.seen.lock().expect("seen").len(), 0);
}

#[tokio::test]
async fn legacy_invalid_one_shot_is_skipped_without_blocking_other_jobs() {
    let base = at("2026-11-07T10:00:00Z");
    let store = Arc::new(MemoryCronStore::new());
    let dispatcher = Arc::new(RecordingDispatcher::default());
    let invalid = job(
        "bad-at",
        ScheduleSpec::at("2026-11-07T09:30:00.garbageZ"),
        base,
    );
    store.insert_legacy_job(&invalid);
    store
        .save_job(&job("good", ScheduleSpec::duration("1h"), base))
        .expect("save valid job");
    let scheduler = fixed_scheduler(store, dispatcher.clone(), base);

    let report = scheduler.tick(base).await.expect("tick continues");
    assert_eq!(report.dispatched, vec!["good"]);
    assert_eq!(report.skipped.len(), 1);
    assert!(report.skipped[0].contains("bad-at"));
    assert!(report.skipped[0].contains("invalid fractional seconds"));
    assert_eq!(dispatcher.seen.lock().expect("seen").len(), 1);
}

#[tokio::test]
async fn legacy_job_json_without_new_fields_loads_and_runs() {
    let base = at("2026-11-07T10:00:00Z");
    let temp = tempfile::tempdir().expect("tempdir");
    let store = Arc::new(FileCronStore::new(temp.path()).expect("store"));
    let legacy = format!(
        r#"{{"id":"legacy","prompt":"check legacy","schedule":{{"duration":"10m"}},"enabled":true,"timezone":"UTC","graceMinutes":0,"nextRunAt":{base},"createdAt":{base},"version":0}}"#
    );
    std::fs::write(temp.path().join("jobs").join("legacy.json"), legacy).expect("write legacy");

    let loaded = store.get_job("legacy").expect("get").expect("some");
    assert_eq!(loaded.deadline, None);
    assert_eq!(loaded.max_runs, None);
    assert_eq!(loaded.run_count, 0);
    assert_eq!(loaded.consecutive_failures, 0);
    assert_eq!(loaded.status, CronJobStatus::Active);
    assert_eq!(loaded.status_reason, None);
    assert!(!loaded.stop_notified);

    let dispatcher = Arc::new(RecordingDispatcher::default());
    let clock = Arc::new(AtomicI64::new(base));
    let clock_handle = clock.clone();
    let scheduler = CronScheduler::new(
        store.clone(),
        ProcessFingerprint::current(),
        CronConfig::default(),
        dispatcher.clone(),
    )
    .with_clock(move || clock_handle.load(Ordering::SeqCst));
    let report = scheduler.tick(base).await.expect("tick");
    assert_eq!(report.dispatched, vec!["legacy"]);
    assert!(report.notices.is_empty());

    let stored = store.get_job("legacy").expect("get").expect("some");
    assert!(stored.enabled);
    assert_eq!(stored.status, CronJobStatus::Active);
    assert_eq!(stored.run_count, 1);
    assert_eq!(stored.consecutive_failures, 0);
    assert!(!stored.stop_notified);
    assert_eq!(stored.next_run_at, Some(base + 600));
    let executions = store.list_executions().expect("executions");
    assert_eq!(executions.len(), 1);
    assert_eq!(executions[0].status, ExecutionStatus::Completed);
    assert_eq!(executions[0].outcome, Some(ExecutionOutcome::ModelTurn));
    assert_eq!(executions[0].reason, None);
    assert_eq!(dispatcher.seen.lock().expect("seen").len(), 1);
}

struct InterleavingDispatcher {
    other: Arc<FileCronStore>,
    operation: u8,
    fail: bool,
    now: i64,
}

#[async_trait]
impl JobDispatcher for InterleavingDispatcher {
    async fn dispatch(&self, request: DispatchRequest) -> Result<(), String> {
        let scheduler = CronScheduler::new(
            self.other.clone(),
            ProcessFingerprint::current(),
            CronConfig::default(),
            Arc::new(RecordingDispatcher::default()),
        );
        if self.operation == 3 {
            self.other
                .update_execution(&request.execution_id, |execution| {
                    execution.owner = ProcessFingerprint::for_pid(999_999_999);
                    Some(())
                })
                .expect("replace owner");
        } else if self.operation == 2 {
            scheduler
                .cancel_execution(&request.execution_id, self.now)
                .expect("cancel");
        } else {
            scheduler
                .claim_delivery(&request.execution_id, "first")
                .expect("claim");
            if self.operation == 1 {
                scheduler
                    .mark_delivered(&request.execution_id, "first", self.now)
                    .expect("delivered");
            }
        }
        if self.fail {
            Err("failed".to_string())
        } else {
            Ok(())
        }
    }
}

#[tokio::test]
async fn dispatch_completion_preserves_concurrent_delivery_and_cancellation() {
    for operation in 0..4 {
        for fail in [false, true] {
            let dir = tempfile::tempdir().expect("tempdir");
            let store = Arc::new(FileCronStore::new(dir.path()).expect("store"));
            let other = Arc::new(FileCronStore::new(dir.path()).expect("other"));
            let now = at("2026-11-07T10:00:00Z");
            store
                .save_job(&job("race", ScheduleSpec::duration("1h"), now))
                .expect("save");
            let dispatcher = Arc::new(InterleavingDispatcher {
                other,
                operation,
                fail,
                now,
            });
            let scheduler = CronScheduler::new(
                store,
                ProcessFingerprint::current(),
                CronConfig::default(),
                dispatcher,
            )
            .with_clock(move || now);
            scheduler.tick(now).await.expect("tick");
            let reopened = FileCronStore::new(dir.path()).expect("reopen");
            let execution = reopened
                .list_executions()
                .expect("executions")
                .pop()
                .expect("execution");
            if operation >= 2 {
                assert_eq!(
                    execution.status,
                    if operation == 2 {
                        ExecutionStatus::Cancelled
                    } else {
                        ExecutionStatus::Running
                    }
                );
                let job = reopened.get_job("race").expect("job").expect("exists");
                assert_eq!(job.run_count, 0);
                assert!(job.pending_slot.is_some());
            } else {
                let delivery = execution.delivery.expect("delivery retained");
                assert_eq!(delivery.claim_token, "first");
                assert_eq!(
                    delivery.delivered_at,
                    if operation == 1 { Some(now) } else { None }
                );
                assert!(
                    reopened
                        .claim_delivery(&execution.id, "second", now)
                        .expect("claim")
                        .is_none()
                );
                assert_eq!(
                    execution.status,
                    if fail {
                        ExecutionStatus::Failed
                    } else {
                        ExecutionStatus::Completed
                    }
                );
            }
        }
    }
}

struct CancelBeforeStartStore {
    inner: FileCronStore,
    other: FileCronStore,
    now: i64,
    supports_updates: bool,
    reject_job_cas: bool,
    fail_missed_once: AtomicBool,
    race_release_once: AtomicBool,
    reject_owner_release: bool,
    edit_before_start_once: AtomicBool,
    cancel_before_start: bool,
    fail_start_after_insert_once: AtomicBool,
}

impl CronStore for CancelBeforeStartStore {
    fn list_jobs(&self) -> Result<Vec<CronJob>, CronStoreError> {
        self.inner.list_jobs()
    }
    fn get_job(&self, id: &str) -> Result<Option<CronJob>, CronStoreError> {
        self.inner.get_job(id)
    }
    fn save_job(&self, job: &CronJob) -> Result<(), CronStoreError> {
        self.inner.save_job(job)
    }
    fn compare_and_swap_job(&self, expected: u64, job: &CronJob) -> Result<bool, CronStoreError> {
        if self.reject_owner_release && job.pending_slot.is_some() && job.pending_owner.is_none() {
            return Ok(false);
        }
        if job.pending_slot.is_some()
            && job.pending_owner.is_none()
            && self.race_release_once.swap(false, Ordering::SeqCst)
        {
            let mut current = self.other.get_job(&job.id)?.expect("job");
            current.prompt = "concurrent edit".to_string();
            assert!(self.other.compare_and_swap_job(current.version, &current)?);
            return Ok(false);
        }
        if self.reject_job_cas {
            Ok(false)
        } else {
            self.inner.compare_and_swap_job(expected, job)
        }
    }
    fn supports_fenced_execution_start(&self) -> bool {
        self.supports_updates
    }
    fn start_execution_if_current(
        &self,
        job: &CronJob,
        execution: &CronExecution,
    ) -> Result<bool, CronStoreError> {
        if execution.status == ExecutionStatus::Missed
            && self.fail_missed_once.swap(false, Ordering::SeqCst)
        {
            self.race_release_once.store(true, Ordering::SeqCst);
            return Err(CronStoreError::Io {
                path: std::path::PathBuf::from("injected failure"),
                source: std::io::Error::other("injected failure"),
            });
        }
        if execution.status == ExecutionStatus::Claimed
            && self.edit_before_start_once.swap(false, Ordering::SeqCst)
        {
            let mut current = self.other.get_job(&job.id)?.expect("job");
            current.prompt = "concurrent edit".to_string();
            assert!(self.other.compare_and_swap_job(current.version, &current)?);
        }
        let created = self.inner.start_execution_if_current(job, execution)?;
        if created
            && execution.status == ExecutionStatus::Claimed
            && self
                .fail_start_after_insert_once
                .swap(false, Ordering::SeqCst)
        {
            return Err(CronStoreError::Io {
                path: std::path::PathBuf::from("injected start error"),
                source: std::io::Error::other("injected failure after insert"),
            });
        }
        if created && execution.status == ExecutionStatus::Claimed && self.cancel_before_start {
            let scheduler = CronScheduler::new(
                Arc::new(FileCronStore::new(self.other.root())?),
                ProcessFingerprint::current(),
                CronConfig::default(),
                Arc::new(RecordingDispatcher::default()),
            );
            scheduler
                .cancel_execution(&execution.id, self.now)
                .expect("cancel before start");
        }
        Ok(created)
    }
    fn save_execution(&self, execution: &CronExecution) -> Result<(), CronStoreError> {
        self.inner.save_execution(execution)
    }
    fn supports_atomic_execution_updates(&self) -> bool {
        self.supports_updates
    }

    fn update_execution<R, F>(&self, id: &str, update: F) -> Result<Option<R>, CronStoreError>
    where
        F: FnOnce(&mut CronExecution) -> Option<R>,
    {
        self.inner.update_execution(id, update)
    }
    fn get_execution(&self, id: &str) -> Result<Option<CronExecution>, CronStoreError> {
        self.inner.get_execution(id)
    }
    fn list_executions(&self) -> Result<Vec<CronExecution>, CronStoreError> {
        self.inner.list_executions()
    }
    fn claim_delivery(
        &self,
        id: &str,
        token: &str,
        now: i64,
    ) -> Result<Option<DeliveryRecord>, CronStoreError> {
        self.inner.claim_delivery(id, token, now)
    }
}

#[tokio::test]
async fn cancellation_between_claim_and_start_prevents_dispatch_and_recovers_pending() {
    let dir = tempfile::tempdir().expect("tempdir");
    let now = at("2026-11-07T10:00:00Z");
    let store = Arc::new(CancelBeforeStartStore {
        inner: FileCronStore::new(dir.path()).expect("store"),
        other: FileCronStore::new(dir.path()).expect("other"),
        now,
        supports_updates: true,
        reject_job_cas: false,
        fail_missed_once: AtomicBool::new(false),
        race_release_once: AtomicBool::new(false),
        reject_owner_release: false,
        edit_before_start_once: AtomicBool::new(false),
        cancel_before_start: true,
        fail_start_after_insert_once: AtomicBool::new(false),
    });
    store
        .save_job(&job("race", ScheduleSpec::duration("1h"), now))
        .expect("save");
    let dispatcher = Arc::new(RecordingDispatcher::default());
    let scheduler = CronScheduler::new(
        store.clone(),
        ProcessFingerprint::current(),
        CronConfig::default(),
        dispatcher.clone(),
    )
    .with_clock(move || now);
    scheduler.tick(now).await.expect("tick");
    assert!(dispatcher.seen.lock().expect("seen").is_empty());
    assert_eq!(
        store.list_executions().expect("executions")[0].status,
        ExecutionStatus::Cancelled
    );
    scheduler.tick(now).await.expect("recover");
    assert!(
        store
            .get_job("race")
            .expect("job")
            .expect("exists")
            .pending_slot
            .is_none()
    );
    assert!(dispatcher.seen.lock().expect("seen").is_empty());
}

#[tokio::test]
async fn unsupported_store_fails_before_persisting_a_claim() {
    let dir = tempfile::tempdir().expect("tempdir");
    let now = at("2026-11-07T10:00:00Z");
    let store = Arc::new(CancelBeforeStartStore {
        inner: FileCronStore::new(dir.path()).expect("store"),
        other: FileCronStore::new(dir.path()).expect("other"),
        now,
        supports_updates: false,
        reject_job_cas: false,
        fail_missed_once: AtomicBool::new(false),
        race_release_once: AtomicBool::new(false),
        reject_owner_release: false,
        edit_before_start_once: AtomicBool::new(false),
        cancel_before_start: true,
        fail_start_after_insert_once: AtomicBool::new(false),
    });
    store
        .save_job(&job("race", ScheduleSpec::duration("1h"), now))
        .expect("save");
    let dispatcher = Arc::new(RecordingDispatcher::default());
    let scheduler = CronScheduler::new(
        store.clone(),
        ProcessFingerprint::current(),
        CronConfig::default(),
        dispatcher.clone(),
    );
    assert!(scheduler.tick(now).await.is_err());
    assert!(store.list_executions().expect("executions").is_empty());
    assert!(
        store
            .get_job("race")
            .expect("job")
            .expect("exists")
            .pending_slot
            .is_none()
    );
    assert!(dispatcher.seen.lock().expect("seen").is_empty());
}

#[tokio::test]
async fn delivery_can_be_confirmed_after_dispatch_completion() {
    for fail in [false, true] {
        let dir = tempfile::tempdir().expect("tempdir");
        let now = at("2026-11-07T10:00:00Z");
        let store = Arc::new(FileCronStore::new(dir.path()).expect("store"));
        store
            .save_job(&job("race", ScheduleSpec::duration("1h"), now))
            .expect("save");
        let dispatcher = Arc::new(RecordingDispatcher {
            fail,
            ..RecordingDispatcher::default()
        });
        let scheduler = CronScheduler::new(
            store,
            ProcessFingerprint::current(),
            CronConfig::default(),
            dispatcher,
        )
        .with_clock(move || now);
        scheduler.tick(now).await.expect("tick");
        let reopened = Arc::new(FileCronStore::new(dir.path()).expect("reopen"));
        let execution = reopened
            .list_executions()
            .expect("executions")
            .pop()
            .expect("execution");
        let observer = CronScheduler::new(
            reopened.clone(),
            ProcessFingerprint::current(),
            CronConfig::default(),
            Arc::new(RecordingDispatcher::default()),
        );
        observer
            .claim_delivery(&execution.id, "first")
            .expect("claim");
        observer
            .mark_delivered(&execution.id, "first", now)
            .expect("delivered");
        let reopened = FileCronStore::new(dir.path()).expect("reopen");
        let delivery = reopened
            .get_execution(&execution.id)
            .expect("execution")
            .expect("exists")
            .delivery
            .expect("delivery");
        assert_eq!(delivery.delivered_at, Some(now));
        assert!(
            reopened
                .claim_delivery(&execution.id, "second", now)
                .expect("claim")
                .is_none()
        );
    }
}

#[tokio::test]
async fn missed_slot_does_not_write_execution_if_job_cas_loses() {
    let dir = tempfile::tempdir().expect("tempdir");
    let now = at("2026-11-07T10:00:00Z");
    let store = Arc::new(CancelBeforeStartStore {
        inner: FileCronStore::new(dir.path()).expect("store"),
        other: FileCronStore::new(dir.path()).expect("other"),
        now,
        supports_updates: true,
        reject_job_cas: true,
        fail_missed_once: AtomicBool::new(false),
        race_release_once: AtomicBool::new(false),
        reject_owner_release: false,
        edit_before_start_once: AtomicBool::new(false),
        cancel_before_start: true,
        fail_start_after_insert_once: AtomicBool::new(false),
    });
    store
        .save_job(&job("race", ScheduleSpec::duration("1h"), now - 1000))
        .expect("save");
    let dispatcher = Arc::new(RecordingDispatcher::default());
    let scheduler = CronScheduler::new(
        store.clone(),
        ProcessFingerprint::current(),
        CronConfig::default(),
        dispatcher,
    );
    let report = scheduler.tick(now).await.expect("tick");
    assert!(report.missed.is_empty());
    assert!(store.list_executions().expect("executions").is_empty());
    assert!(
        store
            .get_job("race")
            .expect("job")
            .expect("exists")
            .pending_slot
            .is_none()
    );
}

#[tokio::test]
async fn new_schedule_saved_before_due_runs_on_first_due_tick_after_reopen() {
    for offset in [0, 20] {
        let dir = tempfile::tempdir().expect("tempdir");
        let saved_at = at("2026-11-09T08:59:50Z");
        let due = at("2026-11-09T09:00:00Z");
        let store = FileCronStore::new(dir.path()).expect("store");
        let mut created = CronJob::new("daily", "prompt", ScheduleSpec::cron("0 9 * * 1-5"));
        created.grace_minutes = 1;
        store.save_job_at(&created, saved_at).expect("save");
        drop(store);
        let store = Arc::new(FileCronStore::new(dir.path()).expect("reopen"));
        assert_eq!(
            store
                .get_job("daily")
                .expect("get")
                .expect("job")
                .next_run_at,
            Some(due)
        );
        let dispatcher = Arc::new(RecordingDispatcher::default());
        let now = due + offset;
        let scheduler = CronScheduler::new(
            store.clone(),
            ProcessFingerprint::current(),
            CronConfig::default(),
            dispatcher.clone(),
        )
        .with_clock(move || now);
        assert_eq!(
            scheduler.tick(now).await.expect("tick").dispatched,
            vec!["daily"]
        );
        scheduler.tick(now).await.expect("repeat");
        assert_eq!(dispatcher.seen.lock().expect("seen").len(), 1);
        assert_eq!(
            FileCronStore::new(dir.path())
                .expect("reopen")
                .list_executions()
                .expect("executions")
                .len(),
            1
        );
    }
}

#[tokio::test]
async fn missed_reservation_recovers_after_owner_death_without_replaying() {
    let now = at("2026-11-07T10:00:00Z");
    let store = Arc::new(MemoryCronStore::new());
    let mut pending = job("reserved", ScheduleSpec::duration("1h"), now - 1000);
    pending.pending_slot = pending.next_run_at;
    pending.pending_owner = Some(ProcessFingerprint::for_pid(999_999_999));
    store.save_job(&pending).expect("save");
    let dispatcher = Arc::new(RecordingDispatcher::default());
    let scheduler = fixed_scheduler(store.clone(), dispatcher.clone(), now);
    assert_eq!(
        scheduler.tick(now).await.expect("recover").missed,
        vec!["reserved"]
    );
    assert!(
        store
            .get_job("reserved")
            .expect("get")
            .expect("job")
            .pending_slot
            .is_none()
    );
    assert_eq!(
        store.list_executions().expect("executions")[0].status,
        ExecutionStatus::Missed
    );
    scheduler.tick(now).await.expect("repeat");
    assert_eq!(store.list_executions().expect("executions").len(), 1);
    assert!(dispatcher.seen.lock().expect("seen").is_empty());
}

#[tokio::test]
async fn active_owner_reservation_is_not_marked_missed_by_another_scan() {
    let now = at("2026-11-07T10:00:00Z");
    let store = Arc::new(MemoryCronStore::new());
    let mut pending = job("reserved", ScheduleSpec::duration("1h"), now - 1000);
    pending.pending_slot = pending.next_run_at;
    pending.pending_owner = Some(ProcessFingerprint::current());
    store.save_job(&pending).expect("save");
    let scheduler = fixed_scheduler(store.clone(), Arc::new(RecordingDispatcher::default()), now);
    let report = scheduler.tick(now).await.expect("scan");
    assert!(report.missed.is_empty());
    assert!(store.list_executions().expect("executions").is_empty());
    assert!(
        store
            .get_job("reserved")
            .expect("get")
            .expect("job")
            .pending_slot
            .is_some()
    );
}

#[tokio::test]
async fn new_one_shot_is_handled_on_first_tick_and_old_unproven_slot_is_not_replayed() {
    let dir = tempfile::tempdir().expect("tempdir");
    let saved_at = at("2026-11-07T08:59:50Z");
    let due = at("2026-11-07T09:00:00Z");
    let store = FileCronStore::new(dir.path()).expect("store");
    let mut created = CronJob::new(
        "new-once",
        "prompt",
        ScheduleSpec::at("2026-11-07T09:00:00Z"),
    );
    created.grace_minutes = 1;
    store.save_job_at(&created, saved_at).expect("save");
    drop(store);
    let store = Arc::new(FileCronStore::new(dir.path()).expect("reopen"));
    let dispatcher = Arc::new(RecordingDispatcher::default());
    let scheduler = CronScheduler::new(
        store.clone(),
        ProcessFingerprint::current(),
        CronConfig::default(),
        dispatcher.clone(),
    )
    .with_clock(move || due);
    assert_eq!(
        scheduler.tick(due).await.expect("tick").dispatched,
        vec!["new-once"]
    );
    assert_eq!(dispatcher.seen.lock().expect("seen").len(), 1);

    let mut old = CronJob::new(
        "old-once",
        "prompt",
        ScheduleSpec::at("2026-11-07T09:00:00Z"),
    );
    old.grace_minutes = 1;
    kiana_core::storage::record_store::JsonRecordStore::new(dir.path())
        .expect("records")
        .put("jobs", &old.id, &old)
        .expect("insert legacy");
    scheduler.tick(due + 20).await.expect("legacy scan");
    assert_eq!(dispatcher.seen.lock().expect("seen").len(), 1);
    assert!(
        store
            .list_executions()
            .expect("executions")
            .iter()
            .all(|e| e.job_id != "old-once")
    );
}

#[tokio::test]
async fn failed_missed_write_releases_owner_after_a_concurrent_job_update() {
    let dir = tempfile::tempdir().expect("tempdir");
    let now = at("2026-11-07T10:00:00Z");
    let store = Arc::new(CancelBeforeStartStore {
        inner: FileCronStore::new(dir.path()).expect("store"),
        other: FileCronStore::new(dir.path()).expect("other"),
        now,
        supports_updates: true,
        reject_job_cas: false,
        fail_missed_once: AtomicBool::new(true),
        race_release_once: AtomicBool::new(false),
        reject_owner_release: false,
        edit_before_start_once: AtomicBool::new(false),
        cancel_before_start: true,
        fail_start_after_insert_once: AtomicBool::new(false),
    });
    store
        .save_job(&job("race", ScheduleSpec::duration("1h"), now - 1000))
        .expect("save");
    let scheduler = CronScheduler::new(
        store.clone(),
        ProcessFingerprint::current(),
        CronConfig::default(),
        Arc::new(RecordingDispatcher::default()),
    )
    .with_clock(move || now);
    assert!(scheduler.tick(now).await.is_err());
    let pending = store.get_job("race").expect("get").expect("job");
    assert_eq!(pending.prompt, "concurrent edit");
    assert!(pending.pending_slot.is_some());
    assert!(pending.pending_owner.is_none());
    assert_eq!(
        scheduler.tick(now).await.expect("recover").missed,
        vec!["race"]
    );
    assert_eq!(store.list_executions().expect("executions").len(), 1);
}

#[tokio::test]
async fn missed_write_failure_reports_bounded_release_conflicts() {
    let dir = tempfile::tempdir().expect("tempdir");
    let now = at("2026-11-07T10:00:00Z");
    let store = Arc::new(CancelBeforeStartStore {
        inner: FileCronStore::new(dir.path()).expect("store"),
        other: FileCronStore::new(dir.path()).expect("other"),
        now,
        supports_updates: true,
        reject_job_cas: false,
        fail_missed_once: AtomicBool::new(true),
        race_release_once: AtomicBool::new(false),
        reject_owner_release: true,
        edit_before_start_once: AtomicBool::new(false),
        cancel_before_start: true,
        fail_start_after_insert_once: AtomicBool::new(false),
    });
    store
        .save_job(&job("race", ScheduleSpec::duration("1h"), now - 1000))
        .expect("save");
    let scheduler = CronScheduler::new(
        store.clone(),
        ProcessFingerprint::current(),
        CronConfig::default(),
        Arc::new(RecordingDispatcher::default()),
    )
    .with_clock(move || now);
    let error = scheduler.tick(now).await.expect_err("bounded failure");
    assert!(
        error
            .to_string()
            .contains("could not be released after 16 conflicts")
    );
    assert!(
        store
            .get_job("race")
            .expect("get")
            .expect("job")
            .pending_owner
            .is_some()
    );
    assert!(store.list_executions().expect("executions").is_empty());
}

#[tokio::test]
async fn reenable_clears_old_pending_and_fences_old_owner_without_losing_running_execution() {
    let dir = tempfile::tempdir().expect("tempdir");
    let now = at("2026-11-09T09:00:10Z");
    let slot = now - 20;
    let store = Arc::new(FileCronStore::new(dir.path()).expect("store"));
    let owner = ProcessFingerprint::current();
    let mut pending = job("paused", ScheduleSpec::duration("1h"), slot);
    pending.pending_slot = Some(slot);
    pending.pending_owner = Some(owner.clone());
    store.save_job_at(&pending, now - 30).expect("save");
    let old_snapshot = store.get_job("paused").expect("get").expect("job");
    let execution = CronExecution::claimed(
        "already-running",
        &old_snapshot,
        slot,
        owner.clone(),
        now - 20,
    );
    assert!(
        store
            .start_execution_if_current(&old_snapshot, &execution)
            .expect("start")
    );
    let mut disabled = old_snapshot.clone();
    disabled.enabled = false;
    assert!(
        store
            .compare_and_swap_job_at(disabled.version, &disabled, now - 10)
            .expect("disable")
    );
    let mut enabled = store.get_job("paused").expect("get").expect("job");
    enabled.enabled = true;
    assert!(
        store
            .compare_and_swap_job_at(enabled.version, &enabled, now)
            .expect("enable")
    );
    let enabled = store.get_job("paused").expect("get").expect("job");
    assert!(enabled.pending_slot.is_none());
    assert!(enabled.pending_owner.is_none());
    assert_eq!(enabled.next_run_at, Some(now + 3600));
    let stale = CronExecution::claimed("stale", &old_snapshot, slot, owner, now);
    assert!(
        !store
            .start_execution_if_current(&old_snapshot, &stale)
            .expect("fence")
    );
    let dispatcher = Arc::new(RecordingDispatcher::default());
    let scheduler = CronScheduler::new(
        store.clone(),
        ProcessFingerprint::current(),
        CronConfig::default(),
        dispatcher.clone(),
    )
    .with_clock(move || now);
    scheduler.tick(now + 3600).await.expect("tick");
    assert!(dispatcher.seen.lock().expect("seen").is_empty());
    assert_eq!(
        store.list_executions().expect("executions"),
        vec![execution]
    );
}

#[tokio::test]
async fn new_one_shot_first_tick_respects_zero_grace_and_expired_grace() {
    for (grace, offset, should_dispatch) in [(0, 0, true), (1, 70, false)] {
        let dir = tempfile::tempdir().expect("tempdir");
        let due = at("2026-11-07T09:00:00Z");
        let store = FileCronStore::new(dir.path()).expect("store");
        let mut created = CronJob::new("once", "prompt", ScheduleSpec::at("2026-11-07T09:00:00Z"));
        created.grace_minutes = grace;
        store.save_job_at(&created, due - 10).expect("save");
        let store = Arc::new(FileCronStore::new(dir.path()).expect("reopen"));
        let dispatcher = Arc::new(RecordingDispatcher::default());
        let now = due + offset;
        let scheduler = CronScheduler::new(
            store.clone(),
            ProcessFingerprint::current(),
            CronConfig::default(),
            dispatcher.clone(),
        )
        .with_clock(move || now);
        let report = scheduler.tick(now).await.expect("tick");
        assert_eq!(report.dispatched.len(), usize::from(should_dispatch));
        assert_eq!(report.missed.len(), usize::from(!should_dispatch));
        assert_eq!(store.list_executions().expect("executions").len(), 1);
        scheduler.tick(now).await.expect("repeat");
        assert_eq!(store.list_executions().expect("executions").len(), 1);
    }
}

#[tokio::test]
async fn fenced_start_conflict_releases_pending_and_recovers_after_concurrent_edit() {
    let dir = tempfile::tempdir().expect("tempdir");
    let now = at("2026-11-07T10:00:00Z");
    let store = Arc::new(CancelBeforeStartStore {
        inner: FileCronStore::new(dir.path()).expect("store"),
        other: FileCronStore::new(dir.path()).expect("other"),
        now,
        supports_updates: true,
        reject_job_cas: false,
        fail_missed_once: AtomicBool::new(false),
        race_release_once: AtomicBool::new(false),
        reject_owner_release: false,
        edit_before_start_once: AtomicBool::new(true),
        cancel_before_start: false,
        fail_start_after_insert_once: AtomicBool::new(false),
    });
    store
        .save_job(&job("race", ScheduleSpec::duration("1h"), now))
        .expect("save");
    let dispatcher = Arc::new(RecordingDispatcher::default());
    let scheduler = CronScheduler::new(
        store.clone(),
        ProcessFingerprint::current(),
        CronConfig::default(),
        dispatcher.clone(),
    )
    .with_clock(move || now);
    assert!(
        scheduler
            .tick(now)
            .await
            .expect("first tick")
            .dispatched
            .is_empty()
    );
    let pending = store.get_job("race").expect("get").expect("job");
    assert_eq!(pending.prompt, "concurrent edit");
    assert!(pending.pending_slot.is_some());
    assert!(pending.pending_owner.is_none());
    assert!(store.list_executions().expect("executions").is_empty());
    assert_eq!(
        scheduler.tick(now).await.expect("recover").dispatched,
        vec!["race"]
    );
    assert_eq!(dispatcher.seen.lock().expect("seen").len(), 1);
    assert_eq!(store.list_executions().expect("executions").len(), 1);
}

#[tokio::test]
async fn failed_start_after_claim_write_is_marked_unknown_and_never_replayed() {
    let dir = tempfile::tempdir().expect("tempdir");
    let now = at("2026-11-07T10:00:00Z");
    let store = Arc::new(CancelBeforeStartStore {
        inner: FileCronStore::new(dir.path()).expect("store"),
        other: FileCronStore::new(dir.path()).expect("other"),
        now,
        supports_updates: true,
        reject_job_cas: false,
        fail_missed_once: AtomicBool::new(false),
        race_release_once: AtomicBool::new(false),
        reject_owner_release: false,
        edit_before_start_once: AtomicBool::new(false),
        cancel_before_start: false,
        fail_start_after_insert_once: AtomicBool::new(true),
    });
    store
        .save_job(&job("race", ScheduleSpec::duration("1h"), now))
        .expect("save");
    let dispatcher = Arc::new(RecordingDispatcher::default());
    let scheduler = CronScheduler::new(
        store.clone(),
        ProcessFingerprint::current(),
        CronConfig::default(),
        dispatcher.clone(),
    )
    .with_clock(move || now);
    assert!(scheduler.tick(now).await.is_err());
    let executions = store.list_executions().expect("executions");
    assert_eq!(executions.len(), 1);
    assert_eq!(executions[0].status, ExecutionStatus::Unknown);
    assert!(
        store
            .get_job("race")
            .expect("get")
            .expect("job")
            .pending_owner
            .is_none()
    );
    let report = scheduler.tick(now).await.expect("recover");
    assert!(!report.warnings.is_empty());
    assert!(dispatcher.seen.lock().expect("seen").is_empty());
    assert!(
        store
            .get_job("race")
            .expect("get")
            .expect("job")
            .pending_slot
            .is_some()
    );
    assert_eq!(store.list_executions().expect("executions").len(), 1);
}

#[path = "local_tests.rs"]
mod local_tests;
