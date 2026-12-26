//! 主对话与后台工作分开显示所需的投影类型。

use serde::{Deserialize, Serialize};

use crate::fleet::AgentStatus;

use super::WorkflowRunSummary;
use crate::projections::identity::{ExecutionIdentity, to_canonical_json};

/// 后台工作汇总的可知状态。读不到 Fleet 或断线时必须是 `Unknown`，不能当成 0 个。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BackgroundKnowledge {
    Known,
    Unknown,
}

/// 一条仍在运行或等待确认的后台工作，带 agent 与任务 id 供客户端直达。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct BackgroundWorkItem {
    pub agent_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub work_uid: Option<String>,
    pub role: String,
    pub status: AgentStatus,
    pub needs_approval: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub current_tool: Option<String>,
    pub elapsed_ms: u64,
    /// 距离父会话的层级；根为 0，子为 1，孙为 2。汇总时每个 agent 只出现一次。
    pub depth: u32,
}

/// Projection #4.1: 把“主对话能否继续聊”和下层仍在运行/等待确认的后台工作分开显示。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct BackgroundProjection {
    pub identity: ExecutionIdentity,
    /// 本次观测时间。
    pub observed_at_ms: u64,
    /// 最近一次成功确认后台状态的时间；断线后保留，绝不显示为 0。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_confirmed_at_ms: Option<u64>,
    pub knowledge: BackgroundKnowledge,
    /// 主对话当前这一轮是否已结束、可以继续发消息。
    pub can_continue: bool,
    pub main_turn_active: bool,
    /// 是否应把父会话保留在有活动的列表里。主对话进行中、后台仍有活动或状态未知时为真。
    pub keep_in_list: bool,
    /// 已知时为后台仍在跑的助手数；未知时为 `None`。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub running: Option<u32>,
    /// 已知时等待确认的助手数；未知时为 `None`。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub waiting_approval: Option<u32>,
    #[serde(default)]
    pub items: Vec<BackgroundWorkItem>,
    #[serde(default)]
    pub workflow_runs: Vec<WorkflowRunSummary>,
    /// 给列表直接显示的文案，例如“可继续聊 · 2 个助手在跑 · 1 个等你确认”。
    pub summary: String,
}

impl BackgroundProjection {
    pub fn to_canonical_json(&self) -> Result<String, serde_json::Error> {
        to_canonical_json(self)
    }
}
