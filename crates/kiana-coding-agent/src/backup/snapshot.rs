//! Project the journal onto a portable, inert transcript. Raw session files
//! also contain local prompts, tool invocations, permissions and extension
//! state. Neither upload nor recovery copies an unknown record through.
use super::{Result, files};
use chrono::DateTime;
use kiana_json::js_object::stringify;
use kiana_session_core::session_manager::{CURRENT_SESSION_VERSION, assert_valid_session_id};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{collections::HashMap, path::Path, sync::LazyLock};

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

fn valid_id(s: &str) -> bool {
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
struct Turn {
    id: String,
    parent: Option<String>,
    time: String,
    user: bool,
    text: String,
}

fn content(msg: &Value) -> Option<String> {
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

fn clean(mut text: String, project: &str, agent: &Path) -> String {
    static SECRETS: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(
        r"(?i)(?:kds1\.[a-z0-9._-]+|bearer\s+[a-z0-9._+/=-]{8,}|sk-[a-z0-9_-]{12,}|(?:ghp_|github_pat_)[a-z0-9_]{12,})"
    ).expect("valid credential pattern")
    });
    let home = std::env::var("HOME")
        .or_else(|_| std::env::var("USERPROFILE"))
        .unwrap_or_default();
    for (source, label) in [
        (project, "<project>"),
        (agent.to_str().unwrap_or_default(), "<agent>"),
        (&home, "<home>"),
    ] {
        if source.len() > 2 {
            text = text.replace(source, label);
        }
    }
    if text.contains("KIANA-RECOVERY-V1") || text.contains("PRIVATE KEY-----") {
        return "[私密内容已略去]".into();
    }
    SECRETS.replace_all(&text, "[凭据已略去]").into_owned()
}

/// A skipped parent (e.g. a tool result) points to its nearest exported
/// ancestor. Preserving branches avoids merging two unrelated conversations.
pub(super) fn transcript(bytes: &[u8], alias: &str, agent: &Path) -> Option<(Item, Vec<u8>)> {
    let mut rows = bytes.split(|&b| b == b'\n');
    let header: Value = serde_json::from_slice(rows.next()?).ok()?;
    if header["type"] != "session" || private(&header) {
        return None;
    }
    let id = header["id"].as_str()?;
    let cwd = header["cwd"].as_str()?;
    let created = header["timestamp"].as_str()?;
    if !valid_id(id) || !valid_time(created) {
        return None;
    }
    let item = Item::Session {
        id: id.into(),
        project: alias.into(),
        created: created.into(),
    };
    let mut payload = item.encode();
    let mut ancestry = HashMap::<String, Option<String>>::new();
    let mut turns = 0;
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
        if ancestry.contains_key(id) {
            return None;
        }
        let parent = row["parentId"]
            .as_str()
            .and_then(|p| ancestry.get(p))
            .cloned()
            .flatten();
        ancestry.insert(id.into(), parent.clone());
        if row["type"] != "message" || private(&row) {
            continue;
        }
        let msg = &row["message"];
        let user = match msg["role"].as_str() {
            Some("user") => true,
            Some("assistant") => false,
            _ => continue,
        };
        let Some(time) = row["timestamp"].as_str().filter(|t| valid_time(t)) else {
            continue;
        };
        let Some(text) = content(msg).filter(|s| !s.trim().is_empty()) else {
            continue;
        };
        let turn = Turn {
            id: id.into(),
            parent,
            time: time.into(),
            user,
            text: clean(text, cwd, agent),
        };
        payload.extend(line(json!(turn)));
        ancestry.insert(id.into(), Some(id.into()));
        turns += 1;
    }
    (turns != 0).then_some((item, payload))
}

pub(super) fn restore_session(id: &str, created: &str, cwd: &Path, data: &[u8]) -> Result<Vec<u8>> {
    let mut out = line(json!({"type":"session","version":CURRENT_SESSION_VERSION,
        "id":id,"timestamp":created,"cwd":cwd}));
    let mut recorded = std::collections::HashSet::new();
    for raw in data.split(|&b| b == b'\n').filter(|b| !b.is_empty()) {
        let t: Turn = serde_json::from_slice(raw).map_err(|_| INVALID)?;
        if !valid_id(&t.id)
            || t.parent.as_ref().is_some_and(|p| !recorded.contains(p))
            || !recorded.insert(t.id.clone())
        {
            return Err(INVALID.into());
        }
        let ts = DateTime::parse_from_rfc3339(&t.time)
            .map_err(|_| INVALID)?
            .timestamp_millis();
        let content = json!([{"type":"text","text":t.text}]);
        let message = if t.user {
            json!({"role":"user","content":content,"timestamp":ts})
        } else {
            // Only text is portable. Do not re-enable the originating provider,
            // restore a live tool call, or count old usage against this device.
            json!({"role":"assistant","content":content,"timestamp":ts,"api":"unknown",
                "model":"restored","provider":"unknown","stopReason":"stop","usage":kiana_ai::types::Usage::default()})
        };
        out.extend(line(json!({"type":"message","id":t.id,"parentId":t.parent,"timestamp":t.time,"message":message})));
    }
    if recorded.is_empty() {
        return Err(INVALID.into());
    }
    Ok(out)
}
