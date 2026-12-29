//! Attach only scoped, referenced outputs to an explicitly full, artifact-enabled
//! export. The encrypted session is the unit of recovery and conflict handling.
//! Recovery never interprets an archive URI as a relative filesystem path.
use super::{Result, files, portable, snapshot};
use kiana_core::artifact_store::{ARTIFACT_SCHEME, ArtifactStore};
use kiana_protocol::mesh_sync::backup::MAX_STREAM;
use kiana_session_core::session_manager::{CURRENT_SESSION_VERSION, get_default_session_dir_path};
use kiana_tools::definition::archive::{restored_id, scope_id};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

const INVALID: &str = "无法安全备份或恢复会话归档。请检查会话目录和归档完整性。";
// A raw RS byte cannot occur in a JSON string or in the legacy JSONL payload.
pub(super) const SEPARATOR: u8 = 0x1e;
const RECOVERED: &str = "recovered-owners.json";

#[derive(Clone, Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
enum Owner {
    Agent,
    Home,
    Work { work: i64, uid: Option<String> },
}

impl Owner {
    fn key(&self, id: &str, cwd: &str) -> Result<String> {
        let (work, uid) = match self {
            Self::Agent => (None, None),
            Self::Home => (None, Some(format!("pm-home:{id}"))),
            Self::Work { work, uid } => {
                if *work <= 0
                    || uid.as_ref().is_some_and(|s| {
                        s.is_empty()
                            || s.len() > 256
                            || s.chars().any(char::is_control)
                            || portable::credential(s)
                            || s.contains(['/', '\\'])
                    })
                {
                    return Err(INVALID.into());
                }
                (Some(*work), uid.clone())
            }
        };
        Ok(scope_id(id, cwd, work, uid.as_deref()))
    }
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Entry {
    owner: Owner,
    id: String,
    body: String,
}

fn references(text: &str, refs: &mut BTreeSet<String>) {
    for tail in text.split(ARTIFACT_SCHEME).skip(1) {
        // o + 24 hex digits + dash + 32 hex digits, never a disk path.
        if let Some(id) = tail.get(..58)
            && restored_id("", id).is_some()
        {
            refs.insert(id.to_owned());
        }
    }
}

fn collect_strings(value: &Value, refs: &mut BTreeSet<String>) {
    match value {
        Value::String(text) => references(text, refs),
        Value::Array(values) => {
            for value in values {
                collect_strings(value, refs);
            }
        }
        Value::Object(map) => {
            for value in map.values() {
                collect_strings(value, refs);
            }
        }
        _ => {}
    }
}

/// 试还原用：找出会话正文引用、但备份附加段里没有随附的归档编号。
pub(super) fn missing(body: &[u8]) -> Vec<String> {
    let mut chunks = body.split(|b| *b == SEPARATOR);
    let payload = chunks.next().unwrap_or_default();
    let mut present = BTreeSet::new();
    for chunk in chunks {
        if let Ok(entry) = serde_json::from_slice::<Entry>(chunk) {
            present.insert(entry.id);
        }
    }
    let mut refs = BTreeSet::new();
    for row in payload.split(|b| *b == b'\n') {
        let Ok(turn) = serde_json::from_slice::<snapshot::Turn>(row) else {
            continue;
        };
        match turn.history {
            Some(
                super::history::History::Tool { .. } | super::history::History::Compaction { .. },
            ) => references(&turn.text, &mut refs),
            Some(super::history::History::Assistant { calls, .. }) => {
                for call in calls {
                    collect_strings(&call.arguments, &mut refs);
                }
            }
            _ => {}
        }
    }
    refs.difference(&present).cloned().collect()
}

/// 试还原用：归档附加段是否含当前版本不认识的字段或归属类型。
pub(super) fn newer_archive(body: &[u8]) -> bool {
    body.split(|b| *b == SEPARATOR).skip(1).any(|chunk| {
        let Ok(Value::Object(map)) = serde_json::from_slice::<Value>(chunk) else {
            return false;
        };
        if snapshot::extra(&map, &["owner", "id", "body"]) {
            return true;
        }
        let Some(Value::Object(owner)) = map.get("owner") else {
            return false;
        };
        let allowed = match owner.get("kind").and_then(Value::as_str) {
            Some("agent" | "home") => &["kind"][..],
            Some("work") => &["kind", "work", "uid"][..],
            Some(_) => return true,
            None => return false,
        };
        snapshot::extra(owner, allowed)
    })
}

fn inventory(
    id: &str,
    cwd: &str,
    bytes: &[u8],
    payload: &[u8],
) -> Result<(BTreeMap<String, Owner>, BTreeSet<String>)> {
    let mut owners = BTreeMap::new();
    let mut refs = BTreeSet::new();
    let mut selected = BTreeSet::new();
    // Tool rows have already gone through pairing, privacy and content selection.
    for row in payload.split(|b| *b == b'\n') {
        if let Ok(turn) = serde_json::from_slice::<snapshot::Turn>(row)
            && matches!(
                turn.history,
                Some(
                    super::history::History::Tool { .. }
                        | super::history::History::Compaction { .. }
                )
            )
        {
            references(&turn.text, &mut refs);
            selected.insert(turn.id);
        }
    }
    for owner in [Owner::Agent, Owner::Home] {
        owners.insert(owner.key(id, cwd)?, owner);
    }
    for line in bytes.split(|b| *b == b'\n') {
        let Ok(row) = serde_json::from_slice::<Value>(line) else {
            continue;
        };
        if snapshot::private(&row) || snapshot::private(&row["data"]) {
            continue;
        }
        let data = &row["data"];
        match (row["type"].as_str(), row["customType"].as_str()) {
            (Some("message"), _)
                if row["id"].as_str().is_some_and(|id| selected.contains(id))
                    && row["message"]["role"] == "toolResult" =>
            {
                let details = &row["message"]["details"];
                for value in [&details["archiveUri"], &details["outputArchive"]["uri"]] {
                    if let Some(uri) = value.as_str() {
                        references(uri, &mut refs);
                    }
                }
            }
            (Some("custom"), Some("kiana.work.focus")) => {
                let Some(work) = data["workId"]
                    .as_i64()
                    .or_else(|| data["workId"].as_str()?.parse().ok())
                else {
                    continue;
                };
                let owner = Owner::Work {
                    work,
                    uid: data["workUid"].as_str().map(str::to_owned),
                };
                if let Ok(key) = owner.key(id, cwd) {
                    owners.insert(key, owner);
                }
            }
            (Some("context_edit"), _) => {
                if let Some(text) = row["replacement"]["content"].as_str() {
                    references(text, &mut refs);
                }
            }
            (Some("custom"), Some("kiana.work.compile" | "kiana.work.context_checkpoint")) => {
                if let Some(summary) = data["summary"].as_str() {
                    references(summary, &mut refs);
                }
                if let Some(ids) = data["archiveIds"].as_array() {
                    for uri in ids.iter().filter_map(Value::as_str) {
                        references(uri, &mut refs);
                    }
                }
            }
            _ => {}
        }
    }
    Ok((owners, refs))
}

pub(super) fn append(
    agent: &Path,
    path: &Path,
    head: &Value,
    bytes: &[u8],
    payload: &mut Vec<u8>,
) -> Result<()> {
    let session = head["id"].as_str().ok_or(INVALID)?;
    let cwd = head["cwd"].as_str().ok_or(INVALID)?;
    if !files::safe_name(session) {
        return Err(INVALID.into());
    }
    let dir = path.parent().ok_or(INVALID)?.join(session);
    let (mut owners, mut refs) = inventory(session, cwd, bytes, payload)?;
    // Portable history intentionally has no executable Work or PM state. A
    // second full backup can still carry recovered references without
    // manufacturing a focus marker, granting access or trusting disk paths.
    let files = files::entries(&dir).map_err(|_| INVALID)?;
    let index = dir.join(RECOVERED);
    if files.contains(&index) {
        let raw = files::relative(
            agent,
            index.strip_prefix(agent).map_err(|_| INVALID)?,
            MAX_STREAM,
        )
        .map_err(|_| INVALID)?;
        let recovered: BTreeMap<String, Owner> =
            serde_json::from_slice(&raw).map_err(|_| INVALID)?;
        for (id, owner) in recovered {
            let key = owner.key(session, cwd)?;
            restored_id(&key, &id).ok_or(INVALID)?;
            owners.insert(key, owner);
            refs.insert(id);
        }
    }
    if refs.is_empty() {
        return Ok(());
    }
    let mapper = portable::Mapper {
        project: cwd,
        agent,
    };
    let mut saved = BTreeSet::new();
    for file in files {
        let Some((disk, tool)) = file
            .file_name()
            .and_then(|s| s.to_str())
            .and_then(|s| s.strip_suffix(".log"))
            .and_then(|s| s.split_once('.'))
        else {
            continue;
        };
        if tool.is_empty()
            || tool.len() > 64
            || !tool
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
        {
            continue;
        }
        let Some((scope, _)) = disk.split_once('-') else {
            continue;
        };
        let Some(owner) = owners.get(scope) else {
            continue;
        };
        let id = disk
            .split_once("-r-")
            .map_or(disk, |(_, original)| original);
        if !refs.contains(id) || restored_id(scope, id).as_deref() != Some(disk) {
            continue;
        }
        if !saved.insert(id.to_owned()) {
            return Err(INVALID.into());
        }
        let raw = files::relative(
            agent,
            file.strip_prefix(agent).map_err(|_| INVALID)?,
            MAX_STREAM.saturating_sub(payload.len() as u64),
        )
        .map_err(|_| INVALID)?;
        let entry = Entry {
            id: id.to_owned(),
            owner: owner.clone(),
            body: mapper.export(std::str::from_utf8(&raw).map_err(|_| INVALID)?),
        };
        payload.push(SEPARATOR);
        payload.extend(
            kiana_json::stringify_native(&serde_json::to_value(&entry).map_err(|_| INVALID)?)
                .as_bytes(),
        );
        if payload.len() as u64 > MAX_STREAM {
            return Err("会话及归档超过备份大小上限。".into());
        }
    }
    Ok(())
}

pub(super) fn restore(
    path: &Path,
    session: &str,
    created: &str,
    cwd: &Path,
    body: &[u8],
) -> Result<()> {
    restore_with_source(path, session, created, cwd, body, None)
}

pub(super) fn restore_with_source(
    path: &Path,
    session: &str,
    created: &str,
    cwd: &Path,
    body: &[u8],
    source: Option<(&str, &str)>,
) -> Result<()> {
    let mut chunks = body.split(|b| *b == SEPARATOR);
    let mut bytes =
        snapshot::restore_session(session, created, cwd, chunks.next().ok_or(INVALID)?)?;
    if let Some((project, stream)) = source {
        let entry = serde_json::json!({"type":"custom", "customType":"kiana.backup.source.v1",
            "data":{"project":project,"stream":stream}, "id":kiana_session_core::session_manager::create_session_id(),
            "parentId":null,"timestamp":created});
        let row = kiana_json::js_object::stringify(&entry);
        let pos = bytes.iter().position(|&b| b == b'\n').ok_or(INVALID)? + 1;
        bytes.splice(pos..pos, row.bytes().chain(std::iter::once(b'\n')));
    }
    let folder = path.parent().ok_or(INVALID)?;
    if !files::safe_name(session) || folder.join(session).symlink_metadata().is_ok() {
        return Err(INVALID.into());
    }
    if path.symlink_metadata().is_ok() {
        return Err(INVALID.into());
    }
    let mut chunks = chunks.peekable();
    if chunks.peek().is_none() {
        return files::write_new(path, &bytes).map_err(|_| INVALID.into());
    }
    // Validate all entries and create their private, redacted files off
    // to the side. Do not publish a journal until every output is ready.
    let staging = tempfile::tempdir_in(folder).map_err(|_| INVALID)?;
    let store = ArtifactStore::new(staging.path(), session).map_err(|_| INVALID)?;
    let mut recovered = BTreeMap::new();
    for chunk in chunks {
        let entry: Entry = serde_json::from_slice(chunk).map_err(|_| INVALID)?;
        if recovered
            .insert(entry.id.clone(), entry.owner.clone())
            .is_some()
        {
            return Err(INVALID.into());
        }
        let scope = entry.owner.key(session, cwd.to_str().ok_or(INVALID)?)?;
        let disk = restored_id(&scope, &entry.id).ok_or(INVALID)?;
        let text = portable::restore(&entry.body, cwd);
        store
            .save_with_id(&disk, "recovered", &text)
            .map_err(|_| INVALID)?;
    }
    files::write_new(
        &store.root().join(RECOVERED),
        kiana_json::stringify_native(&serde_json::to_value(&recovered).map_err(|_| INVALID)?)
            .as_bytes(),
    )
    .map_err(|_| INVALID)?;
    let dest = folder.join(session);
    #[cfg(unix)]
    let builder = {
        use std::os::unix::fs::DirBuilderExt;
        let mut builder = std::fs::DirBuilder::new();
        builder.mode(0o700);
        builder
    };
    #[cfg(not(unix))]
    let builder = std::fs::DirBuilder::new();
    builder.create(&dest).map_err(|_| INVALID)?;
    let mut published = Vec::new();
    let mut install = || -> Result<()> {
        for source in files::entries(store.root()).map_err(|_| INVALID)? {
            let target = dest.join(source.file_name().ok_or(INVALID)?);
            std::fs::hard_link(&source, &target).map_err(|_| INVALID)?;
            published.push(target);
        }
        files::write_new(path, &bytes).map_err(|_| INVALID.into())
    };
    if let Err(error) = install() {
        for target in published {
            let _ = std::fs::remove_file(target);
        }
        let _ = std::fs::remove_dir(dest);
        return Err(error);
    }
    Ok(())
}

/// 试还原用：在隔离临时目录走真实恢复路径写入会话，再读回解析确认能打开。
pub(super) fn verify_session(base: &Path, id: &str, created: &str, body: &[u8]) -> Result<()> {
    std::fs::create_dir_all(base).map_err(|_| INVALID)?;
    let agent = files::child(base, "agent").map_err(|_| INVALID)?;
    let cwd = files::child(base, "cwd").map_err(|_| INVALID)?;
    let default = get_default_session_dir_path(&cwd.to_string_lossy(), &agent.to_string_lossy());
    let name = Path::new(&default)
        .file_name()
        .and_then(|s| s.to_str())
        .ok_or(INVALID)?;
    let sessions = files::child(&agent, "sessions").map_err(|_| INVALID)?;
    let folder = files::child(&sessions, name).map_err(|_| INVALID)?;
    let path = folder.join(format!("{id}.jsonl"));
    restore(&path, id, created, &cwd, body)?;
    let raw = files::read(&path, MAX_STREAM, false).map_err(|_| INVALID)?;
    let mut lines = raw.split(|&b| b == b'\n').filter(|line| !line.is_empty());
    let header: Value =
        serde_json::from_slice(lines.next().ok_or(INVALID)?).map_err(|_| INVALID)?;
    if header["type"] != "session"
        || header["id"] != id
        || header["version"].as_f64() != Some(CURRENT_SESSION_VERSION)
    {
        return Err(INVALID.into());
    }
    for line in lines {
        serde_json::from_slice::<Value>(line).map_err(|_| INVALID)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests;
