//! 默认模式提问的挂起记录与迟答通道。
//!
//! 默认模式的 `AskUserQuestion` 不等待用户：先按默认值继续，把问题挂起来。
//! 用户之后回答时，与默认一致就移除记录；不一致就把回答与默认的差异
//! 作为一条 custom message 送回会话，让模型按用户回答修改。

use std::sync::atomic::{AtomicU64, Ordering};

use kiana_ext_api::ui::{AskUserPromptAnswer, AskUserPromptQuestion};
use kiana_session_core::messages::{CustomMessage, CustomRole};
use serde_json::{Value, json};
use tokio::sync::Notify;
use tokio_util::sync::CancellationToken;

use super::*;

/// 最多同时挂起多少条默认模式提问；超出时丢掉最早的一条。
pub const MAX_PENDING_QUESTIONS: usize = 16;

/// 默认模式下挂起的一条提问。
#[derive(Clone, Debug)]
pub struct PendingQuestion {
    /// 挂起提问的 id；回答时用它定位。
    pub id: String,
    pub questions: Vec<AskUserPromptQuestion>,
    /// 与 `questions` 一一对应的默认答案。
    pub defaults: Vec<AskUserPromptAnswer>,
    /// 挂起时刻（Unix 毫秒）。
    pub created_at_ms: i64,
    /// 挂起时的会话分支锚点，用来丢弃迟到的回答。
    pub(crate) scope: (String, Option<String>),
    /// 取消时通知等待迟答的监听任务退出（回答或淘汰都会触发）。
    pub(crate) cancel: CancellationToken,
}

/// `answer_pending_question` 的结果。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PendingQuestionOutcome {
    /// 用户回答与默认一致：记录已移除，不需要再做任何事。
    MatchesDefault,
    /// 用户回答与默认不同：记录已移除，已把差异送回会话。
    Changed,
    /// 记录属于别的会话或分支，回答已丢弃。
    Stale,
    /// 没有这个 id 的挂起记录。
    NotFound,
}

/// 默认模式提问的共享状态：挂起记录、监听任务、通知限流窗口与唤醒信号。
#[derive(Default)]
pub(crate) struct PendingState {
    pub(super) questions: Mutex<Vec<PendingQuestion>>,
    pub(super) listeners: Mutex<HashMap<String, tokio::task::JoinHandle<()>>>,
    pub(super) notice_sent: Mutex<Vec<std::time::Instant>>,
    pub(super) steering: Notify,
}

static NEXT_PENDING_ID: AtomicU64 = AtomicU64::new(1);

/// 挂起时所在会话分支的身份：会话 id 与当前叶子。
pub(super) fn question_scope(core: &Core) -> (String, Option<String>) {
    core.with_session(|session| {
        (
            session.get_session_id().to_owned(),
            session.get_leaf_id().map(str::to_owned),
        )
    })
}

/// 将默认提问绑定到发起它的助手调用，而不是执行期间可能前移的叶子。
/// 直接调用工具时没有助手条目，保持以当前叶子为锚点。
fn question_scope_for_call(core: &Core, tool_call_id: &str) -> Option<(String, Option<String>)> {
    let Some(scope) = kiana_agent_core::agent_loop::ToolExecutionScope::current() else {
        return Some(question_scope(core));
    };
    let Some(assistant) = scope.model_assistant().cloned() else {
        return Some(question_scope(core));
    };
    if scope.tool_call_id() != tool_call_id {
        return None;
    }
    let message = kiana_agent_core::types::AgentMessage::Standard(
        kiana_ai::types::Message::Assistant(assistant.clone()),
    );
    let anchor = core.find_persisted_message_entry_id(&message)?;
    core.with_session(|session| {
        let present = session.get_branch(None).iter().any(|entry| {
            entry.id() == anchor && entry.message().and_then(|message| message.as_assistant())
                .is_some_and(|candidate| {
                    candidate.timestamp == assistant.timestamp && candidate.content.iter().any(|block| {
                        matches!(block, kiana_ai::types::AssistantContentBlock::ToolCall(call)
                            if call.id == tool_call_id && call.name == "AskUserQuestion")
                    })
                })
        });
        present.then(|| (session.get_session_id().to_owned(), Some(anchor)))
    })
}

/// 迟到的回答是否还在挂起时的分支上。
///
/// 挂起后模型继续干活会在同一分支上追加条目、把叶子往前推，这不算换分支；
/// 只要挂起时的叶子仍是当前分支的祖先（或就是当前叶子）就还算同一条分支。
/// 从挂起时的叶子 fork 出的新分支也包含这个锚点，同样接受：问题节点还在当前
/// 分支路径上。换会话或切到不含该锚点的分支才算过期。
fn still_on_pending_branch(core: &Core, scope: &(String, Option<String>)) -> bool {
    core.with_session(|session| {
        if session.get_session_id() != scope.0 {
            return false;
        }
        let Some(anchor) = scope.1.as_deref() else {
            return true;
        };
        session
            .get_branch(None)
            .iter()
            .any(|entry| entry.id() == anchor)
    })
}

/// 记下一条默认模式提问，返回挂起的记录。
pub(super) fn record_pending_question(
    core: &Core,
    questions: Vec<AskUserPromptQuestion>,
    defaults: Vec<AskUserPromptAnswer>,
    tool_call_id: &str,
) -> Option<PendingQuestion> {
    let scope = question_scope_for_call(core, tool_call_id)?;
    let record = PendingQuestion {
        id: format!("ask-{}", NEXT_PENDING_ID.fetch_add(1, Ordering::Relaxed)),
        questions,
        defaults,
        created_at_ms: now_ms(),
        scope,
        cancel: CancellationToken::new(),
    };
    let evicted = {
        let state = core.pending_state();
        let mut pending = lock(&state.questions);
        let evicted = if pending.len() >= MAX_PENDING_QUESTIONS {
            Some(pending.remove(0))
        } else {
            None
        };
        pending.push(record.clone());
        evicted
    };
    if let Some(evicted) = evicted {
        evicted.cancel.cancel();
        core.abort_pending_question_listener(&evicted.id);
    }
    Some(record)
}

/// 与 `ui_bridge::planning::valid_answers` 同样的回答校验（不跨 crate 依赖 server）。
fn valid_answers(questions: &[AskUserPromptQuestion], answers: &[AskUserPromptAnswer]) -> bool {
    questions.len() == answers.len()
        && questions.iter().zip(answers).all(|(question, answer)| {
            let mut indices = answer.selected_indices.clone();
            indices.sort_unstable();
            let original_count = indices.len();
            indices.dedup();
            let count = indices.len() + usize::from(answer.other.is_some());
            count > 0
                && (question.multi_select || count == 1)
                && indices.len() == original_count
                && indices.iter().all(|index| *index < question.options.len())
                && answer
                    .other
                    .as_ref()
                    .is_none_or(|text| !text.trim().is_empty() && text.len() <= 8192)
        })
}

fn normalized(answer: &AskUserPromptAnswer) -> (Vec<usize>, Option<&str>) {
    let mut indices = answer.selected_indices.clone();
    indices.sort_unstable();
    indices.dedup();
    (indices, answer.other.as_deref())
}

fn matches_defaults(defaults: &[AskUserPromptAnswer], answers: &[AskUserPromptAnswer]) -> bool {
    defaults.len() == answers.len()
        && defaults
            .iter()
            .zip(answers)
            .all(|(default, answer)| normalized(default) == normalized(answer))
}

fn describe_answer(question: &AskUserPromptQuestion, answer: &AskUserPromptAnswer) -> String {
    let mut parts: Vec<String> = answer
        .selected_indices
        .iter()
        .filter_map(|index| question.options.get(*index))
        .map(|option| option.label.clone())
        .collect();
    if let Some(other) = &answer.other {
        parts.push(format!("Other：{}", other.trim()));
    }
    if parts.is_empty() {
        "（没有选择）".to_string()
    } else {
        parts.join("、")
    }
}

const ANSWER_CUSTOM_TYPE: &str = "kiana.ask-user-answer";

fn change_message(record: &PendingQuestion, answers: &[AskUserPromptAnswer]) -> CustomMessage {
    let mut text = String::from(
        "用户回答了之前挂起的提问，回答与默认不同。请按用户回答修改已完成或进行中的实现，并检查是否有遗漏。",
    );
    for ((question, default), answer) in record
        .questions
        .iter()
        .zip(record.defaults.iter())
        .zip(answers.iter())
    {
        text.push_str(&format!(
            "\n\n问题：{}\n默认：{}\n用户回答：{}",
            question.question,
            describe_answer(question, default),
            describe_answer(question, answer),
        ));
    }
    CustomMessage {
        role: CustomRole::Custom,
        custom_type: ANSWER_CUSTOM_TYPE.to_string(),
        content: Value::String(text),
        display: true,
        details: Some(json!({"questionId": record.id})),
        timestamp: now_ms() as f64,
    }
}

/// 锁内原子摘除一条挂起记录：同一 id 的并发回答只有一个能拿到它。
fn take_pending_question(core: &Core, id: &str) -> Option<PendingQuestion> {
    let state = core.pending_state();
    let mut pending = lock(&state.questions);
    let index = pending.iter().position(|question| question.id == id)?;
    Some(pending.remove(index))
}

/// 回答失败时把摘除的记录放回去，保留可重试入口。
fn requeue_pending_question(core: &Core, record: PendingQuestion) {
    let state = core.pending_state();
    lock(&state.questions).push(record);
}

/// 放弃一条挂起记录（构造默认结果失败等回滚路径）：取消并移除监听任务。
pub(super) fn discard_pending_question(core: &Core, id: &str) {
    if let Some(record) = take_pending_question(core, id) {
        record.cancel.cancel();
    }
    core.abort_pending_question_listener(id);
}

pub(super) async fn answer_pending_question(
    core: &Core,
    id: &str,
    answers: Vec<AskUserPromptAnswer>,
) -> Result<PendingQuestionOutcome, AgentSessionError> {
    // Keep the record available until delivery can proceed, then validate its
    // branch. The user can switch sessions while the previous run settles.
    core.wait_for_custom_message_delivery().await;
    let Some(record) = take_pending_question(core, id) else {
        return Ok(PendingQuestionOutcome::NotFound);
    };
    if !still_on_pending_branch(core, &record.scope) {
        record.cancel.cancel();
        core.abort_pending_question_listener(id);
        return Ok(PendingQuestionOutcome::Stale);
    }
    if !valid_answers(&record.questions, &answers) {
        requeue_pending_question(core, record);
        return Err(AgentSessionError::other(
            "invalid answers for the pending question",
        ));
    }
    if matches_defaults(&record.defaults, &answers) {
        record.cancel.cancel();
        core.abort_pending_question_listener(id);
        return Ok(PendingQuestionOutcome::MatchesDefault);
    }
    let message = change_message(&record, &answers);
    if let Err(error) = core.send_custom_message(message, Some(true), None).await {
        requeue_pending_question(core, record);
        return Err(error);
    }
    record.cancel.cancel();
    core.abort_pending_question_listener(id);
    Ok(PendingQuestionOutcome::Changed)
}

impl Core {
    pub(super) fn pending_state(&self) -> Arc<PendingState> {
        lock(&self.async_hooks).pending_state.clone()
    }

    /// 默认模式下会话暴露的三个提问相关工具：ask_user、wait、send_message_to_user。
    pub(super) fn pending_question_tool_definitions(&self) -> Vec<ToolDefinition> {
        vec![
            self.ask_user_tool_definition(),
            self.wait_tool_definition(),
            self.send_message_to_user_definition(),
        ]
    }

    pub(super) fn note_steering_and_record_requirement(&self, text: &str) {
        self.pending_state().steering.notify_waiters();
        self.record_requirement_best_effort(text, crate::requirements::RequirementSource::System);
    }

    /// 取消并清空当前 Core 的所有挂起提问（`dispose` 时调用）。
    pub(super) fn cancel_pending_questions(&self) {
        let state = self.pending_state();
        for record in lock(&state.questions).drain(..) {
            record.cancel.cancel();
        }
    }

    /// 等所有挂起提问的监听任务退出（`dispose_and_reap` 时调用）。
    pub(crate) async fn finish_pending_question_listeners(&self) {
        let state = self.pending_state();
        let handles: Vec<tokio::task::JoinHandle<()>> = lock(&state.listeners)
            .drain()
            .map(|(_, handle)| handle)
            .collect();
        for handle in handles {
            if let Err(error) = handle.await {
                kiana_core::tracing::warn!(
                    target: "kiana::ask_user",
                    "pending question listener task failed: {error}"
                );
            }
        }
    }

    pub(super) fn abort_pending_question_listener(&self, id: &str) {
        let state = self.pending_state();
        if let Some(handle) = lock(&state.listeners).remove(id) {
            handle.abort();
        }
    }
}

impl AgentSession {
    /// 销毁会话并等待后台模型任务与挂起提问监听任务收尾。
    pub(crate) async fn dispose_and_reap(&self) {
        self.dispose();
        self.core.reap_background_model_tasks().await;
        self.core.finish_pending_question_listeners().await;
        if let Some(remote) = &self.core.remote_tools {
            remote.shutdown().await;
        }
    }

    /// 当前挂起的默认模式提问（按挂起顺序）。
    pub fn pending_questions(&self) -> Vec<PendingQuestion> {
        let state = self.core.pending_state();
        lock(&state.questions).clone()
    }

    /// 回答一条挂起的默认模式提问。
    ///
    /// 与默认一致时只移除记录；不同则把差异作为 custom message 送回会话。
    pub async fn answer_pending_question(
        &self,
        id: &str,
        answers: Vec<AskUserPromptAnswer>,
    ) -> Result<PendingQuestionOutcome, AgentSessionError> {
        answer_pending_question(&self.core, id, answers).await
    }
}
