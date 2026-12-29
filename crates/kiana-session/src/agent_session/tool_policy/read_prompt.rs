//! 只读工具区外审批的目录授权、用户提及标记与结果分类。

use super::*;
use kiana_ext_api::ui::{APPROVAL_PROMPT_CANCELLED_REASON, APPROVAL_UI_UNAVAILABLE_REASON};

pub(super) const UNAVAILABLE_TEXT: &str = "Permission prompt could not be shown: no interactive approval decision was received from the interface. The user did not reject this action.";
pub(super) const CANCELLED_TEXT: &str = "Permission check was cancelled before a decision was made (approval dialog dismissed or operation aborted). The user did not reject this action.";

/// 返回给 core 的内部前缀：带它的拒绝结果表示「本轮停下」。
/// 只出现在最终工具结果里，不进入事件、审计或 hook。
pub(super) const STOP_TURN_MARKER: &str = "\0kiana-stop-turn\0";

/// Private scheduler envelope; the enclosed model text is never changed.
pub(super) fn mark_user_denial(
    message: String,
    step: Option<usize>,
    reason: Option<&str>,
    stop_turn: bool,
    scheduled: bool,
) -> String {
    if !scheduled {
        return message;
    }
    let reason = reason.unwrap_or("");
    format!(
        "\0kiana-user-denial-v1\0{}\0{}\0{}\0{}{}",
        step.unwrap_or(0),
        reason.len(),
        u8::from(stop_turn),
        reason,
        message
    )
}

pub(super) fn mark_stop_turn(message: String) -> String {
    format!("{STOP_TURN_MARKER}{message}")
}

/// 直接拒绝或写了理由的拒绝给模型看的说明：保留原拒绝前缀，写清拒绝了什么、
/// 不要换个工具做同一件事、不确定就问，以及用户写的理由或停本轮的状态。
pub(super) fn user_denial_text(
    request: &PermissionRequest,
    reason: Option<&str>,
    stop_turn: bool,
    continue_after_reject: bool,
    step: Option<usize>,
) -> String {
    let mut message = match reason {
        Some(reason) => format!("Permission denied by the user: {reason}"),
        None => "Permission denied by the user.".to_string(),
    };
    message.push_str("\n\nThe user rejected this action:\n");
    message.push_str(&request.approval_summary());
    message.push_str(
        "\nDo not try to accomplish the same thing with a different tool or different arguments. If you are not sure what the user wants, ask the user instead.",
    );
    match reason {
        Some(reason) => {
            message.push_str(&format!(
                "\nThe user gave this reason: {reason}\nAdjust your plan according to the user's reason and continue."
            ));
        }
        None if stop_turn => {
            let step = step.unwrap_or(1);
            message.push_str(&format!(
                "\nThe user rejected this action without writing a reason. 本轮已停止，停在第 {step} 步（{}）。This turn has stopped at step {step}; wait for the user's next instruction.",
                request.tool_name
            ));
        }
        None if continue_after_reject => {
            message.push_str(
                "\nThe user rejected this action without writing a reason. Stop this turn or ask the user what to do instead; do not continue on your own.",
            );
        }
        None => {
            message.push_str(
                "\nThe user rejected this action without writing a reason. Wait for the user's next instruction.",
            );
        }
    }
    message
}

impl Core {
    /// 记录本批里被用户拒绝的调用，返回它在 assistant 消息中的 1-based 步骤序号。
    /// 找不到当前批次或调用不在本批里时不记录，返回 `None`。
    pub(super) fn record_user_rejection(
        &self,
        tool_call_id: Option<&str>,
        tool_name: &str,
    ) -> Option<usize> {
        let tool_call_id = tool_call_id?;
        let mut state = lock(&self.invocation);
        let batch = state.current_batch.clone()?;
        let position = batch
            .tool_call_ids
            .iter()
            .position(|id| id == tool_call_id)?;
        let step = position + 1;
        let replace = match &state.rejected_batch {
            Some(existing) => existing.key != batch || step < existing.step,
            None => true,
        };
        if replace {
            state.rejected_batch = Some(structured_output::RejectedToolBatch {
                key: batch,
                tool_call_id: tool_call_id.to_owned(),
                tool_name: tool_name.to_owned(),
                step,
            });
        }
        Some(step)
    }
}

pub(super) enum PromptOutcome {
    Choice(Option<PermissionCardChoice>),
    Cancelled,
}

pub(super) enum PromptResolution {
    AllowOnce,
    AllowSessionDirectory,
    Persist(ApprovalDecision, Option<String>),
    Deny {
        source: &'static str,
        message: String,
        decision: ApprovalDecision,
    },
}

pub(super) fn directory_offer(
    request: &PermissionRequest,
    engine: &PermissionEngine,
) -> Option<String> {
    if !engine.approval_can_persist(request) {
        return None;
    }
    request
        .session_read_directory()
        .map(|root| root.display().to_string())
}

pub(super) fn mentioned_in_user_input(core: &Core, request: &PermissionRequest) -> bool {
    if !matches!(request.tool_name.as_str(), "read" | "grep" | "find" | "ls") {
        return false;
    }
    let text = core.with_session(|manager| {
        manager
            .get_branch(None)
            .into_iter()
            .rev()
            .filter_map(|entry| entry.message().cloned())
            .find_map(|msg| match msg {
                AgentMessage::Standard(Message::User(user)) => match user.content {
                    UserContent::Text(text) => Some(text),
                    UserContent::Blocks(blocks) => Some(
                        blocks
                            .into_iter()
                            .filter_map(|b| match b {
                                UserContentBlock::Text(t) => Some(t.text.as_str().to_owned()),
                                _ => None,
                            })
                            .collect::<Vec<_>>()
                            .join("\n"),
                    ),
                },
                _ => None,
            })
    });
    let Some(text) = text.filter(|t| !t.trim().is_empty()) else {
        return false;
    };
    let mut candidates: Vec<String> = request
        .paths
        .iter()
        .map(|p| p.to_string_lossy().into_owned())
        .collect();
    for key in ["path", "file_path", "filePath"] {
        if let Some(raw) = request.args.get(key).and_then(|v| v.as_str()) {
            candidates.push(raw.trim().to_owned());
        }
    }
    candidates
        .iter()
        .filter(|c| c.chars().count() >= 2)
        .any(|c| text.contains(c.as_str()))
}

fn user_reject(reason: Option<String>) -> PromptResolution {
    let reason = reason
        .map(|reason| reason.trim().to_owned())
        .filter(|reason| !reason.is_empty());
    let message = match reason.as_deref() {
        Some(reason) => format!("Permission denied by the user: {reason}"),
        None => "Permission denied by the user.".to_string(),
    };
    let decision = ApprovalDecision::Reject { reason };
    PromptResolution::Deny {
        source: "user-reject",
        message,
        decision,
    }
}

fn non_user_deny(source: &'static str, text: &str) -> PromptResolution {
    let message = text.to_string();
    let decision = ApprovalDecision::Reject {
        reason: Some(message.clone()),
    };
    PromptResolution::Deny {
        source,
        message,
        decision,
    }
}

pub(super) fn classify_outcome(outcome: PromptOutcome, signal_cancelled: bool) -> PromptResolution {
    match outcome {
        PromptOutcome::Cancelled => non_user_deny("prompt-cancelled", CANCELLED_TEXT),
        PromptOutcome::Choice(None) => {
            if signal_cancelled {
                non_user_deny("prompt-cancelled", CANCELLED_TEXT)
            } else {
                non_user_deny("approval-ui-unavailable", UNAVAILABLE_TEXT)
            }
        }
        PromptOutcome::Choice(Some(choice)) => match choice {
            PermissionCardChoice::AllowReadDirectory => {
                if signal_cancelled {
                    return non_user_deny("prompt-cancelled", CANCELLED_TEXT);
                }
                PromptResolution::AllowSessionDirectory
            }
            PermissionCardChoice::Reject { reason } => {
                if reason.as_deref() == Some(APPROVAL_UI_UNAVAILABLE_REASON) {
                    if signal_cancelled {
                        non_user_deny("prompt-cancelled", CANCELLED_TEXT)
                    } else {
                        non_user_deny("approval-ui-unavailable", UNAVAILABLE_TEXT)
                    }
                } else if reason.as_deref() == Some(APPROVAL_PROMPT_CANCELLED_REASON) {
                    non_user_deny("prompt-cancelled", CANCELLED_TEXT)
                } else {
                    user_reject(reason)
                }
            }
            other => {
                if signal_cancelled {
                    return non_user_deny("prompt-cancelled", CANCELLED_TEXT);
                }
                let prefix = match &other {
                    PermissionCardChoice::AllowSessionPrefix(value) => Some(value.clone()),
                    _ => None,
                };
                let decision = permission_card_choice_to_decision(other);
                match decision {
                    ApprovalDecision::AllowOnce => PromptResolution::AllowOnce,
                    other => PromptResolution::Persist(other, prefix),
                }
            }
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn denial(resolution: PromptResolution) -> Option<(&'static str, String)> {
        match resolution {
            PromptResolution::Deny {
                source,
                message,
                decision,
            } => {
                let expected = ApprovalDecision::Reject {
                    reason: Some(message.clone()),
                };
                assert_eq!(decision, expected);
                Some((source, message))
            }
            _ => None,
        }
    }

    #[test]
    fn directory_allow_choice_respects_cancelled_signal() {
        let allow = || PromptOutcome::Choice(Some(PermissionCardChoice::AllowReadDirectory));
        let cancelled = classify_outcome(allow(), true);
        let (source, message) = denial(cancelled).expect("cancelled signal must deny");
        assert_eq!(source, "prompt-cancelled");
        assert_eq!(message, CANCELLED_TEXT);
        assert!(matches!(
            classify_outcome(allow(), false),
            PromptResolution::AllowSessionDirectory
        ));
    }

    fn bash_request() -> PermissionRequest {
        PermissionRequest::from_tool_call(
            "bash",
            &serde_json::json!({"command": "echo hi > out.txt"}),
            "/workspace",
        )
    }

    #[test]
    fn direct_reject_without_reason_is_user_reject_not_cancelled() {
        let resolution = classify_outcome(
            PromptOutcome::Choice(Some(PermissionCardChoice::Reject { reason: None })),
            false,
        );
        match resolution {
            PromptResolution::Deny {
                source,
                message,
                decision,
            } => {
                assert_eq!(source, "user-reject");
                assert_eq!(message, "Permission denied by the user.");
                assert_eq!(decision, ApprovalDecision::Reject { reason: None });
            }
            _ => panic!("direct reject must deny"),
        }
    }

    #[test]
    fn reject_with_blank_reason_is_treated_as_direct_reject() {
        let resolution = classify_outcome(
            PromptOutcome::Choice(Some(PermissionCardChoice::Reject {
                reason: Some("   ".to_string()),
            })),
            false,
        );
        let PromptResolution::Deny {
            source, decision, ..
        } = resolution
        else {
            panic!("blank reason reject must deny");
        };
        assert_eq!(source, "user-reject");
        assert_eq!(decision, ApprovalDecision::Reject { reason: None });
    }

    #[test]
    fn reject_with_reason_keeps_trimmed_reason() {
        let resolution = classify_outcome(
            PromptOutcome::Choice(Some(PermissionCardChoice::Reject {
                reason: Some(" 改用回收站 ".to_string()),
            })),
            false,
        );
        match resolution {
            PromptResolution::Deny {
                source,
                message,
                decision,
            } => {
                assert_eq!(source, "user-reject");
                assert_eq!(message, "Permission denied by the user: 改用回收站");
                assert_eq!(
                    decision,
                    ApprovalDecision::Reject {
                        reason: Some("改用回收站".to_string())
                    }
                );
            }
            _ => panic!("reason reject must deny"),
        }
    }

    #[test]
    fn denial_text_lists_what_was_rejected_and_forbids_workaround() {
        let request = bash_request();
        let text = user_denial_text(&request, None, true, false, Some(2));
        assert!(text.starts_with("Permission denied by the user."));
        assert!(text.contains(&request.approval_summary()));
        assert!(text.contains("Do not try to accomplish the same thing with a different tool"));
        assert!(text.contains("ask the user instead"));
        assert!(text.contains("本轮已停止，停在第 2 步（bash）"));
        assert!(!text.contains("The user gave this reason"));
    }

    #[test]
    fn denial_text_with_reason_asks_model_to_adjust_and_continue() {
        let request = bash_request();
        let text = user_denial_text(&request, Some("改用回收站"), false, false, Some(1));
        assert!(text.starts_with("Permission denied by the user: 改用回收站"));
        assert!(text.contains("The user gave this reason: 改用回收站"));
        assert!(text.contains("Adjust your plan according to the user's reason and continue."));
        assert!(!text.contains("本轮已停止"));
    }

    #[test]
    fn denial_text_when_continue_after_reject_is_on_asks_model_to_stop_or_ask() {
        let request = bash_request();
        let text = user_denial_text(&request, None, false, true, Some(1));
        assert!(text.starts_with("Permission denied by the user."));
        assert!(text.contains("Stop this turn or ask the user what to do instead"));
        assert!(!text.contains("本轮已停止"));
    }

    #[test]
    fn stop_turn_marker_prefixes_only_the_final_reason() {
        let marked = mark_stop_turn("Permission denied by the user.".to_string());
        assert_eq!(
            marked,
            format!("{STOP_TURN_MARKER}Permission denied by the user.")
        );
        assert!(marked.ends_with("Permission denied by the user."));
    }
}
