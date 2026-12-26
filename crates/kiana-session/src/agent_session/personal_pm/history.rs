//! Select complete user/final-answer pairs for the dedicated desk. Store only
//! local entry references and an opaque scope key. No transcript is duplicated.
use super::*;
use crate::work_context::{ScopeStatus, ScopedProjection, work_branch_rev};
use kiana_ai::types::AssistantContentBlock;
use std::collections::{HashMap, HashSet};

const ENTRY: &str = "kiana.pm.desk_turn.v1";
// Steering may introduce a different topic. Keep a local display index
// without making the entire exchange eligible for automatic cross-turn recall.
const STEERED: &str = "kiana.pm.desk_steered.v1";
// A separate entry type keeps these pairs out of the general browser
// transcript and the implicit "continue" navigation, including in old clients.
const PERSONAL_ENTRY: &str = "kiana.pm.personal_turn.v1";
const MAX_PAIRS: usize = 4;
const HISTORY_BYTES: usize = 8192;

fn user_text(message: &AgentMessage) -> Option<String> {
    let AgentMessage::Standard(Message::User(user)) = message else {
        return None;
    };
    match &user.content {
        UserContent::Text(s) => Some(s.clone()),
        UserContent::Blocks(parts) => {
            let texts: Vec<&str> = parts
                .iter()
                .filter_map(|part| match part {
                    UserContentBlock::Text(text) => Some(text.text.as_str()),
                    _ => None,
                })
                .collect();
            if texts.is_empty() {
                None
            } else {
                Some(texts.concat())
            }
        }
    }
}

// The anchor predates the user's manual input. A later tool response, queued
// message or previous turn containing the same words cannot replace it.
pub(super) fn current_message(
    manager: &SessionManager,
    recall: &Recall,
) -> Option<(String, String)> {
    let query = recall.query.as_deref()?;
    work_branch_rev(manager)
        .take_while(|e| Some(e.id()) != recall.anchor.as_deref())
        .filter_map(|entry| match entry {
            SessionEntry::Message(item) if user_text(&item.message).as_deref() == Some(query) => {
                Some((item.id.clone(), item.timestamp.clone()))
            }
            _ => None,
        })
        .last()
}

fn current(manager: &SessionManager, recall: &Recall) -> Option<String> {
    current_message(manager, recall).map(|(id, _)| id)
}

impl Recall {
    fn history_scope(&self) -> Option<(&'static str, &str)> {
        if let Some(DeskTopic::Personal { key, .. }) = self.view.topic.as_ref() {
            return Some((PERSONAL_ENTRY, key));
        }
        if self.view.facts {
            return None;
        }
        Some((ENTRY, &self.view.scope.as_ref()?.key))
    }
}

pub(super) fn continuation(query: &str) -> bool {
    let text = query
        .trim()
        .trim_end_matches(['。', '.', '?', '？', '！', '!'])
        .trim_end();
    let text = text.strip_prefix("请").unwrap_or(text).trim_start();
    matches!(text, "继续" | "接着说" | "现在呢" | "然后呢") || text.eq_ignore_ascii_case("continue")
}

// Only the immediately preceding indexed turn can supply a selector. A
// continuation chain points directly at the first explicit user message.
// Unindexed turns (including fact lookups) deliberately break that chain.
pub(super) fn previous(manager: &SessionManager) -> Option<(String, String, String)> {
    let mut branch = work_branch_rev(manager);
    let data = loop {
        match branch.next()? {
            SessionEntry::Custom(tag) if tag.custom_type == ENTRY => break tag.data.as_ref()?,
            SessionEntry::Message(_) => return None,
            _ => {}
        }
    };
    let last = branch.find(|e| matches!(e, SessionEntry::Message(_)))?;
    if last.id() != data["answer"].as_str()? {
        return None;
    }
    let origin = data["origin"].as_str().or_else(|| data["user"].as_str())?;
    let SessionEntry::Message(user) = branch.find(|e| e.id() == origin)? else {
        return None;
    };
    Some((
        user.id.clone(),
        user_text(&user.message)?,
        data["key"].as_str()?.into(),
    ))
}

impl Core {
    pub(in crate::agent_session) fn finish_desk_recall(&self, successful: bool) {
        let Some(recall) = lock(&self.pm_recall).take() else {
            return;
        };
        if !successful
            || self.agent_run_abort_requested.load(Ordering::SeqCst)
            || recall.run != self.run_sequence.load(Ordering::SeqCst)
            || recall.session != self.session_id()
            || !self.on_pm_home()
        {
            return;
        }
        let pair = self.with_session(|manager| {
            let user = current(manager, &recall)?;
            let mut answer = None;
            let mut extra: Vec<(String, String)> = Vec::new();
            for entry in work_branch_rev(manager) {
                if entry.id() == user {
                    extra.reverse();
                    if !extra
                        .iter()
                        .map(|(_, text)| text.as_str())
                        .eq(recall.steering.iter().map(String::as_str))
                    {
                        return None;
                    }
                    let ids: Vec<_> = extra.into_iter().map(|(id, _)| id).collect();
                    return Some((user, answer?, ids));
                }
                if let SessionEntry::Message(item) = entry {
                    if item.message.role() == "user" {
                        answer.as_ref()?;
                        extra.push((item.id.clone(), user_text(&item.message)?));
                        continue;
                    }
                    if answer.is_none() {
                        let reply = as_assistant(&item.message)?;
                        if reply.stop_reason != StopReason::Stop {
                            return None;
                        }
                        answer = Some(item.id.clone());
                    }
                }
            }
            None
        });
        if let Some((user, answer, extra)) = pair {
            let Some((kind, key)) = recall.history_scope() else {
                self.finish_private_brief(recall, answer);
                return;
            };
            let kind = if kind == ENTRY && !extra.is_empty() {
                STEERED
            } else {
                kind
            };
            // This optional index can be lost without losing either message.
            // Unindexed turns never participate in automatic recall.
            if self
                .append_work_control(
                    &recall.session,
                    kind,
                    serde_json::json!({"key":key, "user":user, "answer":answer, "origin":recall.origin.as_ref().unwrap_or(&user), "steering":extra}),
                )
                .is_err()
                && let Some(continuity) = &self.continuity
            {
                continuity.push_diagnostic("Personal PM turn index unavailable.".to_string());
            }
            self.finish_private_brief(recall, answer);
        }
    }

    pub(in crate::agent_session) fn select_desk_history(
        &self,
        projection: &SessionProjection,
        scoped: &mut ScopedProjection,
    ) {
        if scoped.status != ScopeStatus::PersonalHome {
            return;
        }
        let Some(recall) = lock(&self.pm_recall).clone() else {
            return;
        };
        if recall.run != self.run_sequence.load(Ordering::SeqCst)
            || recall.session != self.session_id()
        {
            return;
        }
        let selected = self.with_session(|manager| {
            let cut = if recall.query.is_some() {
                let user = current(manager, &recall)?;
                scoped
                    .included_entry_ids
                    .iter()
                    .position(|id| id == &user)?
            } else {
                let turn: HashSet<_> = work_branch_rev(manager)
                    .take_while(|e| Some(e.id()) != recall.anchor.as_deref())
                    .map(|e| e.id())
                    .collect();
                scoped
                    .included_entry_ids
                    .iter()
                    .position(|id| turn.contains(id.as_str()))?
            };
            let prior = selected_pairs(manager, scoped, cut, recall.history_scope());
            filter_history(projection, scoped, prior, cut)
        });
        if selected.is_none() {
            // An unprovable source mapping must never expand to the whole Home.
            scoped.excluded_entries += scoped.included_entry_ids.len();
            scoped.included_entry_ids.clear();
            scoped.messages.clear();
            self.set_context_error(
                crate::work_context::ContextScopeError::ContextScopeUnavailable {
                    reason: "Personal PM input could not be isolated. Please repeat this turn."
                        .into(),
                },
            );
        }
    }
}

fn selected_pairs(
    manager: &SessionManager,
    scoped: &ScopedProjection,
    cut: usize,
    scope: Option<(&str, &str)>,
) -> HashSet<usize> {
    let mut keep = HashSet::new();
    let Some((kind, key)) = scope else {
        return keep;
    };
    let positions: HashMap<_, _> = scoped.included_entry_ids[..cut]
        .iter()
        .enumerate()
        .map(|(i, id)| (id.as_str(), i))
        .collect();
    let mut remaining = HISTORY_BYTES;
    for entry in work_branch_rev(manager) {
        let SessionEntry::Custom(tag) = entry else {
            continue;
        };
        if tag.custom_type != kind {
            continue;
        }
        let Some(data) = &tag.data else { continue };
        if data["key"] != key {
            continue;
        }
        let index = |name: &str| positions.get(data[name].as_str()?).copied();
        let (Some(a), Some(b)) = (index("user"), index("answer")) else {
            continue;
        };
        if a >= b || keep.contains(&a) || keep.contains(&b) {
            continue;
        }
        let (Some(SessionEntry::Message(user)), Some(SessionEntry::Message(answer))) = (
            manager.get_entry(&scoped.included_entry_ids[a]),
            manager.get_entry(&scoped.included_entry_ids[b]),
        ) else {
            continue;
        };
        let (Some(input), Some(reply)) = (user_text(&user.message), as_assistant(&answer.message))
        else {
            continue;
        };
        let bytes: usize = reply
            .content
            .iter()
            .map(|part| match part {
                AssistantContentBlock::Text(t) => t.text.len(),
                _ => 0,
            })
            .sum();
        if bytes == 0 || input.len() + bytes > remaining {
            continue;
        }
        remaining -= input.len() + bytes;
        keep.extend([a, b]);
        if keep.len() == MAX_PAIRS * 2 {
            break;
        }
    }
    keep
}

// One entry may contribute several messages, and an active checkpoint has
// one synthesized message. Keep entry IDs in lockstep with the request copy.
fn filter_history(
    projection: &SessionProjection,
    scoped: &mut ScopedProjection,
    keep: HashSet<usize>,
    cut: usize,
) -> Option<()> {
    let lengths: HashMap<_, _> = projection
        .entries
        .iter()
        .filter(|entry| !entry.messages.is_empty())
        .map(|entry| (entry.source_entry.id(), entry.messages.len()))
        .collect();
    let widths: Vec<_> = scoped
        .included_entry_ids
        .iter()
        .map(|id| lengths.get(id.as_str()).copied().unwrap_or(1))
        .collect();
    if widths.iter().sum::<usize>() != scoped.messages.len() {
        return None;
    }
    let ids = std::mem::take(&mut scoped.included_entry_ids);
    let mut messages = std::mem::take(&mut scoped.messages).into_iter();
    for (i, (id, width)) in ids.into_iter().zip(widths).enumerate() {
        let start = scoped.messages.len();
        for mut message in messages.by_ref().take(width) {
            if i < cut && message.role() != "system" {
                if !keep.contains(&i) || width != 1 {
                    continue;
                }
                match &mut message {
                    AgentMessage::Standard(Message::Assistant(reply)) => {
                        reply
                            .content
                            .retain(|part| matches!(part, AssistantContentBlock::Text(_)));
                    }
                    AgentMessage::Standard(Message::User(_)) => {}
                    _ => continue,
                }
            }
            scoped.messages.push(message);
        }
        if scoped.messages.len() == start {
            scoped.excluded_entries += 1;
        } else {
            scoped.included_entry_ids.push(id);
        }
    }
    Some(())
}

/// Local signed-in desk clients can show recent, complete text pairs. Keep
/// model reasoning, tool traces, unindexed turns and the private fact store out.
pub(super) fn recent(manager: &SessionManager) -> Vec<(String, String, u64)> {
    let mut pairs: Vec<_> = work_branch_rev(manager)
        .filter_map(|entry| {
            let SessionEntry::Custom(tag) = entry else {
                return None;
            };
            if !matches!(tag.custom_type.as_str(), ENTRY | STEERED) {
                return None;
            }
            let data = tag.data.as_ref()?;
            let SessionEntry::Message(user) = manager.get_entry(data["user"].as_str()?)? else {
                return None;
            };
            let SessionEntry::Message(answer) = manager.get_entry(data["answer"].as_str()?)? else {
                return None;
            };
            let mut input = user_text(&user.message)?;
            if tag.custom_type == STEERED {
                for id in data["steering"].as_array()?.iter().take(32) {
                    let SessionEntry::Message(entry) = manager.get_entry(id.as_str()?)? else {
                        return None;
                    };
                    input.push('\n');
                    input.push_str(&user_text(&entry.message)?);
                }
            }
            let reply = as_assistant(&answer.message)?;
            if reply.stop_reason != StopReason::Stop {
                return None;
            }
            let output = crate::subagent::runner::assistant_text(Some(reply))?;
            Some((
                input.chars().take(4096).collect(),
                output.chars().take(16384).collect(),
                chrono::DateTime::parse_from_rfc3339(&answer.timestamp)
                    .ok()
                    .and_then(|time| u64::try_from(time.timestamp_millis()).ok())
                    .unwrap_or_default(),
            ))
        })
        .take(12)
        .collect();
    pairs.reverse();
    pairs
}

pub(super) fn desk_reply(manager: &SessionManager, anchor: Option<&str>) -> Result<String, String> {
    for entry in work_branch_rev(manager).take_while(|e| Some(e.id()) != anchor) {
        if let SessionEntry::Message(item) = entry {
            let Some(reply) = as_assistant(&item.message) else {
                break;
            };
            return match reply.stop_reason {
                StopReason::Stop => crate::subagent::runner::assistant_text(Some(reply))
                    .filter(|text| !text.trim().is_empty())
                    .ok_or_else(|| {
                        "模型本轮没有返回完整文字答复；请重试或换用其他模型。".to_owned()
                    }),
                StopReason::Aborted => Err("本轮已停止，未生成完整答复。".to_owned()),
                StopReason::Error => Err(kiana_core::provider_diagnostic::explain_request_failure(
                    reply
                        .error_message
                        .as_deref()
                        .filter(|s| !s.is_empty())
                        .unwrap_or("模型请求失败"),
                )),
                _ => Err("模型本轮未正常结束；请重试或换用其他模型。".to_owned()),
            };
        }
    }
    Err("没有收到完整答复，请重试或换用其他模型。".to_owned())
}

#[cfg(test)]
#[path = "history/tests.rs"]
mod tests;
