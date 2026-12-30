//! 无人值守 cron：job、调度表达式、持久化账本与 tick 调度器。
//!
//! cron 使用 [`kiana_core::storage::record_store::JsonRecordStore`] 提供的跨进程文件锁、
//! 原子写入、`version` 乐观并发与锁内读改写。
//! 本模块只保留 cron 特有的调度算法（`pending_slot` / `next_run_at` / execution 账本 /
//! delivery claim 的**字段与推进规则**），不再自带第二套锁与 JSON 账本。
//! 接线层把 [`scheduler::CronScheduler`] 的 [`scheduler::DispatchRequest`] 转成
//! `AgentSession` 的 prompt，属于 `docs/wiki/04-runtime-flow.md` 描述的运行路径。
//!
//! # 快速使用
//!
//! ```no_run
//! # async fn run() -> Result<(), Box<dyn std::error::Error>> {
//! use std::sync::Arc;
//! use kiana_coding_agent::cron::{
//!     CronConfig, CronJob, CronScheduler, CronStore, FileCronStore, JobDispatcher,
//!     ProcessFingerprint, ScheduleSpec, DispatchRequest, time::now_secs,
//! };
//!
//! struct Host;
//! #[async_trait::async_trait]
//! impl JobDispatcher for Host {
//!     async fn dispatch(&self, _request: DispatchRequest) -> Result<(), String> { Ok(()) }
//! }
//!
//! let store = Arc::new(FileCronStore::new("~/.kiana/cron")?);
//! let mut job = CronJob::new("daily", "review open PRs", ScheduleSpec::cron("0 9 * * 1-5"));
//! job.grace_minutes = 30;
//! store.save_job(&job)?;
//! let scheduler = CronScheduler::new(
//!     store,
//!     ProcessFingerprint::current(),
//!     CronConfig::default(),
//!     Arc::new(Host),
//! );
//! let report = scheduler.tick(now_secs()).await?;
//! # Ok(())
//! # }
//! ```
//!
//! # job 文件形状
//!
//! ```json
//! {
//!   "id": "daily",
//!   "prompt": "review open PRs",
//!   "schedule": {"cron": "0 9 * * 1-5"},
//!   "timezone": "UTC",
//!   "graceMinutes": 30,
//!   "skills": ["review"],
//!   "script": "daily.sh",
//!   "contextFrom": ["session-123"],
//!   "workdir": "/repo"
//! }
//! ```
//!
//! `schedule` 也接受字符串（5-field cron / ISO 8601 / `90m`）。`script` 是受管目录内的
//! 相对路径；`workdir` 必须是绝对路径。
//!
//! # 默认行为
//!
//! - 新 job 保存时固定 `next_run_at`；旧记录缺少生效起点时保守初始化；
//! - `grace_minutes` 表示「最晚允许启动」余量：超过 `next_run_at + grace_minutes` 才启动的槽位
//!   记 `missed`（建议生产值 ≥ 5）。`grace_minutes = 0` 表示严格按槽位，晚一秒启动就记 `missed`。
//!   宽限在扫描到期时和每次认领（写 `pending_slot` 或恢复 pending）前各判断一次，因此排在慢任务
//!   后面被拖过截止时间的任务在产生副作用前记为 `missed`（execution `error` 以
//!   `exceeded grace after queueing` 标注，扫描时已超期的标 `exceeded grace at scan`）；已认领启动
//!   的任务不因运行跨线被中止，错过的槽位也不会在下次 tick 补发（仍按 `next_run_at` 与 catch-up
//!   推进后续计划）；
//! - `duration/every` 的 catch-up 半周期分别取间隔的一半；
//! - `cron` 的 catch-up 半周期取相邻两次计划时间的一半。

mod context;
mod dry_run;
mod job_state;
pub mod runner;
pub mod schedule;
#[cfg(test)]
#[path = "schedule_one_shot_tests.rs"]
mod schedule_one_shot_tests;
pub mod scheduler;
mod script_protocol;
mod script_sandbox;
mod security_fs;
pub mod store;
pub mod time;
mod turn;

pub use context::{ContextReport, ContextSourceReport, ContextSourceStatus};
pub use dry_run::{DryRunReport, DryRunSample, DryRunSampleResult};
pub use runner::{
    ChannelTurnRunner, CronTurnEnvelope, CronTurnHost, CronTurnRequest, CronTurnRunner,
    DEFAULT_MAX_SCRIPT_OUTPUT_BYTES, DEFAULT_SCRIPT_TIMEOUT_SECS, DEFAULT_TICK_INTERVAL_SECS,
    SessionJobDispatcher, build_cron_scheduler, cron_turn_channel, run_cron_loop, run_cron_worker,
    run_cron_worker_with,
};

pub use schedule::{
    CompiledSchedule, CronExpression, ScheduleError, ScheduleObject, ScheduleSpec, parse_cron,
    parse_interval,
};
pub use scheduler::{
    CATCH_UP_MAX_SECS, CATCH_UP_MIN_SECS, CronConfig, CronScheduler, DispatchRequest,
    JobDispatcher, TickReport,
};
pub use script_protocol::{ScriptDecision, ScriptProtocol, parse_script_protocol};
pub use store::{
    CronError, CronExecution, CronJob, CronJobReason, CronJobStatus, CronStore, CronStoreError,
    DeliveryRecord, DispatchOutcome, ExecutionOutcome, ExecutionStatus, FileCronStore, JobNotice,
    MemoryCronStore, ProcessFingerprint, resolve_script_path,
};
pub use time::{FixedOffset, TimeError, format_iso8601, now_secs, parse_iso8601};

pub use turn::{CronSessionHost, execute_cron_turn};
