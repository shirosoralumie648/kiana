//! 后台抽取/整合：按会话记录进度、跨进程 lease、每日预算、两阶段与幂等。
//!
//! # 状态机
//!
//! ```text
//! scan persisted sessions
//!   └─ filter: current session / subagent / 太新 / 已处理或当日重试用尽
//!        └─ claim lease (state/extraction.lock + state/extraction.json)
//!             └─ Phase 1: transcript -> raw memories + synopsis
//!                  └─ redact secrets
//!                       └─ Phase 2: manifest + draft -> upserts/removes + synopsis
//!                            └─ apply (source_key 幂等, 已存在则跳过)
//!                                 └─ commit: session progress + daily budget + clear lease
//! ```
//!
//! 关键不变量：
//!
//! - 两个进程同时启动时，`flock` + 状态文件的读改写保证**恰好一个** claim；
//! - lease 过期（崩溃）后允许接管，`attempt` 递增；
//! - 应用与 commit 之间崩溃时会话进度不前进；重跑依据 `source_key` 识别已写入条目，
//!   不会重复产物；
//! - 当前 session、subagent、过新 session 零抽取；
//! - 每日预算（运行次数 + 写入字节）在 claim 内检查并持久化；
//! - 抽取产物在写入前全部脱敏，summary 同样脱敏。
//!
//! [`ExtractionStateStore`] 管理 lease 与会话进度。`FileExtractionStore` 提供文件后端，
//! 宿主可用自己的存储实现此接口，继续共用抽取的过滤与幂等逻辑。

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use async_trait::async_trait;
use serde::{Deserialize, Serialize};

use crate::config::{ExtractionConfig, MemoryConfig};
use crate::entry::{MemoryEntryDraft, MemoryType};
use crate::error::{MemoryError, MemoryResult};
use crate::lock::FileLock;
use crate::service::MemoryService;
use crate::store::ManifestEntry;

mod amendments;
mod batch;
mod job;
mod planning;
mod state;

pub use planning::{is_after_watermark, plan_extraction};

/// 抽取状态格式版本。
pub const EXTRACTION_STATE_FORMAT_VERSION: u32 = 2;
/// 一天毫秒数。
pub const DAY_MS: u64 = 86_400_000;

/// 持久化会话候选。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionCandidate {
    /// 会话 id。
    pub session_id: String,
    /// 会话文件路径。
    pub path: PathBuf,
    /// 修改时间。
    pub modified_at: SystemTime,
    /// 修改时间（Unix 毫秒）。
    pub modified_ms: u64,
    /// 是否是 subagent 会话（不抽取）。
    pub is_subagent: bool,
}

/// 转录消息。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TranscriptMessage {
    /// role（user/assistant/tool）。
    pub role: String,
    /// 文本。
    pub text: String,
}

/// 会话转录（Phase 1 输入）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionTranscript {
    /// 会话 id。
    pub session_id: String,
    /// 消息。
    pub messages: Vec<TranscriptMessage>,
    /// 是否 subagent。
    pub is_subagent: bool,
}

/// Session transcript with per-message source times. Missing or invalid times stay unknown.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TimedTranscript {
    /// Original transcript, preserving its existing indices.
    pub transcript: SessionTranscript,
    /// Times aligned to `transcript.messages`; absent elements mean unknown.
    pub spoken_at: Vec<Option<String>>,
}

/// persisted session 来源。wire 层用 `kiana-session-core` 的 `SessionManager` 实现。
///
/// 方法声明为 async：实现可以在 `spawn_blocking` 里做文件 IO，避免大批量会话扫描
/// 阻塞 current-thread runtime。
// `async_trait` 展开的 Future 方法自带 `#[must_use]`，clippy 看不到宏内属性
// （与 kiana-ai 同类处理）。
#[allow(clippy::double_must_use)]
#[async_trait]
pub trait SessionSource: Send + Sync {
    /// 扫描所有 persisted sessions（不需要过滤；过滤由 [`plan_extraction`] 负责）。
    async fn scan_sessions(&self) -> MemoryResult<Vec<SessionCandidate>>;
    /// 读取一个会话的转录。
    async fn load_session(&self, session_id: &str) -> MemoryResult<SessionTranscript>;
    /// Extended source for providers that preserve original timestamps.
    async fn load_timed_session(&self, session_id: &str) -> MemoryResult<TimedTranscript> {
        Ok(TimedTranscript {
            transcript: self.load_session(session_id).await?,
            spoken_at: Vec::new(),
        })
    }
}

/// Phase 1 抽取出的原始记忆。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RawMemory {
    /// 名称。
    pub name: String,
    /// 一行描述。
    pub description: String,
    /// 类型。
    pub mtype: MemoryType,
    /// 正文。
    pub body: String,
    /// 派生来源。
    pub derived_from: Vec<String>,
    /// 幂等键（建议 `session_id:start-end`）。
    pub source_key: Option<String>,
}

/// Phase 1 输出。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ExtractionDraft {
    /// raw memories。
    pub memories: Vec<RawMemory>,
    /// 会话摘要（第二阶段会合并/重写）。
    pub synopsis: String,
}

/// Phase 2 操作。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ConsolidationOperation {
    /// Create a topic. A legacy upsert cannot overwrite an existing topic.
    Upsert(MemoryEntryDraft),
    /// Literal changes proposed by the extractor. Only the host can construct
    /// the replacement from the matching, versioned local body.
    Amend {
        /// Target topic title.
        name: String,
        /// Stable source match, when the extractor knows it.
        source_key: Option<String>,
        /// Independent, explicitly supplied facts.
        add: Vec<String>,
        /// Exact prior clauses explicitly withdrawn by the user.
        revoke: Vec<String>,
    },
    /// 仅在用户明确要求撤销整项时删除。
    Remove {
        /// 目标 id。
        id: String,
        /// 原因。
        reason: String,
    },
}

/// Phase 2 输出。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ConsolidationPlan {
    /// 操作。
    pub operations: Vec<ConsolidationOperation>,
    /// 合并后的摘要。
    pub synopsis: String,
    /// 原样保留的条目数（carry-forward；用于诊断，不影响写盘）。
    pub carried_forward: usize,
}

/// Phase 1：从会话转录抽取 raw memory + synopsis。
// `async_trait` 展开的 Future 方法自带 `#[must_use]`，clippy 看不到宏内属性。
#[allow(clippy::double_must_use)]
#[async_trait]
pub trait Phase1Extractor: Send + Sync {
    /// 执行抽取。
    async fn extract(&self, transcript: &SessionTranscript) -> MemoryResult<ExtractionDraft>;
    /// Extended entry point; legacy extractors receive the unchanged transcript.
    async fn extract_timed(&self, timed: &TimedTranscript) -> MemoryResult<ExtractionDraft> {
        self.extract(&timed.transcript).await
    }
}

/// Phase 2：结合现有 manifest 合并 draft。
///
/// 契约（对应参考设计的 consolidation 指令）：
///
/// - **carry-forward**：没有出现在 plan 里的现有条目原样保留；pipeline 不会因为一次
///   整合而清空旧条目（只执行显式 [`ConsolidationOperation::Remove`]）。
/// - **局部修订**：已有主题的补充和撤销用 `Amend`。宿主核对用户原话和目标版本，
///   保留未变约束及派生来源。旧版整篇 `Upsert` 不覆盖已有条目。
/// - **完成项移动**：已完成/过期的项目记忆用 `Remove { reason }` 移出索引，摘要里记录
///   完成状态；不要靠改写正文让它“看起来消失”。
// `async_trait` 展开的 Future 方法自带 `#[must_use]`，clippy 看不到宏内属性。
#[allow(clippy::double_must_use)]
#[async_trait]
pub trait Phase2Consolidator: Send + Sync {
    /// 执行整合。
    async fn consolidate(
        &self,
        existing: &[ManifestEntry],
        draft: &ExtractionDraft,
    ) -> MemoryResult<ConsolidationPlan>;
}

/// 跳过原因。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SkipReason {
    /// 当前会话正在写入，跳过。
    CurrentSession,
    /// subagent 会话不抽取。
    Subagent,
    /// 修改时间太新。
    TooNew,
    /// 这个修订已处理，或已被 v1 的迁移水位覆盖。
    BeforeWatermark,
    /// 此会话修订当天的重试次数用尽。
    RetryExhausted,
    /// 单次运行上限。
    RunLimit,
}

impl SkipReason {
    /// 稳定字符串。
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::CurrentSession => "current_session",
            Self::Subagent => "subagent",
            Self::TooNew => "too_new",
            Self::BeforeWatermark => "before_watermark",
            Self::RetryExhausted => "retry_exhausted",
            Self::RunLimit => "run_limit",
        }
    }
}

/// 被跳过的会话。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SkippedSession {
    /// 会话 id。
    pub session_id: String,
    /// 原因。
    pub reason: SkipReason,
}

/// 抽取计划。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ExtractionPlan {
    /// 按 (mtime, id) 升序排列的待处理会话。
    pub selected: Vec<SessionCandidate>,
    /// 跳过记录。
    pub skipped: Vec<SkippedSession>,
}

/// 每日预算状态。
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DailyState {
    /// UTC 天序号（`now_ms / DAY_MS`）。
    pub day: u64,
    /// 当天运行次数。
    pub runs: u32,
    /// 当天写入字节。
    pub bytes: u64,
}

/// lease 记录。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LeaseRecord {
    /// 持有者。
    pub owner: String,
    /// 获取时间。
    pub acquired_at_ms: u64,
    /// 过期时间。
    pub expires_at_ms: u64,
    /// 第几次尝试（stale takeover 递增）。
    pub attempt: u32,
}

/// 抽取状态（`state/extraction.json`）。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExtractionState {
    /// 格式版本。
    pub version: u32,
    /// 乐观并发 revision。
    pub revision: u64,
    /// 已处理会话的最高修改时间（Unix 毫秒），用于报告。
    pub watermark_ms: u64,
    /// watermark 同毫秒时的 tie-break 会话 id。
    pub watermark_session: Option<String>,
    /// 首次迁移时记录 v1 水位，避免重放已经覆盖的历史会话。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub legacy_watermark: Option<ExtractionWatermark>,
    /// v2 按会话追踪的处理进度。
    #[serde(default)]
    pub session_progress: BTreeMap<String, SessionProgress>,
    /// 每日预算。
    pub daily: DailyState,
    /// 当前 lease。
    pub lease: Option<LeaseRecord>,
    /// 整体会话扫描连续失败次数。
    pub consecutive_failures: u32,
    /// 最后一次错误。
    pub last_error: Option<String>,
    /// 累计处理会话数。
    pub processed_sessions: u64,
}

/// 从 v1 继承的固定筛选水位。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExtractionWatermark {
    modified_ms: u64,
    session_id: Option<String>,
}

/// 一个会话修订的处理状态。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum SessionProgress {
    /// 修订已处理。
    Processed {
        /// 修订的修改时间。
        modified_ms: u64,
    },
    /// 单会话失败与重试计数。
    Failed {
        /// 失败修订的修改时间。
        modified_ms: u64,
        /// 尝试发生的 UTC 天序号。
        day: u64,
        /// 该天对该修订的失败次数。
        attempts: u32,
        /// 上次已成功处理的修订，失败不覆盖它。
        previous_success_ms: Option<u64>,
    },
}

/// claim 结果。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ClaimOutcome {
    /// 成功；`stale_takeover` 表示接管了过期 lease。
    Claimed {
        /// lease。
        lease: LeaseRecord,
        /// claim 后的状态 revision。
        revision: u64,
        /// 是否接管了过期 lease。
        stale_takeover: bool,
    },
    /// 另一个进程持有未过期 lease。
    Busy {
        /// 现有 lease。
        lease: LeaseRecord,
    },
}

/// commit 输入。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct StateCommit {
    /// 新的 watermark。
    pub watermark_ms: u64,
    /// tie-break 会话 id。
    pub watermark_session: Option<String>,
    /// 本次运行更新的会话进度。
    pub session_progress: BTreeMap<String, SessionProgress>,
    /// 本次新增运行次数。
    pub runs_delta: u32,
    /// 本次新增字节。
    pub bytes_delta: u64,
    /// 本次新增已处理会话数。
    pub processed_delta: u64,
    /// 整体会话扫描连续失败次数。
    pub consecutive_failures: u32,
    /// 最后一次错误。
    pub last_error: Option<String>,
}

/// lease/watermark 状态存储契约。
///
/// [`FileExtractionStore`] 是独立运行和测试用的实现。宿主可接入任务记录或 lease 表，
/// 并复用 [`ExtractionJob`] 的过滤、两阶段提交、幂等与预算逻辑。
pub trait ExtractionStateStore: Send + Sync {
    /// 读取状态。
    fn load(&self) -> MemoryResult<ExtractionState>;
    /// 用当前时间 claim。
    fn claim(&self, owner: &str, ttl_ms: u64) -> MemoryResult<ClaimOutcome> {
        self.claim_at(now_millis(), owner, ttl_ms)
    }
    /// 用指定时间 claim。
    fn claim_at(&self, now_ms: u64, owner: &str, ttl_ms: u64) -> MemoryResult<ClaimOutcome>;
    /// 释放 lease。
    fn release(&self, owner: &str) -> MemoryResult<bool>;
    /// 提交 watermark/预算并清空 lease。
    fn commit(
        &self,
        owner: &str,
        expected_revision: u64,
        now_ms: u64,
        commit: StateCommit,
    ) -> MemoryResult<ExtractionState>;
}

/// 基于文件的 lease/watermark 存储。
///
/// 所有读改写都在 [`FileLock`] 内完成；文件本身用 temp+rename 原子替换。
#[derive(Clone, Debug)]
pub struct FileExtractionStore {
    state_path: PathBuf,
    lock_path: PathBuf,
    lock_timeout: Duration,
}

/// 检查每日预算。
pub fn check_daily_budget(
    state: &ExtractionState,
    config: &ExtractionConfig,
    now_ms: u64,
) -> MemoryResult<()> {
    let day = now_ms / DAY_MS;
    if state.daily.day != day {
        return Ok(());
    }
    if state.daily.runs >= config.max_runs_per_day || state.daily.bytes >= config.max_bytes_per_day
    {
        return Err(MemoryError::DailyBudgetExhausted {
            runs: state.daily.runs,
            max_runs: config.max_runs_per_day,
            bytes: state.daily.bytes,
            max_bytes: config.max_bytes_per_day,
        });
    }
    Ok(())
}

/// 抽取拒绝/失败的测试注入点。
pub trait ExtractionHooks: Send + Sync {
    /// 在应用成功后、commit 之前调用。返回 `Err` 模拟「应用完成但进程崩溃」：
    /// lease 不释放、watermark 不前进。
    fn before_commit(&self, _session_id: &str) -> MemoryResult<()> {
        Ok(())
    }
}

/// 默认无 hook。
#[derive(Clone, Copy, Debug, Default)]
pub struct NoHooks;

impl ExtractionHooks for NoHooks {}

/// 抽取状态。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExtractionStatus {
    /// 至少处理了一个会话。
    Extracted,
    /// 没有符合条件的会话。
    NoSessions,
    /// 配置关闭。
    SkippedDisabled,
    /// 另一个进程持有 lease。
    SkippedLeaseBusy,
    /// 每日预算用尽。
    SkippedBudget,
    /// 连续失败达到上限。
    SkippedRetry,
    /// provider/会话读取失败。
    Failed,
}

/// 一次运行的结果。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExtractionOutcome {
    /// 状态。
    pub status: ExtractionStatus,
    /// 扫描到的会话数。
    pub sessions_seen: usize,
    /// 处理的会话数。
    pub sessions_processed: usize,
    /// 写入的条目数。
    pub entries_written: usize,
    /// 未能安全合并的更新数量。含资料不足或版本已变的更新。
    pub unmerged_updates: usize,
    /// 写入字节。
    pub bytes_written: u64,
    /// 跳过记录。
    pub skipped: Vec<SkippedSession>,
    /// 面向用户的诊断，包括失败原因、跳过原因或写入脱敏提示。
    pub errors: Vec<String>,
    /// commit 后的 revision（未 commit 为 `None`）。
    pub revision: Option<u64>,
    /// commit 后的 watermark。
    pub watermark_ms: u64,
}

/// 抽取 job。
pub struct ExtractionJob<'a> {
    /// 写入服务。
    pub service: &'a MemoryService,
    /// 状态存储。
    pub state: Arc<dyn ExtractionStateStore>,
    /// 会话来源。
    pub source: &'a dyn SessionSource,
    /// Phase 1。
    pub extractor: &'a dyn Phase1Extractor,
    /// Phase 2。
    pub consolidator: &'a dyn Phase2Consolidator,
    /// 配置。
    pub config: &'a MemoryConfig,
    /// 当前会话 id。
    pub current_session_id: Option<String>,
    /// lease owner（默认 `pid-nanos`）。
    pub owner: String,
    /// 测试 hook。
    pub hooks: &'a dyn ExtractionHooks,
}

/// 当前 Unix 毫秒。
pub fn now_millis() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| u64::try_from(duration.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or(0)
}

/// 系统时间转毫秒。
pub fn system_time_millis(time: SystemTime) -> u64 {
    time.duration_since(UNIX_EPOCH)
        .map(|duration| u64::try_from(duration.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or(0)
}

#[cfg(test)]
mod tests;
