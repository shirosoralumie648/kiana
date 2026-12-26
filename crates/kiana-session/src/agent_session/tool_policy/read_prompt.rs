//! 只读工具区外审批的目录授权、用户提及标记与结果分类。

use super::*;
use kiana_ext_api::ui::{APPROVAL_PROMPT_CANCELLED_REASON, APPROVAL_UI_UNAVAILABLE_REASON};

pub(super) const UNAVAILABLE_TEXT: &str = "Permission prompt could not be shown: no interactive approval decision was received from the interface. The user did not reject this action.";
pub(super) const CANCELLED_TEXT: &str = "Permission check was cancelled before a decision was made (approval dialog dismissed or operation aborted). The user did not reject this action.";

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
    let message = match reason.as_deref().map(str::trim) {
        Some(reason) if !reason.is_empty() => format!("Permission denied by the user: {reason}"),
        _ => "Permission denied by the user.".to_string(),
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
                match decision {
                    ApprovalDecision::Reject { reason } => {
                        assert_eq!(reason.as_deref(), Some(message.as_str()));
                    }
                    other => panic!("unexpected decision: {other:?}"),
                }
                Some((source, message))
            }
            _ => None,
        }
    }

    #[test]
    fn cancelled_signal_overrides_directory_allow_choice() {
        let resolution = classify_outcome(
            PromptOutcome::Choice(Some(PermissionCardChoice::AllowReadDirectory)),
            true,
        );
        let (source, message) = denial(resolution).expect("cancelled signal must deny");
        assert_eq!(source, "prompt-cancelled");
        assert_eq!(message, CANCELLED_TEXT);
    }

    #[test]
    fn uncancelled_directory_allow_choice_still_grants_directory() {
        let resolution = classify_outcome(
            PromptOutcome::Choice(Some(PermissionCardChoice::AllowReadDirectory)),
            false,
        );
        assert!(matches!(
            resolution,
            PromptResolution::AllowSessionDirectory
        ));
    }
}
