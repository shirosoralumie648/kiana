//! Strict allowlist for the additional journal fields in a full backup.
//! Tool output belongs to a specific assistant on the same branch. No
//! continuation tokens, replay signatures or approval state are portable.
use super::{
    portable::{self, Mapper},
    snapshot::{Turn, content, private, valid_id},
    source::Policy,
};
use kiana_config::settings::schema::BackupContent;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
    path::Path,
};

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Call {
    id: String,
    name: String,
    pub(super) arguments: Value,
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub(super) enum History {
    Assistant {
        calls: Vec<Call>,
        thinking: Vec<String>,
    },
    Tool {
        id: String,
        name: String,
        failed: bool,
    },
    Compaction {
        first: String,
        tokens: u64,
    },
    Branch {
        from: String,
    },
}

fn identifier(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 512
        && !s.contains(char::is_control)
        && !s.contains(char::is_whitespace)
        && portable::scrub(s) == s
}

fn call(block: &Value, mapper: &Mapper<'_>) -> Option<Call> {
    let id = block["id"].as_str().filter(|s| identifier(s))?;
    let name = block["name"].as_str().filter(|s| identifier(s))?;
    let mut arguments = block["arguments"].clone();
    if !arguments.is_object() || private(&arguments) {
        return None;
    }
    portable::arguments(&mut arguments, &|t| mapper.export(t));
    Some(Call {
        id: id.into(),
        name: name.into(),
        arguments,
    })
}

fn assistant(msg: &Value, policy: &Policy, mapper: &Mapper<'_>) -> Option<History> {
    let mut calls = Vec::new();
    let mut seen = HashSet::new();
    let mut thinking = Vec::new();
    for block in msg["content"].as_array()?.iter().filter(|b| !private(b)) {
        match block["type"].as_str() {
            Some("toolCall") if policy.content == BackupContent::Full => {
                if let Some(item) = call(block, mapper)
                    && seen.insert(item.id.clone())
                {
                    calls.push(item);
                }
            }
            Some("thinking") if policy.include_thinking && block["redacted"] != true => {
                if let Some(text) = block["thinking"].as_str().filter(|s| !s.trim().is_empty()) {
                    thinking.push(mapper.export(text));
                }
            }
            _ => {}
        }
    }
    (!calls.is_empty() || !thinking.is_empty()).then_some(History::Assistant { calls, thinking })
}

pub(super) fn project(
    row: &Value,
    policy: &Policy,
    mapper: &Mapper<'_>,
    ancestry: &HashMap<String, Option<String>>,
) -> Option<(bool, String, Option<History>)> {
    if private(row) {
        return None;
    }
    let full = policy.content == BackupContent::Full;
    if full && matches!(row["type"].as_str(), Some("compaction" | "branch_summary")) {
        let summary = mapper.export(row["summary"].as_str()?.trim());
        if summary.is_empty() {
            return None;
        }
        let ancestor = |field: &str| {
            row[field]
                .as_str()
                .and_then(|k| ancestry.get(k))
                .cloned()
                .flatten()
        };
        let entry = if row["type"] == "compaction" {
            let id = row["id"].as_str()?;
            let first = if row["firstKeptEntryId"] == id {
                id.into()
            } else {
                ancestor("firstKeptEntryId").unwrap_or_else(|| id.into())
            };
            History::Compaction {
                first,
                tokens: row["tokensBefore"].as_u64().unwrap_or_default(),
            }
        } else {
            History::Branch {
                from: ancestor("fromId").unwrap_or_else(|| "root".into()),
            }
        };
        return Some((false, summary, Some(entry)));
    }
    let msg = &row["message"];
    if row["type"] != "message" || private(msg) {
        return None;
    }
    match msg["role"].as_str()? {
        "user" | "assistant" => {
            let user = msg["role"] == "user";
            let history = if !user && (full || policy.include_thinking) {
                assistant(msg, policy, mapper)
            } else {
                None
            };
            let text = content(msg)?;
            if text.trim().is_empty() && history.is_none() {
                return None;
            }
            let clean = portable::clean(&text, mapper.project, mapper.agent);
            Some((user, clean, history))
        }
        "toolResult" if full => {
            let id = msg["toolCallId"].as_str().filter(|s| identifier(s))?;
            let name = msg["toolName"].as_str().filter(|s| identifier(s))?;
            if msg["content"]
                .as_array()
                .is_some_and(|items| !items.is_empty() && items.iter().all(private))
            {
                return None;
            }
            let text = portable::bounded(mapper.export(&content(msg)?));
            Some((
                false,
                text,
                Some(History::Tool {
                    id: id.into(),
                    name: name.into(),
                    failed: msg["isError"] == true,
                }),
            ))
        }
        _ => None,
    }
}

/// For each result, follow just the preceding contiguous tool group.
/// Matching only by call ID would mix parallel branches and reused IDs.
pub(super) fn pair(turns: &mut [Turn], reading: bool) -> bool {
    let mut groups = HashMap::new();
    let mut pending = HashSet::new();
    let mut matched = HashSet::new();
    let mut skipped = HashMap::<String, Option<String>>::new();
    for t in turns.iter_mut() {
        if let Some(p) = t.parent.as_ref().and_then(|id| skipped.get(id)) {
            t.parent = p.clone();
        }
        match &t.history {
            Some(History::Assistant { calls, .. }) => {
                for call in calls {
                    if !identifier(&call.id)
                        || !identifier(&call.name)
                        || !call.arguments.is_object()
                        || !pending.insert((t.id.clone(), call.id.clone(), call.name.clone()))
                    {
                        return false;
                    }
                }
                groups.insert(t.id.clone(), t.id.clone());
            }
            Some(History::Tool { id, name, .. }) => {
                let group = t.parent.as_ref().and_then(|p| groups.get(p)).cloned();
                if let Some(owner) = group
                    && pending.remove(&(owner.clone(), id.clone(), name.clone()))
                {
                    groups.insert(t.id.clone(), owner.clone());
                    matched.insert((owner, id.clone()));
                } else if reading {
                    return false;
                } else {
                    skipped.insert(t.id.clone(), t.parent.clone());
                    t.omit = true;
                }
            }
            _ => {}
        }
    }
    if pending.is_empty() && skipped.is_empty() {
        return true;
    }
    if reading {
        return false;
    }
    for t in turns.iter_mut() {
        if let Some(History::Assistant { calls, thinking }) = &mut t.history {
            calls.retain(|c| matched.contains(&(t.id.clone(), c.id.clone())));
            if calls.is_empty() && thinking.is_empty() {
                t.history = None;
                t.omit = t.text.is_empty();
            }
        }
        if let Some(p) = t.parent.as_ref().and_then(|id| skipped.get(id)) {
            t.parent = p.clone();
        }
        if t.omit {
            skipped.insert(t.id.clone(), t.parent.clone());
        }
        if let Some(History::Compaction { first, .. }) = &mut t.history
            && skipped.contains_key(first)
        {
            first.clone_from(&t.id);
        }
        if let Some(History::Branch { from }) = &mut t.history
            && skipped.contains_key(from)
        {
            *from = "root".into();
        }
    }
    true
}

pub(super) fn recover(t: Turn, ts: i64, cwd: &Path, recorded: &HashSet<String>) -> Option<Value> {
    if t.user && t.history.is_some() {
        return None;
    }
    let mut row = json!({"type":"message","id":t.id,"parentId":t.parent,"timestamp":t.time});
    match t.history {
        Some(History::Compaction { first, tokens }) => {
            if !valid_id(&first) || !recorded.contains(&first) {
                return None;
            }
            row["type"] = json!("compaction");
            row["firstKeptEntryId"] = json!(first);
            row["tokensBefore"] = json!(tokens);
            row["summary"] = json!(portable::restore(&t.text, cwd));
        }
        Some(History::Branch { from }) => {
            if from != "root" && !recorded.contains(&from) {
                return None;
            }
            row["type"] = json!("branch_summary");
            row["fromId"] = json!(from);
            row["summary"] = json!(portable::restore(&t.text, cwd));
        }
        Some(History::Tool { id, name, failed }) => {
            if t.text.len() > portable::MAX_OUTPUT {
                return None;
            }
            let text = portable::bounded(portable::restore(&t.text, cwd));
            row["message"] = json!({"role":"toolResult","toolCallId":id,"toolName":name,"isError":failed,
                "content":[{"type":"text","text":text}],"timestamp":ts});
        }
        None if t.user => {
            row["message"] =
                json!({"role":"user","content":[{"type":"text","text":t.text}],"timestamp":ts});
        }
        other => {
            let mut content = Vec::new();
            let mut tools = Vec::new();
            if let Some(History::Assistant { calls, thinking }) = other {
                for thought in thinking {
                    content.push(
                        json!({"type":"thinking","thinking":portable::restore(&thought,cwd)}),
                    );
                }
                for mut call in calls {
                    portable::arguments(&mut call.arguments, &|s| portable::restore(s, cwd));
                    tools.push(json!({"type":"toolCall","id":call.id,"name":call.name,"arguments":call.arguments}));
                }
            }
            if !t.text.is_empty() {
                content.push(json!({"type":"text","text":t.text}));
            }
            let reason = if tools.is_empty() { "stop" } else { "toolUse" };
            content.extend(tools);
            row["message"] = json!({"role":"assistant","content":content,"timestamp":ts,"api":"unknown",
                "model":"restored","provider":"unknown","stopReason":reason,"usage":kiana_ai::types::Usage::default()});
        }
    }
    Some(row)
}
