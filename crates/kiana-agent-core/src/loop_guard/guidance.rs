//! 按循环检测器类型生成干预提示，分别引导模型停止重复动作或尝试可核验的替代步骤。

use super::LoopDetectorKind;

impl LoopDetectorKind {
    pub(super) fn reminder(self) -> &'static str {
        match self {
            Self::ConsecutiveToolCalls => {
                "Use the result you already have. Retry only after changing an argument that can affect the outcome, or choose another approach."
            }
            Self::GlobalRepeatedToolCalls => {
                "Review earlier results for this call before adding it back to the plan. Choose a different step that advances the task."
            }
            Self::AlternatingToolCalls => {
                "Review the results of both calls and drop the step that adds no new information. If neither call can advance the task, explain the blocker and ask for guidance."
            }
            Self::ReadFileLoop => {
                "Use the file content already in context. Search for a specific symbol, read a new range, or proceed with the edit."
            }
            Self::ShellStagnation => {
                "Stop polling this command. Check why the expected state has not changed, or report the blocker."
            }
            Self::ActionStagnation => {
                "Check what must change for this action to succeed. Use a different operation if the repeated result provides no new information."
            }
            Self::InvalidArgumentRepeat => {
                "Check the tool's required fields and parameter types. Correct the arguments before calling it again."
            }
            Self::ExecutionFailureRepeat => {
                "Read the error and address its cause before retrying. If you cannot fix it, try another approach or report the blocker."
            }
            Self::RepeatedThought => {
                "Take a concrete step that tests a new assumption. If you are blocked, summarize what you know and ask for the missing information."
            }
            Self::ContentChanting => {
                "Continue from the last new point. End with a concise answer if the repeated text adds no information."
            }
            Self::LongCycleRepetition => {
                "Keep the first version of the section. Add any missing information once, then conclude or ask what to address next."
            }
            Self::TurnToolCallLimit => {
                "Run a smaller group of essential calls and review their results before planning more work."
            }
        }
    }

    pub(super) fn recovery(self) -> &'static str {
        match self {
            Self::ConsecutiveToolCalls
            | Self::GlobalRepeatedToolCalls
            | Self::AlternatingToolCalls => {
                "Send a follow-up asking for a different tool or approach to the next step."
            }
            Self::ReadFileLoop => {
                "Send a follow-up with the symbol or line range to inspect, or specify the edit to make."
            }
            Self::ShellStagnation | Self::ActionStagnation => {
                "Send a follow-up asking to diagnose what is blocking progress before attempting the action again."
            }
            Self::InvalidArgumentRepeat => {
                "Send a follow-up with the missing or corrected tool parameters, or ask to use another tool."
            }
            Self::ExecutionFailureRepeat => {
                "Resolve the reported error and send a follow-up to retry, or ask for an alternative that avoids the failing operation."
            }
            Self::RepeatedThought => {
                "Send a follow-up with a concrete next step or the information needed to proceed."
            }
            Self::ContentChanting | Self::LongCycleRepetition => {
                "Send a follow-up asking to continue from the last useful point or to summarize in a short answer."
            }
            Self::TurnToolCallLimit => {
                "Send a follow-up that narrows the task to one smaller batch of tool calls."
            }
        }
    }
}
