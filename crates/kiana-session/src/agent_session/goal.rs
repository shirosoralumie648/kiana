//! 长期目标（`/goal`）的状态、会话条目折叠与证据验收。

use std::path::Path;
use std::process::Command;

use kiana_ai::types::{
    Context, Message, SimpleStreamOptions, StopReason, StreamOptions, UserContent, UserMessage,
    UserRole,
};
use kiana_session_core::session_manager::SessionEntry;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::helpers::ai_thinking_level;
use super::{AgentSession, ExecuteBashOptions, content_text_assistant, now_ms};

pub const GOAL_STATE_ENTRY: &str = "kiana.goal.state";
const SCHEMA_VERSION: u64 = 1;
// 会话 JSON 采用 JavaScript 数字格式，revision 必须能够精确往返。
pub const MAX_GOAL_REVISION: u64 = (1 << 53) - 1;

pub const GOAL_DEFAULT_MAX_ROUNDS: u32 = 12;
pub const GOAL_DEFAULT_MAX_WALL_CLOCK_MS: i64 = 3_600_000;
pub const GOAL_DEFAULT_MAX_COST_USD: f64 = 5.0;
pub const GOAL_NO_PROGRESS_LIMIT: u32 = 3;
pub const GOAL_WARN_RATIO: f64 = 0.8;

const MANUAL_EVIDENCE_PREFIX: &str = "没有自动检查：";

/// 目标生命周期状态。`None` 表示这个会话从未设过目标。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GoalStatus {
    #[default]
    None,
    Active,
    Paused,
    AwaitingConfirmation,
    Completed,
    Stopped,
    Cancelled,
}

impl GoalStatus {
    /// 目标还“活着”（正在跑、暂停或等用户确认）。
    pub fn is_live(self) -> bool {
        matches!(
            self,
            Self::Active | Self::Paused | Self::AwaitingConfirmation
        )
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::None => "无",
            Self::Active => "进行中",
            Self::Paused => "已暂停",
            Self::AwaitingConfirmation => "等待确认",
            Self::Completed => "已完成",
            Self::Stopped => "已停止",
            Self::Cancelled => "已取消",
        }
    }
}

/// 兜底停止的原因。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GoalStopReason {
    Rounds,
    Time,
    Cost,
    NoProgress,
    Environment,
}

impl GoalStopReason {
    pub fn label(self) -> &'static str {
        match self {
            Self::Rounds => "轮数用完",
            Self::Time => "时间到",
            Self::Cost => "花费到上限",
            Self::NoProgress => "连续几轮没有进展",
            Self::Environment => "环境问题",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GoalEvidenceSource {
    Auto,
    Manual,
}

/// 能自动检查的要求：Kiana 自己重跑这条命令来验收。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GoalCheck {
    pub command: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expect_output: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GoalRequirement {
    pub id: String,
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub check: Option<GoalCheck>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GoalEvidence {
    pub requirement_id: String,
    pub round: u32,
    pub passed: bool,
    pub source: GoalEvidenceSource,
    pub detail: String,
}

/// 一个受保护文件在启动时的内容指纹。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct GoalFileHash {
    pub path: String,
    pub fingerprint: String,
}

/// 启动时的受保护路径基线：HEAD、当时已经脏了的文件、受保护文件的内容指纹。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct GoalProtectedBaseline {
    pub head: Option<String>,
    pub changed: Vec<String>,
    pub hashes: Vec<GoalFileHash>,
}

/// 一次 `/goal` 的完整状态（一个会话最多一个目标）。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SessionGoalState {
    pub goal_id: String,
    pub objective: String,
    pub requirements: Vec<GoalRequirement>,
    pub constraints: Vec<String>,
    pub protected_paths: Vec<String>,
    pub status: GoalStatus,
    pub stop_reason: Option<GoalStopReason>,
    /// 停下时给用户看的下一步说明（环境/认证类错误写清缺什么、怎么修）。
    pub stop_message: Option<String>,
    pub round: u32,
    pub max_rounds: u32,
    pub started_at: i64,
    pub max_wall_clock_ms: i64,
    pub max_cost_usd: f64,
    pub cost_baseline: f64,
    pub spent_usd: f64,
    /// 目标自己发起的辅助模型调用（拆条、judge）花费；不在会话 `/cost` 里。
    pub aux_cost_usd: f64,
    pub last_progress_round: u32,
    /// 上一轮验收时的 git 快照指纹；变了就说明这一轮动过文件。
    pub last_git_state: Option<String>,
    pub verified: Vec<String>,
    pub protected_violations: Vec<String>,
    pub protected_baseline: Option<GoalProtectedBaseline>,
    /// 自动检查命令是否已经过用户确认；没确认前不执行任何自动检查。
    pub checks_confirmed: bool,
    pub last_evidence: Vec<GoalEvidence>,
    pub final_report: Option<String>,
    pub revision: u64,
    pub created_at: i64,
    pub updated_at: i64,
}

impl SessionGoalState {
    /// 从用户给的 `/goal <目标>` 新建一个目标（第 1 轮）。
    pub fn new(objective: &str, now: i64) -> Self {
        let objective = objective.trim().to_string();
        let (requirements, constraints, protected_paths) = parse_objective(&objective);
        Self {
            goal_id: uuid::Uuid::new_v4().to_string(),
            objective,
            requirements,
            constraints,
            protected_paths,
            status: GoalStatus::Active,
            round: 1,
            max_rounds: GOAL_DEFAULT_MAX_ROUNDS,
            started_at: now,
            max_wall_clock_ms: GOAL_DEFAULT_MAX_WALL_CLOCK_MS,
            max_cost_usd: GOAL_DEFAULT_MAX_COST_USD,
            created_at: now,
            updated_at: now,
            ..Self::default()
        }
    }

    pub fn has_goal(&self) -> bool {
        self.status != GoalStatus::None
    }

    pub fn is_live(&self) -> bool {
        self.status.is_live()
    }

    /// 有没有还没经用户确认的自动检查命令（确认前不能执行）。
    pub fn has_unconfirmed_checks(&self) -> bool {
        !self.checks_confirmed
            && self
                .requirements
                .iter()
                .any(|requirement| requirement.check.is_some())
    }

    /// 只取更严格的上限（现有 `budget.*` settings 的 maxTurns 等）。
    pub fn tighten_budget(
        &mut self,
        max_rounds: Option<u64>,
        max_wall_clock_ms: Option<u64>,
        max_cost_usd: Option<f64>,
    ) {
        if let Some(rounds) = max_rounds {
            let rounds = u32::try_from(rounds).unwrap_or(u32::MAX).max(1);
            self.max_rounds = self.max_rounds.min(rounds);
        }
        if let Some(wall_clock) = max_wall_clock_ms
            && wall_clock > 0
        {
            self.max_wall_clock_ms = self
                .max_wall_clock_ms
                .min(i64::try_from(wall_clock).unwrap_or(i64::MAX));
        }
        if let Some(cost) = max_cost_usd
            && cost.is_finite()
            && cost > 0.0
        {
            self.max_cost_usd = self.max_cost_usd.min(cost);
        }
    }

    pub fn set_cost_baseline(&mut self, total_cost: f64) {
        self.cost_baseline = total_cost;
        self.spent_usd = self.aux_cost_usd;
    }

    /// 花费 = 会话 `/cost` 统计 − 基线（不按 token 估价）+ 辅助模型调用花费。
    pub fn record_spent(&mut self, total_cost: f64) {
        self.spent_usd = (total_cost - self.cost_baseline).max(0.0) + self.aux_cost_usd;
    }

    /// 累加拆条 / judge 这些辅助模型调用的实际花费（`Usage.cost.total`）。
    pub fn add_aux_cost(&mut self, cost: f64) {
        if cost.is_finite() && cost > 0.0 {
            self.aux_cost_usd += cost;
            self.spent_usd += cost;
        }
    }

    /// 这一轮结束后是否已经碰到兜底上限。
    pub fn budget_stop(&self, now: i64) -> Option<GoalStopReason> {
        if self.round >= self.max_rounds {
            return Some(GoalStopReason::Rounds);
        }
        if self.max_wall_clock_ms > 0
            && now.saturating_sub(self.started_at) >= self.max_wall_clock_ms
        {
            return Some(GoalStopReason::Time);
        }
        if self.max_cost_usd > 0.0 && self.spent_usd >= self.max_cost_usd {
            return Some(GoalStopReason::Cost);
        }
        None
    }

    /// 本轮要用的剩余预算：剩余墙钟和剩余花费（轮数由 `budget_stop` 在轮末判断）。
    pub fn round_budget_config(&self, now: i64) -> kiana_agent_core::budget::BudgetConfig {
        let mut config = kiana_agent_core::budget::BudgetConfig::new();
        let elapsed = now.saturating_sub(self.started_at).max(0);
        config.max_wall_clock_ms =
            Some(self.max_wall_clock_ms.saturating_sub(elapsed).max(0) as u64);
        config.max_cost_usd = Some((self.max_cost_usd - self.spent_usd).max(0.0));
        config
    }

    /// 发下一轮之前：时间或花费已经用完（轮数在每轮结束后判）。
    pub fn budget_exhausted_before_round(&self, now: i64) -> Option<GoalStopReason> {
        if self.max_wall_clock_ms > 0
            && now.saturating_sub(self.started_at) >= self.max_wall_clock_ms
        {
            return Some(GoalStopReason::Time);
        }
        if self.max_cost_usd > 0.0 && self.spent_usd >= self.max_cost_usd {
            return Some(GoalStopReason::Cost);
        }
        None
    }

    /// 快到上限了（剩 1 轮，或时间/花费用了 80%），先给用户提个醒。
    pub fn near_limit(&self, now: i64) -> bool {
        self.round.saturating_add(1) >= self.max_rounds
            || (self.max_wall_clock_ms > 0
                && now.saturating_sub(self.started_at)
                    >= self.max_wall_clock_ms.saturating_mul(4) / 5)
            || (self.max_cost_usd > 0.0 && self.spent_usd >= self.max_cost_usd * GOAL_WARN_RATIO)
    }

    /// 连续几轮没有真正进展。
    pub fn stalled(&self) -> bool {
        self.round.saturating_sub(self.last_progress_round) >= GOAL_NO_PROGRESS_LIMIT
    }

    /// 记下一轮的证据，返回这一轮有没有真正进展（新通过、未完成条目减少或文件有变化）。
    pub fn record_evidence(
        &mut self,
        evidence: Vec<GoalEvidence>,
        now: i64,
        git_state: Option<&str>,
    ) -> bool {
        let unfinished = self
            .requirements
            .iter()
            .filter(|requirement| !self.verified.contains(&requirement.id))
            .count();
        let mut progress = false;
        for item in &evidence {
            if item.passed {
                if !self.verified.contains(&item.requirement_id) {
                    self.verified.push(item.requirement_id.clone());
                    progress = true;
                }
            } else {
                self.verified.retain(|id| id != &item.requirement_id);
            }
        }
        if self
            .requirements
            .iter()
            .filter(|requirement| !self.verified.contains(&requirement.id))
            .count()
            < unfinished
        {
            progress = true;
        }
        if let Some(git_state) = git_state {
            if self
                .last_git_state
                .as_deref()
                .is_some_and(|last| last != git_state)
            {
                progress = true;
            }
            self.last_git_state = Some(git_state.to_string());
        }
        if progress {
            self.last_progress_round = self.round;
        }
        self.last_evidence = evidence;
        self.updated_at = now;
        progress
    }

    pub fn all_requirements_passed(&self) -> bool {
        !self.requirements.is_empty()
            && self
                .requirements
                .iter()
                .all(|requirement| self.verified.contains(&requirement.id))
            && self.protected_violations.is_empty()
    }

    pub fn requirement_text(&self, id: &str) -> &str {
        self.requirements
            .iter()
            .find(|requirement| requirement.id == id)
            .map(|requirement| requirement.text.as_str())
            .unwrap_or("")
    }

    /// 发给模型的本轮提示：目标、逐条要求、约束、上一轮失败的真实输出。
    pub fn round_prompt(&self) -> String {
        let mut text = String::new();
        text.push_str("【长期目标】\n");
        text.push_str(&self.objective);
        text.push_str("\n\n【逐条要求】\n");
        for requirement in &self.requirements {
            let state = if self.verified.contains(&requirement.id) {
                "已通过"
            } else {
                "未通过"
            };
            text.push_str(&format!(
                "- {} [{}] {}\n",
                requirement.id, state, requirement.text
            ));
        }
        if !self.constraints.is_empty() {
            text.push_str("\n【约束，不能违反】\n");
            for constraint in &self.constraints {
                text.push_str(&format!("- {constraint}\n"));
            }
        }
        if !self.protected_paths.is_empty() {
            text.push_str(&format!(
                "受保护路径（改动就不算完成）：{}\n",
                self.protected_paths.join("、")
            ));
        }
        if !self.protected_violations.is_empty() {
            text.push_str(&format!(
                "【受保护路径被改动，不算完成，请恢复原样】\n{}\n",
                self.protected_violations.join("、")
            ));
        }
        text.push_str(&format!(
            "\n这是第 {}/{} 轮。\n",
            self.round, self.max_rounds
        ));
        let failed: Vec<&GoalEvidence> = self
            .last_evidence
            .iter()
            .filter(|item| !item.passed && item.requirement_id != "__git__")
            .collect();
        if !failed.is_empty() {
            text.push_str("\n【上一轮未通过的真实输出】\n");
            for item in failed {
                text.push_str(&format!(
                    "- {} {}：{}\n",
                    item.requirement_id,
                    self.requirement_text(&item.requirement_id),
                    item.detail
                ));
            }
        }
        text.push_str(
            "\n继续做，做完后停下。不要自己宣布完成：有自动检查的，Kiana 会重跑检查命令验收；没有自动检查的，Kiana 会对照真实记录判断。",
        );
        text
    }

    /// `/goal` 无参时显示的现状。
    pub fn summary(&self) -> String {
        let mut lines = vec![format!(
            "目标：{}（{}）",
            self.objective,
            self.status.label()
        )];
        lines.push(format!(
            "第 {}/{} 轮 · 花费 ${:.2} / ${:.2}",
            self.round, self.max_rounds, self.spent_usd, self.max_cost_usd
        ));
        for requirement in &self.requirements {
            let mark = if self.verified.contains(&requirement.id) {
                "[做到]"
            } else {
                "[没做到]"
            };
            lines.push(format!(
                "  {} {} {}",
                mark, requirement.id, requirement.text
            ));
        }
        if let Some(reason) = self.stop_reason {
            lines.push(format!("停止原因：{}", reason.label()));
        }
        lines.join("\n")
    }

    /// 结束时的逐条清单：每条要求 → 对应证据 → 做到/没做到。
    pub fn build_final_report(&self) -> String {
        let mut lines = vec![format!("目标：{}", self.objective)];
        let outcome = match self.status {
            GoalStatus::Completed => "状态：完成，全部要求都有证据通过。".to_string(),
            GoalStatus::Stopped => format!(
                "状态：已停止（{}）。",
                self.stop_reason
                    .map(GoalStopReason::label)
                    .unwrap_or("预算或进展限制")
            ),
            GoalStatus::Cancelled => "状态：已取消。".to_string(),
            _ => format!("状态：{}。", self.status.label()),
        };
        lines.push(outcome);
        lines.push(String::new());
        lines.push("逐条清单：".to_string());
        for (index, requirement) in self.requirements.iter().enumerate() {
            let passed = self.verified.contains(&requirement.id);
            let evidence = self
                .last_evidence
                .iter()
                .rev()
                .find(|item| item.requirement_id == requirement.id)
                .map(|item| item.detail.clone())
                .unwrap_or_else(|| "还没有证据".to_string());
            lines.push(format!(
                "{}. {} {} — 证据：{}",
                index + 1,
                if passed { "[做到]" } else { "[没做到]" },
                requirement.text,
                evidence
            ));
        }
        if !self.constraints.is_empty() {
            lines.push(format!("约束：{}", self.constraints.join("；")));
        }
        if !self.protected_violations.is_empty() {
            lines.push(format!(
                "受保护路径被改动，不算完成：{}",
                self.protected_violations.join("、")
            ));
        }
        if !self.all_requirements_passed() {
            let missing: Vec<&str> = self
                .requirements
                .iter()
                .filter(|requirement| !self.verified.contains(&requirement.id))
                .map(|requirement| requirement.text.as_str())
                .collect();
            if !missing.is_empty() {
                lines.push(format!("没做到：{}", missing.join("；")));
            }
            lines.push(match &self.stop_message {
                Some(message) => format!("下一步：{message}"),
                None => "下一步：按上面的证据继续做，或让用户决定是否调整目标。".to_string(),
            });
        }
        lines.join("\n")
    }
}

/// git 快照的指纹：HEAD 或已改文件列表变了，就说明这一轮动过文件。
pub fn goal_git_fingerprint(snapshot: &GoalGitSnapshot) -> String {
    format!(
        "{}|{}",
        snapshot.head.as_deref().unwrap_or_default(),
        snapshot.changed.join("\n")
    )
}

/// 环境/认证类错误的可读原因：缺凭据、密钥无效或模型不可用；普通错误返回 None。
pub fn environment_stop_message(
    provider: Option<&str>,
    configured: bool,
    error: Option<&str>,
) -> Option<String> {
    use kiana_core::provider_diagnostic::{FailureKind, diagnose};
    let name = provider.unwrap_or("当前");
    if let Some(error) = error {
        let diagnosis = diagnose(error);
        match diagnosis.kind {
            FailureKind::Auth => {
                return Some(format!(
                    "{name} 渠道 API 密钥无效或没有权限，请用 /login 重新填写。"
                ));
            }
            FailureKind::ModelOffline => {
                return Some(format!("{name} 渠道模型不可用：{}", diagnosis.explanation));
            }
            _ => {}
        }
    }
    if configured {
        return None;
    }
    Some(match provider {
        Some(provider) => format!("缺少 {provider} 渠道 API 密钥，可用 /login 配置。"),
        None => "还没有选择模型：请用 /model 选一个模型，或用 /login 配置渠道。".to_string(),
    })
}

/// Fold persisted goal updates in branch order.
pub fn fold(entries: &[SessionEntry]) -> SessionGoalState {
    fold_entries(entries.iter())
}

fn fold_entries<'a>(entries: impl Iterator<Item = &'a SessionEntry>) -> SessionGoalState {
    let mut state = SessionGoalState::default();
    for entry in entries {
        if let SessionEntry::Custom(custom) = entry {
            observe_entry(&mut state, &custom.custom_type, custom.data.as_ref());
        }
    }
    state
}

mod evidence;
mod objective;
mod protect;

pub use evidence::*;
pub use objective::*;
pub use protect::*;

#[cfg(test)]
mod tests;
