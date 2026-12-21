//! This index contains only source session IDs and an opaque generation.
//! All task metadata, evidence and verdicts stay in their original ledgers.
use super::AgentSession;
use kiana_config::atomic_file::{AtomicWriteMode, write_atomic};
use kiana_core::file_lock::FileLock;
use serde::{Deserialize, Serialize};
use std::{
    fs,
    path::{Path, PathBuf},
    time::Duration,
};

const INVALID: &str = "无法读取当前项目的履历索引。";
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Sources {
    pub generation: String,
    pub sessions: Vec<String>,
}

fn file(s: &AgentSession) -> Result<PathBuf, String> {
    let workspace = std::fs::canonicalize(&s.core.cwd).map_err(|_| INVALID)?;
    let key = crate::subagent::result::sha256_json(&serde_json::json!(
        workspace.to_str().ok_or(INVALID)?
    ));
    Ok(s.settings_manager()
        .agent_dir()
        .join("work-performance")
        .join(format!("{key}.json")))
}
fn normal(id: &str) -> bool {
    (1..=256).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}
fn load(file: &Path) -> Result<Option<Sources>, String> {
    let directory = file.parent().ok_or(INVALID)?;
    for path in [directory, file] {
        let meta = match path.symlink_metadata() {
            Ok(meta) => meta,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            _ => return Err(INVALID.into()),
        };
        if path == directory && !meta.is_dir()
            || path == file && (!meta.is_file() || meta.len() > 128 * 1024)
        {
            return Err(INVALID.into());
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            if meta.mode() & 0o077 != 0 || path == file && meta.nlink() != 1 {
                return Err(INVALID.into());
            }
        }
    }
    let value: Sources =
        serde_json::from_slice(&fs::read(file).map_err(|_| INVALID)?).map_err(|_| INVALID)?;
    if value.sessions.len() > 256
        || uuid::Uuid::parse_str(&value.generation).is_err()
        || !value.sessions.iter().all(|s| normal(s))
    {
        return Err(INVALID.into());
    }
    Ok(Some(value))
}
pub(super) fn sources(s: &AgentSession) -> Result<Option<Sources>, String> {
    load(&file(s)?)
}
pub(super) fn register(s: &AgentSession, session: Option<&str>) -> Result<String, String> {
    let file = file(s)?;
    if let (Some(id), Some(index)) = (session, load(&file)?)
        && index.sessions.iter().any(|v| v == id)
    {
        return Ok(index.generation);
    }
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder
        .create(file.parent().ok_or(INVALID)?)
        .map_err(|_| INVALID)?;
    let _guard =
        FileLock::acquire_with_timeout(file.with_extension("lock"), Duration::from_secs(1))
            .map_err(|_| INVALID)?;
    let mut index = match (session, load(&file)?) {
        (Some(_), Some(index)) => index,
        _ => Sources {
            generation: uuid::Uuid::new_v4().to_string(),
            sessions: Vec::new(),
        },
    };
    if let Some(id) = session {
        if !normal(id) {
            return Err(INVALID.into());
        }
        index.sessions.retain(|s| s != id);
        index.sessions.push(id.to_owned());
        if index.sessions.len() > 256 {
            index.sessions.remove(0);
        }
    }
    let encoded = kiana_json::stringify_native(&serde_json::to_value(&index).map_err(|_| INVALID)?);
    write_atomic(&file, encoded.as_bytes(), AtomicWriteMode::Private).map_err(|_| INVALID)?;
    Ok(index.generation)
}
