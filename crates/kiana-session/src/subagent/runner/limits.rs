//! 子助手的防死循环、轮数上限提醒与空结果收尾辅助。

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use kiana_agent_core::types::{AgentLoopTurnUpdate, AgentMessage};
use kiana_agent_core::{AgentPrepareNextTurnWithContextFn, LoopGuard};
use kiana_ai::types::{
    AssistantContentBlock, AssistantMessage, JsonValue, Message, UserContent, UserMessage, UserRole,
};
use tokio_util::sync::CancellationToken;

use crate::subagent::result::SubagentStopReason;
use crate::subagent::runtime::SubagentRuntime;
use crate::subagent::yield_tool::YieldAssembler;

/// 最后一句为空时追问一次结论的提示词。
pub(super) const EMPTY_ANSWER_RETRY_PROMPT: &str = "Your previous reply did not contain a final answer. Return a concise conclusion now using only what you have already found; do not call tools.";
/// 空结果错误里最多列出多少个读过的文件。
const MAX_REPORTED_READ_FILES: usize = 10;
/// 接近轮数上限时提醒助手收尾的剩余轮数阈值。
const TURN_LIMIT_WARNING_REMAINING: u64 = 2;

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_millis() as i64)
        .unwrap_or(0)
}

/// 空结果失败时的诊断：执行步数、轮数以及读过的文件（去重限量）。
pub(super) fn empty_answer_error(runtime: &SubagentRuntime) -> String {
    let messages = runtime.messages();
    let mut steps = 0usize;
    let mut files: Vec<String> = Vec::new();
    for message in &messages {
        let Some(assistant) = message.as_assistant() else {
            continue;
        };
        for block in &assistant.content {
            let AssistantContentBlock::ToolCall(call) = block else {
                continue;
            };
            steps += 1;
            let name = call.name.to_ascii_lowercase();
            if !matches!(
                name.as_str(),
                "read" | "read_file" | "readfile" | "read-file"
            ) {
                continue;
            }
            let path = ["path", "file_path", "filePath", "file", "filepath"]
                .into_iter()
                .find_map(|key| call.arguments.get(key).and_then(JsonValue::as_str));
            if let Some(path) = path
                && !files.iter().any(|seen| seen == path)
            {
                files.push(path.to_string());
            }
        }
    }
    let files = if files.is_empty() {
        "none".to_string()
    } else {
        let mut listed = files
            .iter()
            .take(MAX_REPORTED_READ_FILES)
            .cloned()
            .collect::<Vec<_>>()
            .join(", ");
        if files.len() > MAX_REPORTED_READ_FILES {
            listed.push_str(", ...");
        }
        listed
    };
    format!(
        "子助手没有给出结果（no final answer）: turns={}, steps={steps}, files read: {files}",
        runtime.turns_used()
    )
}

/// 每个子助手新建独立 `LoopGuard`（不共享父句柄）：配置继承父会话，父无配置时用默认；
/// 同时构造接近轮数上限时提醒收尾的回调（只提醒一次，`maxTurns = 1` 时不会触发）。
pub(super) fn loop_guard_and_turn_reminder(
    runtime: &Arc<SubagentRuntime>,
) -> (
    Arc<std::sync::Mutex<LoopGuard>>,
    AgentPrepareNextTurnWithContextFn,
) {
    let loop_guard = Arc::new(std::sync::Mutex::new(LoopGuard::new(
        runtime.parent().loop_guard.clone().unwrap_or_default(),
    )));
    let turn_limit_reminded = Arc::new(AtomicBool::new(false));
    let turn_limit_runtime = Arc::clone(runtime);
    let token_limit_reminded = Arc::new(AtomicBool::new(false));
    let prepare_next_turn: AgentPrepareNextTurnWithContextFn = Arc::new(
        move |_turn: kiana_agent_core::types::PrepareNextTurnContext,
              signal: Option<CancellationToken>| {
            let runtime = Arc::clone(&turn_limit_runtime);
            let reminded = Arc::clone(&turn_limit_reminded);
            let token_reminded = Arc::clone(&token_limit_reminded);
            Box::pin(async move {
                if runtime.terminal().is_some() {
                    return None;
                }
                if turn_will_stop(&runtime, signal.as_ref()) {
                    return None;
                }
                let mut messages = Vec::new();
                if let Some(inbox) = runtime.follow_up() {
                    for text in inbox.drain() {
                        messages.push(AgentMessage::Standard(Message::User(UserMessage {
                            role: UserRole::User,
                            content: UserContent::Text(text),
                            timestamp: now_ms(),
                        })));
                    }
                }
                if !reminded.load(Ordering::SeqCst) {
                    let max_turns = runtime
                        .max_turns()
                        .unwrap_or(crate::subagent::runtime::DEFAULT_MAX_TURNS);
                    let remaining = u64::from(max_turns).saturating_sub(runtime.turns_used());
                    if remaining != 0
                        && remaining <= TURN_LIMIT_WARNING_REMAINING
                        && !reminded.swap(true, Ordering::SeqCst)
                    {
                        messages.push(AgentMessage::Standard(Message::User(UserMessage {
                            role: UserRole::User,
                            content: UserContent::Text(format!(
                                "Turn limit warning: you have {remaining} of {max_turns} turns left. Wrap up now and return the findings you have gathered so far, including the files you read and anything you could not verify."
                            )),
                            timestamp: now_ms(),
                        })));
                    }
                }
                if should_warn_token_budget(
                    runtime.budget().remaining(),
                    runtime.budget().used(),
                    runtime.turns_used(),
                ) && !token_reminded.swap(true, Ordering::SeqCst)
                {
                    messages.push(AgentMessage::Standard(Message::User(UserMessage {
                        role: UserRole::User,
                        content: UserContent::Text(
                            token_limit_reminder(&runtime.options).to_string(),
                        ),
                        timestamp: now_ms(),
                    })));
                }
                if messages.is_empty() {
                    return None;
                }
                Some(AgentLoopTurnUpdate {
                    messages: Some(messages),
                    ..Default::default()
                })
            })
        },
    );
    (loop_guard, prepare_next_turn)
}

fn token_limit_reminder(options: &crate::subagent::SubagentRuntimeOptions) -> &'static str {
    if options.pm_assignment
        && options.acceptance_criteria.iter().any(|criterion| {
            matches!(
                crate::acceptance::criterion_target(criterion),
                Some((crate::acceptance::AcceptanceFamily::TestsPassed, _, _))
            )
        })
    {
        "Token budget is running low. Reserve time and tokens for a short final reply. If they fit, run only pending, already authorized tests_passed checks first. Never repeat completed checks for the current revision. Report changes and anything unverified. No automatic budget increase."
    } else {
        "Token budget is running low. Wrap up now: explain what you have done and what remains unverified. Do not call more tools unless essential. The limit will not be increased automatically."
    }
}

// Estimate only from observed usage, never change the hard cap. A sudden large
// request can still exhaust the budget before this warning can be delivered.
fn should_warn_token_budget(remaining: Option<u64>, used: u64, turns: u64) -> bool {
    let Some(remaining) = remaining else {
        return false;
    };
    if remaining == 0 || used == 0 || turns == 0 {
        return false;
    }
    let average = used / turns + u64::from(used % turns != 0);
    remaining <= average.saturating_mul(2)
}

/// 这一轮准备完之后是否马上会被中止（abort 或墙钟 deadline 已到）。那种情况下
/// `prepare_turn` 会丢弃刚 drain 出来的消息，所以这时不 drain，把要求留在 inbox。
fn turn_will_stop(runtime: &SubagentRuntime, signal: Option<&CancellationToken>) -> bool {
    if signal.is_some_and(CancellationToken::is_cancelled) {
        return true;
    }
    runtime
        .parent()
        .shared_budget
        .as_ref()
        .is_some_and(|budget| {
            budget
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .remaining_wall_clock()
                .is_some_and(|remaining| remaining.is_zero())
        })
}

fn take_follow_up(runtime: &SubagentRuntime) -> Option<String> {
    let messages = runtime.follow_up()?.drain();
    if messages.is_empty() {
        None
    } else {
        Some(messages.join("\n\n"))
    }
}

/// 新 Run 的首轮（stop-hook 重跑、空答案重试等）把 inbox 里的追加要求接到 prompt 后面。
pub(super) fn append_follow_up(runtime: &SubagentRuntime, prompt: &mut String) {
    if let Some(text) = take_follow_up(runtime) {
        prompt.push_str("\n\n");
        prompt.push_str(&text);
    }
}

/// 最后一步回答之后到达的追加要求：把它当作下一轮的 prompt，再跑一轮。
pub(super) fn continue_with_follow_up(runtime: &SubagentRuntime, prompt: &mut String) -> bool {
    let Some(text) = take_follow_up(runtime) else {
        return false;
    };
    *prompt = text;
    true
}

/// 模型错误写入终态；防死循环硬停（`loopDetected`）记为 `loop_capped`。
pub(super) fn fail_model_error(
    runtime: &SubagentRuntime,
    last_assistant: Option<&AssistantMessage>,
) {
    let loop_detected = last_assistant
        .is_some_and(|message| message.raw_stop_reason.as_deref() == Some("loopDetected"));
    let error = last_assistant
        .and_then(|message| message.error_message.clone())
        .unwrap_or_else(|| {
            if loop_detected {
                "loop detected by loop guard".to_string()
            } else {
                "model error".to_string()
            }
        });
    if loop_detected {
        runtime.fail_with_stop_reason(error, SubagentStopReason::LoopCapped);
    } else {
        runtime.fail(error);
    }
}

/// 成功收尾的结果：空结果首次先追问，仍为空则失败。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum SuccessAction {
    RetryEmpty,
    Done,
}

/// 收尾成功结果：优先 yield JSON，其次最后一条非空 assistant 文本；
/// 两者都没有时追问一次，仍为空写 `error` + 诊断。
pub(super) fn finish_success(
    runtime: &SubagentRuntime,
    output: &Option<JsonValue>,
    last_text: Option<&str>,
    retried: &mut bool,
) -> SuccessAction {
    if output.is_some() || last_text.is_some() {
        let result = output
            .as_ref()
            .map(encode_json)
            .or_else(|| last_text.map(str::to_string))
            .unwrap_or_default();
        runtime.complete(result);
        SuccessAction::Done
    } else if !*retried {
        *retried = true;
        SuccessAction::RetryEmpty
    } else {
        runtime.fail_with_stop_reason(empty_answer_error(runtime), SubagentStopReason::Error);
        SuccessAction::Done
    }
}

/// 校验候选终态的 yield 输出。未提交过可接受的输出时，保留正文回退。
pub(super) fn finish_yield(
    assembler: Option<&std::sync::Mutex<YieldAssembler>>,
) -> Result<Option<JsonValue>, String> {
    let Some(assembler) = assembler else {
        return Ok(None);
    };
    let mut assembler = assembler
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if assembler.values().is_empty() && !assembler.accepted() {
        if assembler.attempted() && assembler.attempts_exhausted() {
            return Err(
                "yield schema validation failed: no submission was accepted before retries were exhausted"
                    .to_string(),
            );
        }
        return Ok(None);
    }
    // 已接受的空对象也需要通过最终校验，以便识别缺失的必填字段。
    assembler
        .finish()
        .map(|finished| Some(finished.output))
        .map_err(|error| error.to_string())
}

/// JSON 文本输出统一走 `kiana-json`：数字格式与键序必须复刻 `JSON.stringify`。
fn encode_json(value: &JsonValue) -> String {
    kiana_json::stringify(&kiana_json::normalize_numbers(value.clone()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::subagent::follow_up::FollowUpInbox;
    use crate::subagent::{SubagentParentContext, SubagentRuntimeOptions, ToolPool};

    #[test]
    fn warns_from_observed_usage_without_changing_the_cap() {
        assert!(should_warn_token_budget(Some(8_000), 12_000, 3));
        assert!(!should_warn_token_budget(Some(8_001), 12_000, 3));
        assert!(!should_warn_token_budget(None, 12_000, 3));
        assert!(!should_warn_token_budget(Some(0), 12_000, 3));
        assert!(!should_warn_token_budget(Some(100), 0, 0));
    }

    #[test]
    fn only_work_with_a_test_contract_gets_the_verification_reminder() {
        let mut options = SubagentRuntimeOptions {
            acceptance_criteria: vec!["tests_passed:pytest -q".into()],
            ..Default::default()
        };
        let ordinary = token_limit_reminder(&options);
        assert!(ordinary.contains("Do not call more tools unless essential"));
        options.pm_assignment = true;
        let work = token_limit_reminder(&options);
        assert!(work.contains("already authorized tests_passed"));
        assert!(work.contains("Never repeat completed checks"));
        assert!(work.contains("anything unverified"));
        assert!(!work.contains("pytest"));
        for criterion in ["file:a exists", "tests_passed:", "some tests_passed:pytest"] {
            options.acceptance_criteria = vec![criterion.into()];
            assert_eq!(token_limit_reminder(&options), ordinary);
        }
    }

    fn runtime_with_inbox(inbox: Arc<FollowUpInbox>) -> Arc<SubagentRuntime> {
        let definition = crate::agent_definition::builtin_agent_definitions()
            .into_iter()
            .find(|definition| definition.name == "general-purpose")
            .expect("general-purpose");
        let parent = SubagentParentContext::new(
            "parent-session",
            std::env::temp_dir(),
            ToolPool::new(Vec::new()),
        );
        Arc::new(
            SubagentRuntime::prepare(
                definition,
                parent,
                SubagentRuntimeOptions {
                    follow_up: Some(inbox),
                    ..Default::default()
                },
            )
            .expect("prepare"),
        )
    }

    #[test]
    fn append_follow_up_adds_pending_messages_to_the_prompt() {
        let inbox = Arc::new(FollowUpInbox::new());
        inbox.push("第一条".into(), 1);
        inbox.push("第二条".into(), 2);
        let runtime = runtime_with_inbox(Arc::clone(&inbox));
        let mut prompt = "原来的提示".to_string();
        append_follow_up(&runtime, &mut prompt);
        assert!(prompt.starts_with("原来的提示"), "{prompt}");
        assert!(prompt.contains("第一条"), "{prompt}");
        assert!(prompt.contains("第二条"), "{prompt}");
        assert!(inbox.drain().is_empty());
    }

    #[test]
    fn continue_with_follow_up_uses_the_message_as_the_next_prompt() {
        let inbox = Arc::new(FollowUpInbox::new());
        inbox.push("接着做".into(), 1);
        let runtime = runtime_with_inbox(Arc::clone(&inbox));
        let mut prompt = "原来的提示".to_string();
        assert!(continue_with_follow_up(&runtime, &mut prompt));
        assert_eq!(prompt, "接着做");
        assert!(!continue_with_follow_up(&runtime, &mut prompt));
    }

    #[test]
    fn a_cancelled_turn_does_not_drain_the_inbox() {
        let inbox = Arc::new(FollowUpInbox::new());
        inbox.push("留着".into(), 1);
        let runtime = runtime_with_inbox(Arc::clone(&inbox));
        let cancel = CancellationToken::new();
        cancel.cancel();
        assert!(turn_will_stop(&runtime, Some(&cancel)));
        assert!(!turn_will_stop(&runtime, None));
        assert_eq!(inbox.delivered(), 0);
        assert_eq!(inbox.drain().len(), 1);
    }
}
