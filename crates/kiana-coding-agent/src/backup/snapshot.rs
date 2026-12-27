//! Project the journal onto a portable, inert transcript. Raw session files
//! also contain local prompts, tool invocations, permissions and extension
//! state. Neither upload nor recovery copies an unknown record through.
use super::{
    Result, files,
    history::{self, History},
    portable,
    source::Policy,
};
use chrono::DateTime;
use kiana_json::js_object::stringify;
use kiana_session_core::session_manager::{CURRENT_SESSION_VERSION, assert_valid_session_id};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{collections::HashMap, path::Path};

const INVALID: &str = "备份的会话格式不完整，未写入本机。";
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", tag = "kind", deny_unknown_fields)]
pub(super) enum Item {
    Session {
        project: String,
        id: String,
        created: String,
    },
    Artifact {
        project: String,
        name: String,
    },
}
impl Item {
    pub fn project(&self) -> &str {
        match self {
            Self::Session { project, .. } | Self::Artifact { project, .. } => project,
        }
    }
    pub fn label(&self) -> &str {
        match self {
            Self::Session { id, .. } => id,
            Self::Artifact { name, .. } => name,
        }
    }
    pub fn identity(&self) -> String {
        match self {
            Self::Session { id, .. } => format!("session/{id}"),
            Self::Artifact { project, name } => format!("file/{project}/{name}"),
        }
    }
    pub fn encode(&self) -> Vec<u8> {
        line(json!(self))
    }
    pub fn decode(bytes: &[u8]) -> Result<(Self, &[u8])> {
        let split = bytes
            .iter()
            .take(4096)
            .position(|&c| c == b'\n')
            .ok_or(INVALID)?;
        let item: Self = serde_json::from_slice(&bytes[..split]).map_err(|_| INVALID)?;
        if !item.project().is_empty() && !files::safe_name(item.project()) {
            return Err(INVALID.into());
        }
        match &item {
            Self::Session { id, created, .. } if valid_id(id) && valid_time(created) => {}
            Self::Artifact { name, .. } if name.split('/').all(files::safe_name) => {}
            _ => return Err(INVALID.into()),
        }
        Ok((item, &bytes[split + 1..]))
    }
}

pub(super) fn valid_id(s: &str) -> bool {
    s.len() <= 160 && assert_valid_session_id(s).is_ok()
}
fn valid_time(s: &str) -> bool {
    s.len() <= 40 && DateTime::parse_from_rfc3339(s).is_ok()
}
fn line(value: Value) -> Vec<u8> {
    let mut bytes = stringify(&value).into_bytes();
    bytes.push(b'\n');
    bytes
}

pub fn private(v: &Value) -> bool {
    ["ephemeral", "private", "deviceLocal", "temporary"]
        .iter()
        .any(|k| v[*k] == true)
        || [
            "scope",
            "layer",
            "memoryLayer",
            "visibility",
            "sharingScope",
        ]
        .iter()
        .any(|k| {
            v[*k].as_str().is_some_and(|s| {
                !matches!(
                    s,
                    "account"
                        | "user_global"
                        | "project"
                        | "project_shared"
                        | "account_sync"
                        | "public"
                )
            })
        })
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Turn {
    pub id: String,
    pub parent: Option<String>,
    pub time: String,
    pub user: bool,
    pub text: String,
    // Omit the extension entirely to keep the original text wire format.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub history: Option<History>,
    #[serde(skip)]
    pub omit: bool,
}

pub(super) fn content(msg: &Value) -> Option<String> {
    if private(msg) {
        return None;
    }
    let v = &msg["content"];
    if let Some(text) = v.as_str() {
        return Some(text.to_owned());
    }
    let mut texts = Vec::new();
    for block in v.as_array()? {
        if block["type"] == "text"
            && !private(block)
            && let Some(text) = block["text"].as_str()
        {
            texts.push(text);
        }
    }
    Some(texts.join("\n"))
}

/// A skipped parent (e.g. a tool result) points to its nearest exported
/// ancestor. Preserving branches avoids merging two unrelated conversations.
pub(super) fn transcript(
    bytes: &[u8],
    alias: &str,
    agent: &Path,
    policy: &Policy,
) -> Option<(Item, Vec<u8>)> {
    let mut rows = bytes.split(|&b| b == b'\n');
    let header: Value = serde_json::from_slice(rows.next()?).ok()?;
    if header["type"] != "session" || private(&header) {
        return None;
    }
    let id = header["id"].as_str()?;
    let cwd = header["cwd"].as_str()?;
    let created = header["timestamp"].as_str()?;
    if !valid_id(id)
        || !valid_time(created)
        || portable::credential(id)
        || portable::credential(alias)
    {
        return None;
    }
    let item = Item::Session {
        id: id.into(),
        project: alias.into(),
        created: created.into(),
    };
    let mut payload = item.encode();
    let mut ancestry = HashMap::<String, Option<String>>::new();
    let mut turns = Vec::new();
    let mapper = portable::Mapper {
        project: cwd,
        agent,
    };
    let mut rows = rows.peekable();
    while let Some(line_bytes) = rows.next() {
        if line_bytes.is_empty() {
            continue;
        }
        let Ok(row) = serde_json::from_slice::<Value>(line_bytes) else {
            // A running session may still be appending its last line.
            if rows.peek().is_none() {
                break;
            }
            return None;
        };
        let Some(id) = row["id"].as_str().filter(|s| valid_id(s)) else {
            continue;
        };
        if ancestry.contains_key(id) || portable::credential(id) {
            return None;
        }
        let parent = row["parentId"]
            .as_str()
            .and_then(|p| ancestry.get(p))
            .cloned()
            .flatten();
        ancestry.insert(id.into(), parent.clone());
        let Some(time) = row["timestamp"].as_str().filter(|t| valid_time(t)) else {
            continue;
        };
        let Some((user, text, history)) = history::project(&row, policy, &mapper, &ancestry) else {
            continue;
        };
        turns.push(Turn {
            id: id.into(),
            parent,
            time: time.into(),
            user,
            text,
            history,
            omit: false,
        });
        ancestry.insert(id.into(), Some(id.into()));
    }
    if !history::pair(&mut turns, false) {
        return None;
    }
    let mut count = 0;
    for turn in turns.into_iter().filter(|t| !t.omit) {
        payload.extend(line(json!(turn)));
        count += 1;
    }
    (count != 0).then_some((item, payload))
}

pub(super) fn restore_session(id: &str, created: &str, cwd: &Path, data: &[u8]) -> Result<Vec<u8>> {
    let mut out = line(json!({"type":"session","version":CURRENT_SESSION_VERSION,
        "id":id,"timestamp":created,"cwd":cwd}));
    let mut recorded = std::collections::HashSet::new();
    let mut turns = data
        .split(|&b| b == b'\n')
        .filter(|b| !b.is_empty())
        .map(serde_json::from_slice::<Turn>)
        .collect::<std::result::Result<Vec<_>, _>>()
        .map_err(|_| INVALID)?;
    if !history::pair(&mut turns, true) {
        return Err(INVALID.into());
    }
    for t in turns {
        if !valid_id(&t.id)
            || t.parent.as_ref().is_some_and(|p| !recorded.contains(p))
            || !recorded.insert(t.id.clone())
        {
            return Err(INVALID.into());
        }
        let ts = DateTime::parse_from_rfc3339(&t.time)
            .map_err(|_| INVALID)?
            .timestamp_millis();
        let row = history::recover(t, ts, cwd, &recorded).ok_or(INVALID)?;
        out.extend(line(row));
        if out.len() as u64 > kiana_protocol::mesh_sync::backup::MAX_STREAM {
            return Err(INVALID.into());
        }
    }
    if recorded.is_empty() {
        return Err(INVALID.into());
    }
    Ok(out)
}

/// 试还原用：只读判断对象里是否有当前版本不认识的字段。
pub(super) fn extra(map: &serde_json::Map<String, Value>, allowed: &[&str]) -> bool {
    map.keys().any(|key| !allowed.contains(&key.as_str()))
}

/// 试还原用：条目头带未知字段或未知类型时，通常说明备份来自更新版本。
/// 缺少必要字段或不是合法 JSON 时不算“更新版本”，由调用方按无法打开处理。
pub(super) fn newer_item(bytes: &[u8]) -> bool {
    let Some(split) = bytes.iter().take(4096).position(|&c| c == b'\n') else {
        return false;
    };
    let Ok(Value::Object(map)) = serde_json::from_slice(&bytes[..split]) else {
        return false;
    };
    if extra(&map, &["kind", "project", "id", "created", "name"]) {
        return true;
    }
    match map.get("kind") {
        Some(Value::String(kind)) => !matches!(kind.as_str(), "session" | "artifact"),
        _ => false,
    }
}

/// 试还原用：会话正文里的记录或历史扩展带未知字段/未知类型。
pub(super) fn newer_body(payload: &[u8]) -> bool {
    payload
        .split(|&b| b == b'\n')
        .filter(|line| !line.is_empty())
        .any(|line| {
            let Ok(Value::Object(map)) = serde_json::from_slice::<Value>(line) else {
                return false;
            };
            if extra(&map, &["id", "parent", "time", "user", "text", "history"]) {
                return true;
            }
            let Some(Value::Object(history)) = map.get("history") else {
                return false;
            };
            let kind = history.get("kind").and_then(Value::as_str);
            let allowed = match kind {
                Some("assistant") => &["kind", "calls", "thinking"][..],
                Some("tool") => &["kind", "id", "name", "failed"][..],
                Some("compaction") => &["kind", "first", "tokens"][..],
                Some("branch") => &["kind", "from"][..],
                Some(_) => return true,
                None => return false,
            };
            if extra(history, allowed) {
                return true;
            }
            if kind == Some("assistant")
                && let Some(Value::Array(calls)) = history.get("calls")
            {
                return calls.iter().any(|call| {
                    call.as_object()
                        .is_some_and(|call| extra(call, &["id", "name", "arguments"]))
                });
            }
            false
        })
}

/// 试还原用：正文里是否有可解析的扩展历史（工具记录、压缩摘要等）。
pub(super) fn has_history(payload: &[u8]) -> bool {
    payload
        .split(|&b| b == b'\n')
        .filter(|line| !line.is_empty())
        .any(|line| serde_json::from_slice::<Turn>(line).is_ok_and(|turn| turn.history.is_some()))
}
