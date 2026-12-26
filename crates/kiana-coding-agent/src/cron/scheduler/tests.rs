use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::{AtomicI64, Ordering};

use super::super::schedule::ScheduleSpec;
use super::super::store::{MemoryCronStore, resolve_script_path};
use super::*;

fn at(text: &str) -> i64 {
    super::super::time::parse_iso8601(text).expect("timestamp")
}

#[derive(Default)]
struct RecordingDispatcher {
    seen: Mutex<Vec<DispatchRequest>>,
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

fn job(id: &str, spec: ScheduleSpec, next_run_at: i64) -> CronJob {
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

fn fixed_scheduler(
    store: Arc<MemoryCronStore>,
    dispatcher: Arc<dyn JobDispatcher>,
    now: i64,
) -> CronScheduler<MemoryCronStore> {
    scheduler(store, dispatcher, Arc::new(AtomicI64::new(now)))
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
    assert_eq!(stored.pending_slot, None);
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
    store.save_job(&job).expect("save");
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
    let scheduler = scheduler(store, dispatcher.clone(), clock);
    let report = scheduler.tick(base).await.expect("tick");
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
    let scheduler = scheduler(store.clone(), dispatcher.clone(), clock.clone());

    let report = scheduler.tick(base).await.expect("tick");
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
