//! 对话结束时的后台任务收尾策略、许可窗口与扣费回执。
//!
//! 本模块只做纯逻辑：把「仍在运行」「已开始的调用在收尾」「还允许启动新的付费调用」
//! 分开，记录每次调用的扣费来源和起止时间，并按调用去重回执。受管入口
//! （`BackgroundTaskManager::prepare` 与 bash 后台工具）调用
//! `closeout_blocks_launch` 拦截新的付费调用；普通本地预览服务不会被自动终止。

use serde::{Deserialize, Serialize};

use super::journal::{BackgroundTaskRecord, BackgroundTaskStatus};

mod attempts;
mod classify;
mod manager;
mod receipt;
mod summary;

pub(super) use manager::{CloseoutRegistry, with_task_grant};
pub(crate) use manager::{TaskGrant, current_task_grant};

pub use classify::classify_command;
pub(crate) use classify::{
    infer_record_charge_source, infer_spec_charge_source, looks_like_preview,
};
pub use receipt::{ChargeReceipt, ChargeReceiptBook};
pub(crate) use summary::build_closeout_summary;

/// 停止入口展示的取消工具名。
pub const STOP_ENTRY_TOOL: &str = "cancel_background_task";
/// 停止入口展示的面板路径。
pub const STOP_ENTRY_PANEL: &str = "/tasks";

/// 当前时间的 Unix 毫秒。
pub(crate) fn now_millis() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0)
}

/// 后台命令的扣费来源。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChargeSource {
    /// Work 预算通道（受 `work_pm_v2` 硬上限约束）。
    WorkBudget,
    /// Kiana 受管的可计量通道（token 用量可归因）。
    MeteredChannel,
    /// 外部自带凭据的命令（例如直接调用其它模型 CLI 或使用 `_API_KEY`）。
    ExternalCredentials,
    /// 普通本地命令/预览服务，不调用付费模型。
    LocalOnly,
    /// 无法确认是否调用付费模型或使用外部凭据。
    Unknown,
}

impl ChargeSource {
    /// 稳定字符串（写入 details / 回执）。
    pub fn as_str(self) -> &'static str {
        match self {
            Self::WorkBudget => "work_budget",
            Self::MeteredChannel => "metered_channel",
            Self::ExternalCredentials => "external_credentials",
            Self::LocalOnly => "local_only",
            Self::Unknown => "unknown",
        }
    }

    /// 面向用户的中文名称。
    pub fn label(self) -> &'static str {
        match self {
            Self::WorkBudget => "Work 预算",
            Self::MeteredChannel => "受管可计量通道",
            Self::ExternalCredentials => "外部自带凭据",
            Self::LocalOnly => "本地命令（不调用付费模型）",
            Self::Unknown => "未知（可能产生费用）",
        }
    }

    /// 是否可能产生模型费用。只有确认是本地命令时才返回 `false`。
    pub fn may_incur_charges(self) -> bool {
        !matches!(self, Self::LocalOnly)
    }

    /// Kiana 是否能观测其费用。
    pub fn observable(self) -> bool {
        !matches!(self, Self::ExternalCredentials | Self::Unknown)
    }

    /// Kiana 是否能约束其新调用（收尾策略可拦住）。
    pub fn constrainable(self) -> bool {
        self.observable()
    }

    /// 启动前说明的限制或计费来源。
    pub fn startup_notice(self) -> Option<String> {
        let notice = match self {
            Self::WorkBudget => {
                "启动前说明：这是 Work 后台任务；逐次费用和实时剩余额度尚未由收尾摘要归集，对话结束后按收尾策略处理受管请求。"
            }
            Self::MeteredChannel => {
                "启动前说明：这是受管后台任务；逐次费用尚未由收尾摘要归集，对话结束后按收尾策略处理受管请求。"
            }
            Self::ExternalCredentials => {
                "启动前限制：该命令使用外部自带凭据，Kiana 无法观测或约束它发起的付费调用；对话结束后仍可能产生费用，可用停止入口结束进程。"
            }
            Self::LocalOnly => {
                "启动前说明：本地预览/服务命令，不调用付费模型；对话结束后不会被自动终止，需要时可用停止入口关闭。"
            }
            Self::Unknown => {
                "启动前限制：无法确认该命令是否调用付费模型或使用外部自带凭据；Kiana 无法观测或约束其费用，对话结束后仍可能产生费用。"
            }
        };
        Some(notice.to_string())
    }

    /// 结束时显示的计费说明；外部/未知命令明确说「仍可能产生费用」。
    pub fn completion_notice(self, status: BackgroundTaskStatus) -> Option<String> {
        let state = status.as_str();
        let notice = match self {
            Self::WorkBudget | Self::MeteredChannel => format!(
                "费用说明：任务结束时状态为 {state}；逐次调用费用尚未归集，不能据此认定没有费用。"
            ),
            Self::ExternalCredentials => format!(
                "费用说明：该调用使用外部自带凭据，Kiana 无法观测或约束其费用；结束时状态为 {state}，仍可能产生费用。"
            ),
            Self::Unknown => format!(
                "费用说明：无法确认该调用是否使用外部自带凭据，Kiana 无法观测或约束其费用；结束时状态为 {state}，仍可能产生费用。"
            ),
            Self::LocalOnly => {
                format!("费用说明：本地命令，不调用付费模型；结束时状态为 {state}。")
            }
        };
        Some(notice)
    }
}

/// 收尾策略。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CloseoutPolicy {
    /// 继续：允许启动新的付费调用（可带截止时间）。
    Continue,
    /// 做完已开始的，别再开新请求。
    FinishStarted,
    /// 停止：不再允许新的付费调用，并取消可能产生费用的运行中任务。
    Stop,
}

impl CloseoutPolicy {
    /// 稳定字符串。
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Continue => "continue",
            Self::FinishStarted => "finish_started",
            Self::Stop => "stop",
        }
    }

    /// 面向用户的名称。
    pub fn label(self) -> &'static str {
        match self {
            Self::Continue => "继续",
            Self::FinishStarted => "做完已开始的，别再开新请求",
            Self::Stop => "停止",
        }
    }

    /// 该策略对应的许可窗口。
    pub fn permission(self, expires_at_ms: Option<u64>) -> PermissionWindow {
        match self {
            Self::Continue => expires_at_ms
                .map(|expires_at_ms| PermissionWindow::Until { expires_at_ms })
                .unwrap_or(PermissionWindow::Open),
            Self::FinishStarted => PermissionWindow::UntilStartedCallsFinish,
            Self::Stop => PermissionWindow::Stopped,
        }
    }

    /// 此刻是否允许启动新的付费调用。
    pub fn allows_new_paid_calls(self, expires_at_ms: Option<u64>, now_ms: u64) -> bool {
        self.permission(expires_at_ms).allows_new_paid_calls(now_ms)
    }
}

/// 许可持续到何时。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PermissionWindow {
    /// 未设置截止时间，允许新的付费调用。
    Open,
    /// 等待用户选择；暂不允许新的付费调用，已开始的调用继续收尾。
    AwaitingChoice,
    /// 只做完已开始的调用，不再允许新的付费调用。
    UntilStartedCallsFinish,
    /// 持续到指定 Unix 毫秒；到期后不再允许新的付费调用。
    Until {
        /// 到期时间（Unix 毫秒）。
        expires_at_ms: u64,
    },
    /// 已停止。
    Stopped,
}

impl PermissionWindow {
    /// 此刻是否允许启动新的付费调用。
    pub fn allows_new_paid_calls(self, now_ms: u64) -> bool {
        match self {
            Self::Open => true,
            Self::Until { expires_at_ms } => now_ms < expires_at_ms,
            Self::AwaitingChoice | Self::UntilStartedCallsFinish | Self::Stopped => false,
        }
    }

    /// 许可窗口的文字说明。
    pub fn describe(self, now_ms: u64) -> String {
        match self {
            Self::Open => "许可：继续，未设置截止时间；新的付费调用仍允许启动".to_string(),
            Self::AwaitingChoice => {
                "许可：等待你选择；暂不允许启动新的付费调用，已开始的调用继续收尾".to_string()
            }
            Self::UntilStartedCallsFinish => {
                "许可：仅做完已开始的调用，不再允许新的付费调用".to_string()
            }
            Self::Until { expires_at_ms } if now_ms < expires_at_ms => {
                format!("许可：持续到 {expires_at_ms} ms（Unix 毫秒），之后不再允许新的付费调用")
            }
            Self::Until { expires_at_ms } => {
                format!("许可：已于 {expires_at_ms} ms（Unix 毫秒）到期，不再允许新的付费调用")
            }
            Self::Stopped => "许可：已停止，不再允许新的付费调用".to_string(),
        }
    }
}

/// 停止入口。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StopEntry {
    /// 取消工具名。
    pub tool: String,
    /// 任务面板路径。
    pub panel: String,
    /// 当前可停止的任务 id。
    pub task_ids: Vec<String>,
}

impl StopEntry {
    /// 构造停止入口。
    pub fn new(task_ids: Vec<String>) -> Self {
        Self {
            tool: STOP_ENTRY_TOOL.to_string(),
            panel: STOP_ENTRY_PANEL.to_string(),
            task_ids,
        }
    }

    /// 停止入口的文字说明。
    pub fn describe(&self) -> String {
        if self.task_ids.is_empty() {
            format!(
                "停止入口：当前没有可停止的后台任务（可在 {} 面板查看）",
                self.panel
            )
        } else {
            format!(
                "停止入口：调用 {} 取消任务 [{}]，或使用 /tasks closeout cancel <任务ID>（{} 查看列表）",
                self.tool,
                self.task_ids.join(", "),
                self.panel
            )
        }
    }
}

/// 收尾检查关联到哪些后台任务。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum CloseoutScope {
    /// 精确关联本轮（`parent_session_id` + `parent_turn_id`）。
    Turn {
        /// 父会话 id。
        parent_session_id: String,
        /// 父 turn id。
        parent_turn_id: String,
    },
    /// 整个会话（包含工具调用产生的 `tool:<id>` 回合）。
    Session {
        /// 父会话 id。
        parent_session_id: String,
    },
}

impl CloseoutScope {
    /// 父会话 id。
    pub fn parent_session_id(&self) -> &str {
        match self {
            Self::Turn {
                parent_session_id, ..
            }
            | Self::Session { parent_session_id } => parent_session_id,
        }
    }

    /// 本轮 turn id（会话级作用域为 `None`）。
    pub fn parent_turn_id(&self) -> Option<&str> {
        match self {
            Self::Turn { parent_turn_id, .. } => Some(parent_turn_id),
            Self::Session { .. } => None,
        }
    }

    /// 记录是否属于该作用域。
    pub fn matches(&self, record: &BackgroundTaskRecord) -> bool {
        match self {
            Self::Turn {
                parent_session_id,
                parent_turn_id,
            } => {
                record.parent_session_id == *parent_session_id
                    && record.parent_turn_id == *parent_turn_id
            }
            Self::Session { parent_session_id } => record.parent_session_id == *parent_session_id,
        }
    }
}

/// 用户在收尾时做出的选择。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CloseoutChoice {
    /// 策略。
    pub policy: CloseoutPolicy,
    /// 「继续」时的许可截止时间（Unix 毫秒）。
    pub expires_at_ms: Option<u64>,
    /// 剩余可用额度（USD）；`None` 表示未知，不等于 0。
    pub remaining_budget_usd: Option<f64>,
}

impl CloseoutChoice {
    /// 新建选择。
    pub fn new(policy: CloseoutPolicy) -> Self {
        Self {
            policy,
            expires_at_ms: None,
            remaining_budget_usd: None,
        }
    }

    /// 设置许可截止时间。
    pub fn with_expires_at_ms(mut self, expires_at_ms: u64) -> Self {
        self.expires_at_ms = Some(expires_at_ms);
        self
    }

    /// 设置剩余额度快照；运行时尚未连接实时账本，`apply_closeout` 会拒绝此字段。
    pub fn with_remaining_budget_usd(mut self, remaining_budget_usd: f64) -> Self {
        self.remaining_budget_usd = Some(remaining_budget_usd);
        self
    }
}

/// 管理器内部保存的会话收尾状态。
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct SessionCloseout {
    pub policy: Option<CloseoutPolicy>,
    pub expires_at_ms: Option<u64>,
    pub remaining_budget_usd: Option<f64>,
    pub updated_at_ms: u64,
}

impl SessionCloseout {
    pub(crate) fn awaiting_choice(now_ms: u64) -> Self {
        Self {
            policy: None,
            expires_at_ms: None,
            remaining_budget_usd: None,
            updated_at_ms: now_ms,
        }
    }

    pub(crate) fn from_choice(choice: CloseoutChoice, now_ms: u64) -> Self {
        let expires_at_ms = match choice.policy {
            CloseoutPolicy::Continue => choice.expires_at_ms,
            CloseoutPolicy::FinishStarted | CloseoutPolicy::Stop => None,
        };
        Self {
            policy: Some(choice.policy),
            expires_at_ms,
            remaining_budget_usd: choice.remaining_budget_usd,
            updated_at_ms: now_ms,
        }
    }

    /// 当前许可窗口。
    pub fn permission(&self) -> PermissionWindow {
        match self.policy {
            None => PermissionWindow::AwaitingChoice,
            Some(policy) => policy.permission(self.expires_at_ms),
        }
    }
}

/// 收尾时列出的单个后台任务。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CloseoutTask {
    /// task id。
    pub task_id: String,
    /// 父 turn id。
    pub parent_turn_id: String,
    /// 产生任务的服务端工具名。
    pub tool: String,
    /// 人类可读描述。
    pub description: Option<String>,
    /// 当前状态。
    pub status: BackgroundTaskStatus,
    /// 扣费来源。
    pub charge_source: ChargeSource,
    /// 启动时间（Unix 毫秒）。
    pub started_at_ms: u64,
    /// 输出文件路径。
    pub output_path: String,
}

impl CloseoutTask {
    /// 从 journal 记录构造。
    pub fn from_record(record: &BackgroundTaskRecord, charge_source: ChargeSource) -> Self {
        Self {
            task_id: record.task_id.clone(),
            parent_turn_id: record.parent_turn_id.clone(),
            tool: record.tool.clone(),
            description: record.description.clone(),
            status: record.status,
            charge_source,
            started_at_ms: record.created_at_ms,
            output_path: record.output_path.clone(),
        }
    }

    /// 文字说明。
    pub fn describe(&self) -> String {
        let description = self.description.as_deref().unwrap_or("（无描述）");
        format!(
            "{}（{}，{}，{}，登记于 {} ms）：{}",
            self.task_id,
            self.tool,
            self.charge_source.label(),
            self.status.as_str(),
            self.started_at_ms,
            description
        )
    }
}

/// 主轮结束时的收尾摘要。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CloseoutSummary {
    /// 父会话 id。
    pub parent_session_id: String,
    /// 父 turn id（会话级作用域为 `None`）。
    pub parent_turn_id: Option<String>,
    /// 当前策略；尚未选择时为 `None`。
    pub policy: Option<CloseoutPolicy>,
    /// 许可窗口。
    pub permission: PermissionWindow,
    /// 许可截止时间（Unix 毫秒）；没有截止时间时为 `None`。
    pub permission_until_ms: Option<u64>,
    /// 此刻是否还允许启动新的付费调用。
    pub can_start_new_paid_calls: bool,
    /// 剩余额度（USD）；`None` 表示未知，不等于 0。
    pub remaining_budget_usd: Option<f64>,
    /// 仍在运行且不产生模型费用的本地任务。
    pub still_running: Vec<CloseoutTask>,
    /// 已开始、正在收尾的可能产生费用的调用。
    pub wrapping_up: Vec<CloseoutTask>,
    /// 停止入口。
    pub stop_entry: StopEntry,
    /// 去重后的扣费回执。
    pub receipts: Vec<ChargeReceipt>,
    /// 外部自带凭据/未知命令的限制说明。
    pub external_caveats: Vec<String>,
    /// 完整文字说明。
    pub notice: String,
}

impl CloseoutSummary {
    /// 生成回执簿（按调用去重）。
    pub fn receipt_book(&self) -> ChargeReceiptBook {
        let mut book = ChargeReceiptBook::new();
        for receipt in &self.receipts {
            book.record(receipt.clone());
        }
        book
    }

    /// 完整文字说明。
    pub fn describe(&self) -> String {
        self.notice.clone()
    }
}

/// 判断受管入口是否应拦截这次启动。`LocalOnly` 永不拦截。
pub(crate) fn closeout_blocks_launch(
    closeout: Option<&SessionCloseout>,
    source: ChargeSource,
    now_ms: u64,
) -> Option<String> {
    if !source.may_incur_charges() {
        return None;
    }
    let state = closeout?;
    let permission = state.permission();
    if !permission.allows_new_paid_calls(now_ms) {
        let policy = state
            .policy
            .map(CloseoutPolicy::label)
            .unwrap_or("等待选择");
        return Some(format!(
            "收尾策略「{policy}」不允许启动新的付费调用（{}）；扣费来源：{}",
            permission.describe(now_ms),
            source.label()
        ));
    }
    if state
        .remaining_budget_usd
        .is_some_and(|remaining| remaining <= 0.0)
    {
        return Some(format!(
            "剩余额度已用尽，不允许启动新的付费调用；扣费来源：{}",
            source.label()
        ));
    }
    None
}

#[cfg(test)]
mod tests;
