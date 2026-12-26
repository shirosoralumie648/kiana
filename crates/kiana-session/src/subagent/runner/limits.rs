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
            if let Some(path) = path {
                if !files.iter().any(|seen| seen == path) {
                    files.push(path.to_string());
                }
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
    let prepare_next_turn: AgentPrepareNextTurnWithContextFn = Arc::new(
        move |_turn: kiana_agent_core::types::PrepareNextTurnContext,
              _signal: Option<CancellationToken>| {
            let runtime = Arc::clone(&turn_limit_runtime);
            let reminded = Arc::clone(&turn_limit_reminded);
            Box::pin(async move {
                if runtime.terminal().is_some() || reminded.load(Ordering::SeqCst) {
                    return None;
                }
                let max_turns = runtime
                    .max_turns()
                    .unwrap_or(crate::subagent::runtime::DEFAULT_MAX_TURNS);
                let remaining = u64::from(max_turns).saturating_sub(runtime.turns_used());
                if remaining == 0 || remaining > TURN_LIMIT_WARNING_REMAINING {
                    return None;
                }
                if reminded.swap(true, Ordering::SeqCst) {
                    return None;
                }
                Some(AgentLoopTurnUpdate {
                    messages: Some(vec![AgentMessage::Standard(Message::User(UserMessage {
                        role: UserRole::User,
                        content: UserContent::Text(format!(
                            "Turn limit warning: you have {remaining} of {max_turns} turns left. Wrap up now and return the findings you have gathered so far, including the files you read and anything you could not verify."
                        )),
                        timestamp: now_ms(),
                    }))]),
                    ..Default::default()
                })
            })
        },
    );
    (loop_guard, prepare_next_turn)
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
