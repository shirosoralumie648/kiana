//! 后台小模型的两件第一批杂事：自动起标题与离开后 recap。

use super::*;

const TITLE_INSTRUCTIONS: &str = "Write a short title (at most 6 words) for this conversation from the user's first message. Reply with the title only: no quotes, no punctuation, no explanation.";
const RECAP_INSTRUCTIONS: &str = "用三句话说明：1 做完了什么 2 停在哪 3 下一步是什么。不要编造对话里没有的内容，只回复小结本身。";
const RECAP_PREFIX: &str = "Conversation so far:\n";

pub(super) fn title_user_message(first: &str) -> String {
    let prefix = format!("{TITLE_INSTRUCTIONS}\n\nUser's first message:\n");
    let available =
        MAX_BACKGROUND_CONTEXT_BYTES.saturating_sub(budget::json_escaped_len(&prefix) + 512);
    let first = budget::truncate_chars(first, TITLE_USER_CHARS);
    let first = budget::truncate_json_string_prefix(first, available);
    format!("{prefix}{first}")
}

fn is_real_user_message(message: &AgentMessage) -> bool {
    matches!(message, AgentMessage::Standard(Message::User(_)))
}

impl Core {
    pub(super) fn real_user_messages(&self) -> Vec<String> {
        self.agent
            .messages()
            .iter()
            .filter(|message| {
                is_real_user_message(message) && !self.is_pending_memory_context(message)
            })
            .map(agent_message_text)
            .map(|text| text.trim().to_string())
            .filter(|text| !text.is_empty())
            .collect()
    }

    pub(in crate::agent_session) fn after_agent_settled(&self, aborted: bool) {
        self.emit_unfinished_plan_notice(aborted);
        if !aborted {
            self.maybe_start_auto_title();
        }
    }

    fn maybe_start_auto_title(&self) {
        let Some(service) = self.background_model_service() else {
            return;
        };
        if !service.is_available() || self.session_name().is_some() {
            return;
        }
        let messages = self.real_user_messages();
        let Some(first) = messages.first() else {
            return;
        };
        let Ok(handle) = tokio::runtime::Handle::try_current() else {
            return;
        };
        let user = title_user_message(first);
        if !service.take_title_attempt() {
            return;
        }
        let weak = lock(&self.self_ref).clone();
        let service_for_task = Arc::clone(&service);
        let handle = handle.spawn(async move {
            let raw = match service_for_task
                .complete_text("title", None, &user, 64, None)
                .await
            {
                Ok(raw) => raw,
                Err(_) => {
                    service_for_task.release_title_attempt();
                    return;
                }
            };
            let Some(name) = clean_title(&raw) else {
                service_for_task.release_title_attempt();
                return;
            };
            let Some(core) = weak.upgrade() else {
                service_for_task.release_title_attempt();
                return;
            };
            if let Err(error) = core.apply_session_name(&name, true) {
                core.record_persistence_error(error);
            }
        });
        service.track_task(handle);
    }
}

pub(super) fn clean_title(raw: &str) -> Option<String> {
    let first = raw.lines().map(str::trim).find(|line| !line.is_empty())?;
    let mut text = first;
    for prefix in ["Title:", "title:", "标题：", "标题:"] {
        if let Some(rest) = text.strip_prefix(prefix) {
            text = rest.trim();
            break;
        }
    }
    let text = text
        .trim_matches(|ch: char| {
            matches!(ch, '#' | '"' | '\'' | '`' | '*' | '“' | '”' | '「' | '」')
        })
        .trim();
    let text = text.trim_end_matches(['.', '。', '!', '！', '?', '？']);
    let text = text.trim();
    if text.is_empty() {
        return None;
    }
    Some(budget::truncate_chars(text, 60).to_string())
}

pub(super) fn should_recap(last_activity_ms: i64, now_ms: i64, user_turns: usize) -> bool {
    now_ms.saturating_sub(last_activity_ms) >= RECAP_IDLE_MS
        && user_turns >= RECAP_MIN_USER_MESSAGES
}

fn last_activity_ms(messages: &[AgentMessage]) -> Option<i64> {
    messages.iter().filter_map(AgentMessage::timestamp).max()
}

fn session_file_mtime_ms(session: &AgentSession) -> Option<i64> {
    let file = session.session_file()?;
    let modified = std::fs::metadata(&file).ok()?.modified().ok()?;
    let millis = modified
        .duration_since(std::time::UNIX_EPOCH)
        .ok()?
        .as_millis();
    i64::try_from(millis).ok()
}

fn recap_transcript(core: &Core, messages: &[AgentMessage]) -> String {
    let mut lines: Vec<String> = Vec::new();
    for message in messages.iter().rev() {
        if core.is_pending_memory_context(message) {
            continue;
        }
        let (role, text) = match message {
            AgentMessage::Standard(Message::User(_)) => ("User", agent_message_text(message)),
            AgentMessage::Standard(Message::Assistant(_)) => {
                ("Assistant", agent_message_text(message))
            }
            _ => continue,
        };
        let text = budget::truncate_bytes(text.trim(), RECAP_TRANSCRIPT_CHARS);
        lines.push(format!("{role}: {text}"));
        if lines.len() >= RECAP_TRANSCRIPT_MESSAGES {
            break;
        }
    }
    lines.reverse();
    let mut transcript = lines.join("\n");
    while !transcript.is_empty() {
        let used = budget::json_escaped_len(&transcript)
            + budget::json_escaped_len(RECAP_INSTRUCTIONS)
            + budget::json_escaped_len(RECAP_PREFIX)
            + 512;
        if used <= MAX_BACKGROUND_CONTEXT_BYTES {
            break;
        }
        match transcript.find('\n') {
            Some(index) => transcript = transcript[index + 1..].to_string(),
            None => transcript.clear(),
        }
    }
    transcript
}

pub(super) fn clean_recap(raw: &str) -> String {
    let cleaned: String = raw
        .chars()
        .filter(|ch| *ch == '\n' || *ch == '\t' || !ch.is_control())
        .collect();
    let trimmed = cleaned.trim();
    budget::truncate_chars(trimmed, RECAP_MAX_OUTPUT_CHARS)
        .trim()
        .to_string()
}

impl AgentSession {
    pub fn maybe_emit_recap(&self) {
        let Some(service) = self.core.background_model_service() else {
            return;
        };
        if !service.is_available() {
            return;
        }
        let messages = self.messages();
        let user_turns = self.core.real_user_messages().len();
        let now_ms = chrono::Utc::now().timestamp_millis();
        let Some(last_activity_ms) =
            last_activity_ms(&messages).or_else(|| session_file_mtime_ms(self))
        else {
            return;
        };
        if !should_recap(last_activity_ms, now_ms, user_turns) {
            return;
        }
        if service.last_recap_activity_ms() == last_activity_ms {
            return;
        }
        let transcript = recap_transcript(&self.core, &messages);
        let Ok(handle) = tokio::runtime::Handle::try_current() else {
            return;
        };
        if !service.begin_recap_attempt(last_activity_ms) {
            return;
        }
        let weak = lock(&self.core.self_ref).clone();
        let service_for_task = Arc::clone(&service);
        let handle = handle.spawn(async move {
            let user = format!("{RECAP_INSTRUCTIONS}\n\n{RECAP_PREFIX}{transcript}");
            if let Ok(raw) = service_for_task
                .complete_text("recap", None, &user, RECAP_MAX_TOKENS, None)
                .await
            {
                let text = clean_recap(&raw);
                if !text.is_empty() {
                    service_for_task.set_last_recap_activity_ms(last_activity_ms);
                    if let Some(core) = weak.upgrade() {
                        core.emit(AgentSessionEvent::HookNotification {
                            message: format!("离开后回来：{text}"),
                            level: "info".to_string(),
                            hook_event: "background_recap".to_string(),
                        });
                    }
                }
            }
            service_for_task.finish_recap_attempt();
        });
        service.track_task(handle);
    }
}
