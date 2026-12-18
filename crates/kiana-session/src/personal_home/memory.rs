//! Explicit, editable facts for the user's management desk.
//!
//! A topic is a retrieval key chosen by the user. The PM cannot add facts via
//! a tool, infer a profile from project files, or use a fact as authorization.
//! Revisions track corrections without retaining deleted private text.

use super::*;
use std::collections::BTreeMap;

const FILE: &str = "personal-facts.json";
const MAX_BYTES: u64 = 128 * 1024;
const LIMIT: usize = 96;
const MAX_MATCHES: usize = 4;
const DAY_MS: u64 = 86_400_000;
const USAGE: &str =
    "用法 :work personal [set <话题> <内容> | until <天数> <话题> <内容> | forget <话题>]";

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Facts {
    schema_version: u32,
    profile: String,
    revision: u64,
    topics: BTreeMap<String, Fact>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Fact {
    text: String,
    revision: u64,
    updated_at_ms: u64,
    expires_at_ms: Option<u64>,
}

fn valid_topic(key: &str) -> bool {
    (2..=40).contains(&key.chars().count())
        && key
            .chars()
            .all(|c| c.is_alphanumeric() || c == '-' || c == '_')
        && key == key.to_lowercase()
}

fn valid_text(text: &str) -> bool {
    !text.trim().is_empty() && text.len() <= 768 && !text.chars().any(char::is_control)
}

fn read(root: &Path, now: u64) -> io::Result<Facts> {
    let profile = load(root)?.ok_or_else(|| io::Error::other("未找到 Personal PM 档案。"))?;
    let mut data: Facts = match private_bytes(&directory(root).join(FILE), MAX_BYTES) {
        Ok(bytes) => serde_json::from_slice(&bytes).map_err(io::Error::other)?,
        Err(e) if e.kind() == io::ErrorKind::NotFound => Facts {
            schema_version: 1,
            profile: profile.profile_id.clone(),
            revision: 0,
            topics: BTreeMap::new(),
        },
        Err(e) => return Err(e),
    };
    if data.profile != profile.profile_id
        || data.schema_version != 1
        || data.topics.len() > LIMIT
        || data.topics.iter().any(|(key, fact)| {
            !valid_topic(key)
                || !valid_text(&fact.text)
                || fact.revision == 0
                || fact.revision > data.revision
                || fact.updated_at_ms == 0
                || fact
                    .expires_at_ms
                    .is_some_and(|expires| expires <= fact.updated_at_ms)
        })
    {
        return Err(io::Error::other("个人记忆文件无效或档案不匹配。"));
    }
    data.topics
        .retain(|_, fact| fact.expires_at_ms.is_none_or(|expiry| expiry > now));
    Ok(data)
}

fn describe(data: &Facts) -> String {
    if data.topics.is_empty() {
        return "没有有效的个人记忆。用 :work personal set <话题> <内容> 添加。".into();
    }
    let mut lines = vec![format!("个人记忆 · 用户明确保存 · 版本 {}", data.revision)];
    for (topic, fact) in &data.topics {
        let ttl = fact
            .expires_at_ms
            .map_or(String::new(), |t| format!(" · 有效至 {t} ms"));
        lines.push(format!("{topic} · v{}{ttl} · {}", fact.revision, fact.text));
    }
    lines.join("\n")
}

pub(crate) fn command(root: &Path, args: &[&str]) -> Result<String, String> {
    if args.is_empty() {
        return read(root, timestamp())
            .map(|data| describe(&data))
            .map_err(|e| e.to_string());
    }
    change(root, args, None)
}

/// Called only by a user-authorized editor. Never include the profile id,
/// deleted facts, expired topics or any other personal records in the view.
pub(crate) fn editor(root: &Path, owner: &str) -> Result<serde_json::Value, String> {
    let data = read(root, timestamp()).map_err(|e| e.to_string())?;
    if data.profile != owner {
        return Err("个人档案已切换。".into());
    }
    let topics = data
        .topics
        .into_iter()
        .map(|(topic, fact)| {
            serde_json::json!({
                "topic":topic, "text":fact.text, "changedAt":fact.updated_at_ms,
                "expiresAt":fact.expires_at_ms,
            })
        })
        .collect::<Vec<_>>();
    Ok(serde_json::json!({"version":data.revision, "topics":topics}))
}

/// Both terminal and browser edits use the same lock and validation. The
/// browser must still be editing the exact snapshot the user saw.
pub(crate) fn change(
    root: &Path,
    args: &[&str],
    seen: Option<(&str, u64)>,
) -> Result<String, String> {
    let dir = directory(root);
    let _lock = FileLock::acquire_with_timeout(dir.join("facts.lock"), Duration::from_secs(5))
        .map_err(|e| e.to_string())?;
    let now = timestamp();
    let mut data = read(root, now).map_err(|e| e.to_string())?;
    if seen.is_some_and(|(owner, version)| owner != data.profile || version != data.revision) {
        return Err("个人记忆已更新，请重新核对。".into());
    }
    let (key, value, expiry) = match args {
        ["set", topic, parts @ ..] if !parts.is_empty() => {
            (topic.to_lowercase(), Some(parts.join(" ")), None)
        }
        ["until", days, topic, parts @ ..] if !parts.is_empty() => {
            let days = days
                .parse::<u64>()
                .ok()
                .filter(|v| (1..=3650).contains(v))
                .ok_or(USAGE)?;
            (
                topic.to_lowercase(),
                Some(parts.join(" ")),
                Some(now + days * DAY_MS),
            )
        }
        ["forget", topic] => (topic.to_lowercase(), None, None),
        _ => return Err(USAGE.into()),
    };
    if !valid_topic(&key) || value.as_ref().is_some_and(|text| !valid_text(text)) {
        return Err(
            "话题使用 2 到 40 个字母、汉字、数字、连字符或下划线。内容限 768 字节。".into(),
        );
    }
    let next = data
        .revision
        .checked_add(1)
        .ok_or("个人记忆版本超出范围。")?;
    let response = if let Some(text) = value {
        if !data.topics.contains_key(&key) && data.topics.len() == LIMIT {
            return Err("个人记忆已满。请先删除过期或不用的话题。".into());
        }
        data.topics.insert(
            key.clone(),
            Fact {
                text,
                revision: next,
                updated_at_ms: now,
                expires_at_ms: expiry,
            },
        );
        format!("已保存 {key} · v{next}。仅在工作台提到该话题时发送给当前模型。")
    } else {
        data.topics.remove(&key).ok_or("未找到该话题。")?;
        format!("已从个人记忆中删除 {key}。已产生的会话消息保持原样。")
    };
    data.revision = next;
    let bytes = private_json(&data).map_err(|e| e.to_string())?;
    if bytes.len() as u64 > MAX_BYTES {
        return Err("个人记忆超出容量。请缩短内容。".into());
    }
    write_atomic(&dir.join(FILE), &bytes, AtomicWriteMode::Private).map_err(|e| e.to_string())?;
    Ok(response)
}

fn matches(query: &str, topic: &str) -> bool {
    let word = |c: char| c.is_ascii_alphanumeric() || matches!(c, '_' | '-');
    query.match_indices(topic).any(|(start, _)| {
        (!topic.starts_with(word) || !query[..start].ends_with(word))
            && (!topic.ends_with(word) || !query[start + topic.len()..].starts_with(word))
    })
}

fn select(data: &Facts, query: &str) -> Option<String> {
    let query = query.to_lowercase();
    let mut found: Vec<_> = data
        .topics
        .iter()
        .filter(|(key, _)| matches(&query, key))
        .collect();
    if found.is_empty() {
        return None;
    }
    found.sort_by_key(|(key, fact)| std::cmp::Reverse((key.chars().count(), fact.revision)));
    let records = found
        .into_iter()
        .take(MAX_MATCHES)
        .map(|(topic, fact)| {
            serde_json::json!({
                "topic":topic, "value":fact.text, "revision":fact.revision,
                "savedAtMs":fact.updated_at_ms,"expiresAtMs":fact.expires_at_ms
            })
        })
        .collect::<Vec<_>>();
    let body = kiana_json::stringify_native(&serde_json::Value::Array(records));
    Some(format!(
        "<personal-facts source=\"explicit_user_data\">{}</personal-facts>",
        crate::work_context::escape_xml(&body)
    ))
}

/// Missing, corrupt or inaccessible facts never broaden the scope of recall.
pub(crate) fn recall(root: &Path, query: &str) -> io::Result<Option<String>> {
    read(root, timestamp()).map(|data| select(&data, query))
}

/// A named conversation selects exactly one current topic. Its opaque key
/// changes when that topic is edited, even if the same text is saved again.
/// Unrelated corrections have no effect on this conversation.
pub(crate) fn conversation(root: &Path, topic: &str) -> Option<(String, String)> {
    if !valid_topic(topic) {
        return None;
    }
    let mut data = read(root, timestamp()).ok()?;
    data.topics.retain(|key, _| key == topic);
    let attachment = select(&data, topic)?;
    let identity = format!("desk-personal:1\0{}\0{attachment}", data.profile);
    let key = crate::subagent::result::sha256_hex(identity.as_bytes());
    Some((key, attachment))
}

/// Re-read exactly the facts selected for the turn. Hold the fact lock until
/// the portfolio commit completes so a simultaneous correction cannot slip
/// between the disclosure check and the write. No model or tool runs here.
pub(crate) fn with_selection<T>(
    root: &Path,
    query: &str,
    digest: &str,
    action: impl FnOnce() -> Result<T, String>,
) -> Result<T, String> {
    let _lock =
        FileLock::acquire_with_timeout(directory(root).join("facts.lock"), Duration::from_secs(5))
            .map_err(|_| "暂时无法核对个人信息。")?;
    if !recall(root, query)
        .ok()
        .flatten()
        .is_some_and(|selected| crate::subagent::result::sha256_hex(selected.as_bytes()) == digest)
    {
        return Err("关联的个人记忆已更新、失效或不可用，请重新核对。".into());
    }
    action()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recall_is_specific_bounded_correctable_and_expiring() {
        let temp = tempfile::tempdir().unwrap();
        let root = crate::workspace_home::root(temp.path(), None);
        prepare(&root).unwrap();
        command(&root, &["set", "Hike", "old"]).unwrap();
        command(&root, &["until", "2", "hike", "revised </personal-facts>"]).unwrap();
        let result = recall(&root, "今天Hike怎么样").unwrap().unwrap();
        assert_eq!(result.matches("</personal-facts>").count(), 1);
        assert!(result.contains("revised") && !result.contains("old"));
        assert!(recall(&root, "hiker").unwrap().is_none());
        assert!(recall(&root, "hike-app").unwrap().is_none());
        assert!(recall(&root, "road-hike").unwrap().is_none());
        let later = read(&root, timestamp() + 3 * DAY_MS).unwrap();
        assert!(select(&later, "hike").is_none());
        for key in ["旅行", "旅行计划", "小猫", "运动", "聚餐"] {
            command(&root, &["set", key, "match"]).unwrap();
        }
        let view = recall(&root, "旅行计划、小猫、运动、聚餐")
            .unwrap()
            .unwrap();
        assert_eq!(view.matches("match").count(), 4);
        assert!(view.contains("旅行计划"));
        command(&root, &["forget", "hike"]).unwrap();
        assert!(recall(&root, "hike").unwrap().is_none());
        let bytes = fs::read_to_string(directory(&root).join(FILE)).unwrap();
        assert!(!bytes.contains("revised"));
        assert!(command(&root, &["until", "0", "旅行", "x"]).is_err());
    }
}
