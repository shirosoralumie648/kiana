//! cron 的持久化账本与进程指纹。
//!
//! 设计参照：
//! - `reference_project/ClaudeCode/src/utils/cronTasks.ts` / `cronScheduler.ts`：job 的
//!   `nextRunAt`、one-shot 自动删除；
//! - `reference_project/deer-flow/backend/packages/harness/deerflow/persistence/scheduled_tasks/**`
//!   与 `scheduled_task_runs/**`：`next_run_at` 先推进、`pending` 槽位、execution 账本的
//!   claimed/running/terminal 状态、lease/owner 证明；
//! - `reference_project/cline/sdk/packages/core/src/cron/{runner,store}`：claim token、
//!   终态只结算一次。
//!
//! # 事务存储
//!
//! 跨进程 `flock(LOCK_EX)`、临时文件 + rename、`version` 乐观并发与锁内读改写由
//! [`kiana_core::storage::record_store::JsonRecordStore`] 提供。
//! 本文件只定义 cron 的 job/execution 记录形状与调度字段，
//! 不再维护第二套锁或事务账本。`MemoryCronStore` 是测试/嵌入参考实现。
//!
//! # 进程死亡证明
//!
//! [`ProcessFingerprint`] 记录 `pid` 与 Linux `/proc/<pid>/stat` 的 `starttime`（第 22
//! 字段）。只比较 pid 无法区分 PID 复用；start-time 不同即判定旧 owner 已死亡。非
//! Linux 没有 `/proc` 时退回 `kill(pid, 0)`（精度较低，文档中标注）。

use std::fs;
use std::future::Future;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use thiserror::Error;

use kiana_core::storage::record_store::JsonRecordStoreError;

pub use super::job_state::{
    CronJobReason, CronJobStatus, DispatchOutcome, ExecutionOutcome, JobNotice,
};
use super::job_state::{
    deserialize_optional_deadline, is_active_status, is_false, is_zero_u32, is_zero_u64,
};
use super::schedule::{CompiledSchedule, ScheduleError, ScheduleSpec};
use super::time::now_secs;

mod catch_up;
pub use catch_up::{CatchUpMode, CatchUpV1, ScheduledOriginV1};

mod context_evidence;
mod error;
mod execution;
mod file;
mod history;
mod local;
mod settlement;
mod validation;
pub use context_evidence::ContextEvidence;
pub use error::CronError;
pub use file::FileCronStore;
pub use history::{
    HistoryError, HistoryInterval, ScheduleHistoryV1, ScheduleRevision, query_history,
};
pub use local::LocalScheduleV1;
pub use settlement::ExecutionSettlement;
use validation::{schedule_changed, schedule_needs_validation, validate_schedule_for_store};

/// store 错误。
#[derive(Debug, Error)]
pub enum CronStoreError {
    /// I/O 失败。
    #[error("cron store I/O error at {path}: {source}")]
    Io {
        /// 路径。
        path: PathBuf,
        /// 底层错误。
        source: std::io::Error,
    },
    /// JSON 解析失败。
    #[error("cron store JSON error at {path}: {source}")]
    Json {
        /// 路径。
        path: PathBuf,
        /// 底层错误。
        source: serde_json::Error,
    },
    /// 记录损坏。
    #[error("corrupt cron record {path}: {message}")]
    Corrupt {
        /// 路径。
        path: PathBuf,
        /// 原因。
        message: String,
    },
    /// JSON 记录存储错误。
    #[error("durable cron store error: {0}")]
    Durable(#[from] JsonRecordStoreError),
}

impl CronStoreError {
    pub(super) fn io(path: &Path, source: std::io::Error) -> Self {
        Self::Io {
            path: path.to_path_buf(),
            source,
        }
    }
}

/// 进程指纹：pid + 启动时间（Linux `/proc/<pid>/stat` 的 `starttime`）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProcessFingerprint {
    /// 进程 id。
    pub pid: u32,
    /// 启动时间（clock ticks since boot）；非 Linux 为 `None`。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start_time: Option<u64>,
}

impl ProcessFingerprint {
    /// 当前进程指纹。
    pub fn current() -> Self {
        let pid = std::process::id();
        Self {
            pid,
            start_time: process_start_time(pid),
        }
    }

    /// 构造一个带指定 pid 的指纹（测试用）。
    pub fn for_pid(pid: u32) -> Self {
        Self {
            pid,
            start_time: process_start_time(pid),
        }
    }

    /// owner 是否仍存活：start-time 必须完全一致；没有 start-time 时退回 `kill(pid,0)`。
    pub fn is_alive(&self) -> bool {
        match self.start_time {
            Some(expected) => process_start_time(self.pid) == Some(expected),
            None => pid_exists(self.pid),
        }
    }
}

// 进程指纹/存活判断统一由 `kiana-core::process` 提供（Linux starttime + kill/EPERM）。
pub use kiana_core::process::{pid_exists, process_start_time};

/// 一个 cron job（落盘形状）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CronJob {
    /// 稳定 id。
    pub id: String,
    /// 交给 agent 的提示词。
    pub prompt: String,
    /// 调度表达式（用户原始形状）。
    pub schedule: ScheduleSpec,
    /// 是否启用。
    #[serde(default = "default_true")]
    pub enabled: bool,
    /// 要启用的 skills。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub skills: Vec<String>,
    /// 覆盖模型。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// 受管目录内的脚本文件。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub script: Option<String>,
    /// 从哪些会话/上下文继承（id 列表；接线层解释）。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub context_from: Vec<String>,
    /// 工作目录。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workdir: Option<String>,
    /// 时区（UTC/Local/±HH:MM）。
    #[serde(default = "default_timezone")]
    pub timezone: String,
    /// 最晚允许启动余量（分钟）：超过 `next_run_at + grace` 才启动的槽位记 `missed`。
    ///
    /// 每次认领前都会重新读取当前时间判断，因此排在慢任务后面被拖过截止时间的槽位也会
    /// 记 `missed`；已启动的执行不会因运行跨过截止时间被中止。`grace_minutes = 0` 表示
    /// 严格按槽位，晚一秒启动就记 `missed`。
    #[serde(default)]
    pub grace_minutes: u64,
    /// 截止时间（epoch 秒或 ISO 8601 字符串）；到期后任务停止。
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_optional_deadline"
    )]
    pub deadline: Option<i64>,
    /// 运行次数上限（含脚本跳过和失败）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_runs: Option<u64>,
    /// 已运行次数。
    #[serde(default, skip_serializing_if = "is_zero_u64")]
    pub run_count: u64,
    /// 连续失败次数；成功一次清零。
    #[serde(default, skip_serializing_if = "is_zero_u32")]
    pub consecutive_failures: u32,
    /// 生命周期状态。
    #[serde(default, skip_serializing_if = "is_active_status")]
    pub status: CronJobStatus,
    /// 暂停、结束或失败的原因。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status_reason: Option<CronJobReason>,
    /// 最近一次失败的错误。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_error: Option<String>,
    /// 是否已经通知过本次停止。
    #[serde(default, skip_serializing_if = "is_false")]
    pub stop_notified: bool,
    /// 下一次计划时间（epoch 秒）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_run_at: Option<i64>,
    /// 显式启用的网格计划错过策略；旧记录缺失时保留原有行为。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub catch_up: Option<CatchUpV1>,
    /// Local cron 槽位的偏移快照；缺失表示旧记录需要人工复核。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub local_schedule: Option<LocalScheduleV1>,
    /// 版本化的计划变更记录；旧账本缺失时不能倒推。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub schedule_history: Option<ScheduleHistoryV1>,
    /// 已推进但尚未 dispatch 的槽位。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pending_slot: Option<i64>,
    /// 占用 pending 槽位的进程。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pending_owner: Option<ProcessFingerprint>,
    /// 最近一次开始执行的时间。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_run_at: Option<i64>,
    /// 创建时间。
    #[serde(default)]
    pub created_at: i64,
    /// 乐观并发版本；每次 CAS 成功 +1。
    #[serde(default)]
    pub version: u64,
}

fn default_true() -> bool {
    true
}

fn default_timezone() -> String {
    "UTC".to_string()
}

impl CronJob {
    /// 新建 job（保存时按生效时刻初始化 `next_run_at`）。
    pub fn new(id: impl Into<String>, prompt: impl Into<String>, schedule: ScheduleSpec) -> Self {
        Self {
            id: id.into(),
            prompt: prompt.into(),
            schedule,
            enabled: true,
            skills: Vec::new(),
            model: None,
            script: None,
            context_from: Vec::new(),
            workdir: None,
            timezone: default_timezone(),
            grace_minutes: 0,
            deadline: None,
            max_runs: None,
            run_count: 0,
            consecutive_failures: 0,
            status: CronJobStatus::Active,
            status_reason: None,
            last_error: None,
            stop_notified: false,
            next_run_at: None,
            catch_up: None,
            local_schedule: None,
            schedule_history: None,
            pending_slot: None,
            pending_owner: None,
            last_run_at: None,
            created_at: now_secs(),
            version: 0,
        }
    }

    /// 编译调度表达式。
    pub fn compile(&self) -> Result<CompiledSchedule, ScheduleError> {
        CompiledSchedule::from_spec(&self.schedule, &self.timezone)
    }

    /// 首次调度：`next_run_at` 为空时按 now 计算。
    pub fn initialize_schedule(&mut self, now: i64) -> Result<(), CronError> {
        if self.next_run_at.is_none() {
            let compiled = self.compile()?;
            self.next_run_at = compiled.initial_next(now);
            self.local_schedule = self.local_snapshot(&compiled);
        }
        Ok(())
    }

    /// 校验 job 字段、受管脚本和会话引用。
    pub fn validate(&self, managed_script_dir: Option<&Path>) -> Result<(), CronError> {
        self.validate_identity()?;
        if self.max_runs == Some(0) {
            return Err(CronError::InvalidJob(
                "max_runs must be greater than zero".to_string(),
            ));
        }
        super::context::validate_context_sources(&self.context_from)
            .map_err(CronError::InvalidJob)?;
        self.compile()?;
        if let Some(script) = &self.script {
            let Some(directory) = managed_script_dir else {
                return Err(CronError::InvalidJob(
                    "script is set but no managed script directory is configured".to_string(),
                ));
            };
            resolve_script_path(directory, script)?;
        }
        if let Some(workdir) = &self.workdir
            && !Path::new(workdir).is_absolute()
        {
            return Err(CronError::InvalidJob(format!(
                "workdir {workdir:?} is not absolute"
            )));
        }
        Ok(())
    }

    fn validate_identity(&self) -> Result<(), CronError> {
        if self.id.trim().is_empty() {
            return Err(CronError::InvalidJob("id is empty".to_string()));
        }
        if self.id.contains('/') || self.id.contains('\\') || self.id.contains("..") {
            return Err(CronError::InvalidJob(format!(
                "id {:?} contains a path separator",
                self.id
            )));
        }
        if self.prompt.trim().is_empty() {
            return Err(CronError::InvalidJob("prompt is empty".to_string()));
        }
        Ok(())
    }
}

pub use super::security_fs::resolve_script_path;

/// execution 状态账本。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExecutionStatus {
    /// 已被某进程占有，尚未开始。
    Claimed,
    /// 正在执行。
    Running,
    /// 成功。
    Completed,
    /// 失败。
    Failed,
    /// owner 死亡，结果不可知；永不重试。
    Unknown,
    /// 显式取消。
    Cancelled,
    /// 超过 grace 未执行。
    Missed,
}

impl ExecutionStatus {
    /// 是否仍在进行中。
    pub fn is_active(self) -> bool {
        matches!(self, ExecutionStatus::Claimed | ExecutionStatus::Running)
    }

    /// 是否终态。
    pub fn is_terminal(self) -> bool {
        !self.is_active()
    }
}

/// delivery claim 记录；每行最多 claim 一次。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeliveryRecord {
    /// claim token（调用方生成）。
    pub claim_token: String,
    /// claim 时间。
    pub claimed_at: i64,
    /// 投递完成时间。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delivered_at: Option<i64>,
    /// owner 在 claim 后死亡：永久 unknown，永不重试。
    #[serde(default)]
    pub unknown: bool,
}

/// 一次执行尝试。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CronExecution {
    /// 唯一 id。
    pub id: String,
    /// 所属 job。
    pub job_id: String,
    /// 计划槽位（epoch 秒）。
    pub slot: i64,
    /// Versioned trusted original schedule identity, if known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub original_schedule: Option<ScheduledOriginV1>,
    /// 状态。
    pub status: ExecutionStatus,
    /// 占有者指纹。
    pub owner: ProcessFingerprint,
    /// claim 时间。
    pub claimed_at: i64,
    /// 开始执行时间。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_at: Option<i64>,
    /// 结束时间。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finished_at: Option<i64>,
    /// 失败原因。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// 成功执行的实际结果（调用模型或脚本跳过）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outcome: Option<ExecutionOutcome>,
    /// 跳过或结束原因。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// Versioned terminal settlement; absent on legacy or uncertain executions.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub settlement: Option<ExecutionSettlement>,
    /// Context selection evidence; absent for older or undispatched runs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_evidence: Option<ContextEvidence>,
    /// delivery 记录。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delivery: Option<DeliveryRecord>,
    /// 尝试次数。
    #[serde(default)]
    pub attempts: u32,
}

fn prepare_saved_job(job: &CronJob, previous: Option<&CronJob>, now: i64) -> Option<CronJob> {
    let mut saved = job.clone();
    if previous
        .and_then(|old| old.schedule_history.as_ref())
        .is_some_and(|history| {
            !history::valid_history(history) || history.next_sequence == u64::MAX
        })
    {
        return None;
    }
    if previous.is_some_and(|old| old.version != job.version) {
        return None;
    }
    let schedule_changed = previous
        .is_some_and(|old| old.schedule != saved.schedule || old.timezone != saved.timezone);
    // Do not abandon an already reserved slot when the configuration changes.
    if schedule_changed && previous.is_some_and(|old| old.pending_slot.is_some()) {
        return None;
    }
    let newly_enabled = previous.map_or(saved.enabled, |old| !old.enabled && saved.enabled);
    if (schedule_changed || newly_enabled) && catch_up::is_unknown(previous) {
        return None;
    }
    if newly_enabled && previous.is_some() {
        saved.pending_slot = None;
        saved.pending_owner = None;
    }
    if (newly_enabled && (previous.is_some() || saved.next_run_at.is_none()))
        || (schedule_changed && saved.enabled)
    {
        if let Ok(schedule) = saved.compile() {
            saved.next_run_at = schedule
                .initial_next(now)
                .filter(|slot| !schedule.is_one_shot() || *slot >= now);
            saved.local_schedule = saved.local_snapshot(&schedule);
            catch_up::reanchor(&mut saved, &schedule);
        } else {
            saved.next_run_at = None;
            saved.local_schedule = None;
        }
    }
    if let Some(old) = previous {
        saved.version = old.version.checked_add(1)?;
    }
    history::record_revision(&mut saved, previous, now);
    Some(saved)
}

fn stale_job_error(id: &str) -> CronStoreError {
    CronStoreError::Io {
        path: PathBuf::from("jobs").join(id),
        source: std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "stale or exhausted job version",
        ),
    }
}

/// cron 持久化契约。
///
/// 已有 job 的保存与 CAS 都在锁内检查版本并递增；不匹配时拒绝写入。
/// 新 job 首次保存时初始化计划，重新启用时以生效时刻重新计算。
pub trait CronStore: Send + Sync {
    /// Run a store operation from async code. Disk-backed stores handle lock waiting off-thread.
    fn run_async<T, F>(&self, action: F) -> impl Future<Output = Result<T, CronStoreError>> + Send
    where
        Self: Sized,
        T: Send + 'static,
        F: FnOnce(&Self) -> Result<T, CronStoreError> + Send + 'static,
    {
        async move { action(self) }
    }

    /// 所有 job（按 id）。
    fn list_jobs(&self) -> Result<Vec<CronJob>, CronStoreError>;
    /// 读取单个 job。
    fn get_job(&self, id: &str) -> Result<Option<CronJob>, CronStoreError>;
    /// 保存新 job 或按版本更新现有 job；首次保存和重新启用时固定首个计划。
    fn save_job(&self, job: &CronJob) -> Result<(), CronStoreError>;
    /// 乐观并发写；成功时把 `job.version` 设为 `expected + 1`。
    fn compare_and_swap_job(&self, expected: u64, job: &CronJob) -> Result<bool, CronStoreError>;
    /// 用户复核后按所确认版本重建旧 Local cron 的未来计划；版本冲突返回 false，
    /// 不自动重试。存在 pending、活跃 execution 或快照时拒绝。
    fn confirm_legacy_local_schedule(
        &self,
        id: &str,
        expected_version: u64,
    ) -> Result<bool, CronError> {
        local::confirm_legacy_local(self, id, expected_version, now_secs())
    }

    /// Set a reviewed grid policy and establish a future anchor; never infer legacy slots.
    fn configure_catch_up(
        &self,
        id: &str,
        expected_version: u64,
        mode: CatchUpMode,
        reason: Option<String>,
    ) -> Result<bool, CronError> {
        catch_up::configure(self, id, expected_version, mode, reason, now_secs())
    }

    /// Whether execution creation can be fenced against the current job.
    fn supports_fenced_execution_start(&self) -> bool {
        false
    }
    /// Create an execution only while the job version, owner and slot still match.
    fn start_execution_if_current(
        &self,
        _job: &CronJob,
        _execution: &CronExecution,
    ) -> Result<bool, CronStoreError> {
        Err(CronStoreError::Io {
            path: PathBuf::from("executions"),
            source: std::io::Error::new(
                std::io::ErrorKind::Unsupported,
                "fenced execution start is not implemented",
            ),
        })
    }
    /// 写入 execution（覆盖）。
    fn save_execution(&self, execution: &CronExecution) -> Result<(), CronStoreError>;
    /// Whether atomic execution updates are supported.
    fn supports_atomic_execution_updates(&self) -> bool {
        false
    }
    /// Atomically modify the current execution under the store lock. Returning `None`
    /// discards all changes; `Some` commits them.
    /// Implementations must override this and the capability method to support scheduling;
    /// the default fails closed.
    fn update_execution<R, F>(&self, _id: &str, _update: F) -> Result<Option<R>, CronStoreError>
    where
        F: FnOnce(&mut CronExecution) -> Option<R>,
    {
        Err(CronStoreError::Io {
            path: PathBuf::from("executions"),
            source: std::io::Error::new(
                std::io::ErrorKind::Unsupported,
                "atomic execution update is not implemented",
            ),
        })
    }
    /// 读取 execution。
    fn get_execution(&self, id: &str) -> Result<Option<CronExecution>, CronStoreError>;
    /// 所有 execution。
    fn list_executions(&self) -> Result<Vec<CronExecution>, CronStoreError>;
    /// 原子 claim delivery：只有 `delivery == None` 时成功；否则 `None`。
    fn claim_delivery(
        &self,
        execution_id: &str,
        token: &str,
        now: i64,
    ) -> Result<Option<DeliveryRecord>, CronStoreError>;
}

mod memory;
pub use memory::MemoryCronStore;

#[cfg(test)]
mod tests;
