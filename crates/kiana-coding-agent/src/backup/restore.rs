//! Restore to the current session store. A backup is never permission to
//! overwrite a checkout, update a credential or restore a local approval.
use super::{
    Result, files,
    keys::Keys,
    remote::Remote,
    snapshot::{self, Item},
};
use crate::Output;
use kiana_protocol::mesh_sync::backup::ZERO;
use kiana_session_core::session_manager::{create_session_id, get_default_session_dir_path};
use std::{
    io::{self, IsTerminal},
    path::{Path, PathBuf},
};

const IO: &str = "无法恢复，目标目录不可用或文件已存在。";
#[derive(Clone, Copy)]
enum Conflict {
    Copy,
    Skip,
    Ask,
}

async fn copy(policy: Conflict, label: &str, output: &Output) -> Result<bool> {
    match policy {
        Conflict::Copy => return Ok(true),
        Conflict::Skip => return Ok(false),
        Conflict::Ask => {}
    }
    if !io::stdin().is_terminal() {
        return Err(
            "本机已有同名内容。请在终端确认，或指定 --copy 创建副本、--skip-existing 跳过。".into(),
        );
    }
    output.write_stderr(&format!("本机已有 {label}。创建新副本并保留原件？[y/N] "));
    output.flush().await;
    let mut reply = String::new();
    io::stdin().read_line(&mut reply).map_err(|_| IO)?;
    Ok(matches!(
        reply.trim().to_ascii_lowercase().as_str(),
        "y" | "yes" | "是"
    ))
}

fn destination(dir: &Path, cwd: &Path) -> Result<PathBuf> {
    let folder = get_default_session_dir_path(&cwd.to_string_lossy(), &dir.to_string_lossy());
    let sessions = files::child(dir, "sessions").map_err(|_| IO)?;
    let name = Path::new(&folder)
        .file_name()
        .and_then(|s| s.to_str())
        .ok_or(IO)?;
    files::child(&sessions, name).map_err(|_| IO.into())
}

fn existing(folder: &Path, id: &str) -> Result<bool> {
    for path in files::entries(folder).map_err(|_| IO)? {
        let Some(name) = path.file_name().and_then(|s| s.to_str()) else {
            continue;
        };
        if name.ends_with(&format!("_{id}.jsonl")) || name == format!("{id}.jsonl") {
            return Ok(true);
        }
        if !name.ends_with(".jsonl") || !path.is_file() {
            continue;
        }
        use std::io::{BufRead, Read};
        let raw = std::fs::File::open(&path).map_err(|_| IO)?;
        let mut header = String::new();
        if io::BufReader::new(raw.take(16384))
            .read_line(&mut header)
            .is_ok()
            && serde_json::from_str::<serde_json::Value>(&header)
                .is_ok_and(|v| v["type"] == "session" && v["id"] == id)
        {
            return Ok(true);
        }
    }
    Ok(false)
}

async fn save(
    dir: &Path,
    data: &[u8],
    policy: Conflict,
    output: &Output,
) -> Result<Option<PathBuf>> {
    let (item, body) = Item::decode(data)?;
    match item {
        Item::Session {
            mut id, created, ..
        } => {
            let cwd = std::env::current_dir().map_err(|_| IO)?;
            let folder = destination(dir, &cwd)?;
            if existing(&folder, &id)? {
                if !copy(policy, &id, output).await? {
                    return Ok(None);
                }
                id = create_session_id();
            }
            let stamp = chrono::DateTime::parse_from_rfc3339(&created)
                .map_err(|_| IO)?
                .with_timezone(&chrono::Utc)
                .format("%Y-%m-%dT%H-%M-%S-%3fZ");
            let path = folder.join(format!("{stamp}_{id}.jsonl"));
            let bytes = snapshot::restore_session(&id, &created, &cwd, body)?;
            files::write_new(&path, &bytes).map_err(|_| IO)?;
            Ok(Some(path))
        }
        Item::Artifact { project, name } => {
            let inbox = files::child(dir, "restored").map_err(|_| IO)?;
            let mut folder = files::child(&inbox, &project).map_err(|_| IO)?;
            let mut parts = name.split('/');
            let file = parts.next_back().ok_or(IO)?;
            for part in parts {
                folder = files::child(&folder, part).map_err(|_| IO)?;
            }
            let mut path = folder.join(file);
            if path.symlink_metadata().is_ok() {
                if !copy(policy, file, output).await? {
                    return Ok(None);
                }
                path = folder.join(format!("{}-{file}", create_session_id()));
            }
            files::write_new(&path, body).map_err(|_| IO)?;
            Ok(Some(path))
        }
    }
}

pub(super) async fn run(
    dir: &Path,
    remote: &Remote,
    keys: &Keys,
    words: &[&str],
    output: &Output,
) -> Result<Vec<PathBuf>> {
    let mut selector = None;
    let mut policy = Conflict::Ask;
    for value in words {
        match *value {
            "--copy" if matches!(policy, Conflict::Ask) => policy = Conflict::Copy,
            "--skip-existing" if matches!(policy, Conflict::Ask) => policy = Conflict::Skip,
            name if !name.starts_with('-') && selector.is_none() => selector = Some(name),
            _ => return Err(super::USAGE.into()),
        }
    }
    let mut heads = remote
        .heads
        .values()
        .filter(|h| h.committed > 0)
        .collect::<Vec<_>>();
    heads.sort_by_key(|h| std::cmp::Reverse(h.updated_at));
    let mut seen = std::collections::BTreeSet::new();
    let mut saved = Vec::new();
    for head in heads {
        let first = remote.read_part(head, 0, keys, ZERO).await?;
        let (item, _) = Item::decode(&first.1)?;
        if keys.name(&format!("project/{}", item.project())) != head.project {
            return Err("备份项目标识不一致。".into());
        }
        if let Some(name) = selector
            && name != head.stream
            && name != item.label()
            && name != item.project()
        {
            continue;
        }
        if !seen.insert(item.identity()) {
            continue;
        }
        let bytes = remote.restore(head, keys, first).await?;
        if let Some(path) = save(dir, &bytes, policy, output).await? {
            saved.push(path);
        }
    }
    if seen.is_empty() {
        return Err("没有匹配的完整备份。请用 kiana backup status 查看可恢复的记录。".into());
    }
    Ok(saved)
}
