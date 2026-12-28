use super::PlanApprovalChoice;
use serde::{Deserialize, Serialize};

/// 一组按展示顺序提问的问题。
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AskUserRequest {
    /// 要依次向用户展示的问题；顺序即展示顺序。
    pub questions: Vec<AskUserPromptQuestion>,
    /// 默认模式的问题不等待回答，挂起后先按默认继续；UI 收到后不能弹模态框。
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub pending: bool,
}

/// 带标题芯片的单选或多选问题。UI 会为每题追加 Other。
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AskUserPromptQuestion {
    /// 向用户展示的问题正文。
    pub question: String,
    /// 显示在问题旁边的短标题芯片。
    pub header: String,
    /// 可选的普通选项；UI 会在末尾自动追加 Other。
    pub options: Vec<AskUserPromptOption>,
    /// 是否允许多选；默认单选。
    #[serde(default)]
    pub multi_select: bool,
}

/// 一个普通选项及其可选的说明。
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AskUserPromptOption {
    /// 选项的显示文本。
    pub label: String,
    /// 选项的补充说明；缺省时不显示。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

/// 一道题的答案。Other 文本单独返回，选中下标只指向请求里的普通选项。
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AskUserPromptAnswer {
    /// 选中的普通选项在 `options` 中的下标；不含 Other。
    pub selected_indices: Vec<usize>,
    /// 用户在 Other 中填写的文本；没填时为 `None`。
    pub other: Option<String>,
}

/// A plan review decision with optional user feedback for the next model request.
pub struct PlanReviewResponse {
    /// 用户对计划的审批决定。
    pub choice: PlanApprovalChoice,
    /// 用户对计划给出的修改意见；没有时为 `None`。
    pub feedback: Option<String>,
}
