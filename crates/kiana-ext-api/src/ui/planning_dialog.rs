use super::PlanApprovalChoice;
use serde::{Deserialize, Serialize};

/// 一组按展示顺序提问的问题。
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AskUserRequest {
    pub questions: Vec<AskUserPromptQuestion>,
}

/// 带标题芯片的单选或多选问题。UI 会为每题追加 Other。
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AskUserPromptQuestion {
    pub question: String,
    pub header: String,
    pub options: Vec<AskUserPromptOption>,
    #[serde(default)]
    pub multi_select: bool,
}

/// 一个普通选项及其可选的说明。
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AskUserPromptOption {
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

/// 一道题的答案。Other 文本单独返回，选中下标只指向请求里的普通选项。
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AskUserPromptAnswer {
    pub selected_indices: Vec<usize>,
    pub other: Option<String>,
}

/// A plan review decision with optional user feedback for the next model request.
pub struct PlanReviewResponse {
    pub choice: PlanApprovalChoice,
    pub feedback: Option<String>,
}
