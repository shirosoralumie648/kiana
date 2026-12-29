//! Restore to the current session store. A backup is never permission to
//! overwrite a checkout, update a credential or restore a local approval.
mod plan;
pub(super) use super::remote::Reader;
pub(super) use super::{Check, Report, Status};
use super::{
    Result, archives, files,
    keys::{self, Keys},
    remote::{Candidate, Remote, select, select_metadata},
    snapshot::{self, Item},
};
use crate::Output;
use kiana_session_core::session_manager::{create_session_id, get_default_session_dir_path};
pub(super) use plan::Destination;
use plan::{RestoreContext, add_map, apply_maps, destinations, display_plan};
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
    cwd: &Path,
    stream: &str,
) -> Result<Option<PathBuf>> {
    let (item, body) = Item::decode(data)?;
    match item {
        Item::Session {
            mut id,
            created,
            project,
        } => {
            let folder = destination(dir, cwd)?;
            if existing(&folder, &id)? || folder.join(&id).symlink_metadata().is_ok() {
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
            super::archives::restore_with_source(
                &path,
                &id,
                &created,
                cwd,
                body,
                Some((&project, stream)),
            )?;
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
    as_json: bool,
) -> Result<(Vec<PathBuf>, Vec<Destination>)> {
    let cwd = std::env::current_dir().map_err(|_| IO)?;
    run_in(
        dir,
        &cwd,
        remote,
        keys,
        words,
        output,
        !as_json && io::stdin().is_terminal(),
    )
    .await
}

pub(super) async fn run_in(
    dir: &Path,
    cwd: &Path,
    reader: &dyn Reader,
    keys: &Keys,
    words: &[&str],
    output: &Output,
    interactive: bool,
) -> Result<(Vec<PathBuf>, Vec<Destination>)> {
    let mut selector = None;
    let mut policy = Conflict::Ask;
    let mut merge = false;
    let mut maps = std::collections::BTreeMap::new();
    for value in words {
        match *value {
            "--copy" if matches!(policy, Conflict::Ask) => policy = Conflict::Copy,
            "--skip-existing" if matches!(policy, Conflict::Ask) => policy = Conflict::Skip,
            "--merge" if !merge => merge = true,
            arg if arg.starts_with("--map=") => add_map(&mut maps, arg)?,
            name if !name.starts_with('-') && selector.is_none() => selector = Some(name),
            _ => return Err(super::USAGE.into()),
        }
    }
    if merge && !maps.is_empty() {
        return Err(super::USAGE.into());
    }
    let mut selected = select_metadata(reader, keys, selector).await?;
    let candidates = selected
        .iter()
        .map(|(_, candidate)| candidate.clone())
        .collect::<Vec<_>>();
    let mut plan = destinations(&candidates, cwd);
    if !maps.is_empty() {
        apply_maps(&mut plan, &maps)?;
    } else if plan.len() > 1 && !merge {
        output.write_stderr(&format!("恢复计划：\n{}\n", display_plan(&plan)));
        if !interactive {
            return Err("多个会话可能混入当前项目，未写入。请按备份 ID 单独恢复、逐项指定 --map，或明确使用 --merge。".into());
        }
        output.write_stderr("输入 m 合并到当前目录，输入 s 只恢复一个备份，输入 d 逐项指定目录，其他输入取消：[m/s/d] ");
        output.flush().await;
        let mut answer = String::new();
        io::stdin().read_line(&mut answer).map_err(|_| IO)?;
        match answer.trim() {
            "m" => {}
            "s" => {
                output.write_stderr("输入要恢复的备份 ID： ");
                output.flush().await;
                let mut stream = String::new();
                io::stdin().read_line(&mut stream).map_err(|_| IO)?;
                let stream = stream.trim();
                if !plan.iter().any(|row| row.stream == stream) {
                    return Err("没有选择有效备份，未写入。".into());
                }
                plan.retain(|row| row.stream == stream);
                selected.retain(|(_, candidate)| candidate.stream == stream);
            }
            "d" => {
                for row in &mut plan {
                    output.write_stderr(&format!("备份 {} 的绝对项目目录： ", row.stream));
                    output.flush().await;
                    let mut path = String::new();
                    io::stdin().read_line(&mut path).map_err(|_| IO)?;
                    let path = Path::new(path.trim());
                    if !path.is_absolute() {
                        return Err("目录必须是绝对路径，未写入。".into());
                    }
                    row.directory =
                        std::fs::canonicalize(path).map_err(|_| "项目目录不可用，未写入。")?;
                    if !row.directory.is_dir() {
                        return Err("项目目录不可用，未写入。".into());
                    }
                }
            }
            _ => return Err("已取消恢复，未写入。".into()),
        }
    }
    // Explicit maps to the same destination are an intentional merge.
    output.write_stderr(&format!("恢复计划：\n{}\n", display_plan(&plan)));
    let mut saved = Vec::new();
    let context = RestoreContext {
        dir,
        cwd,
        reader,
        keys,
        policy,
        output,
    };
    for (head, candidate) in &selected {
        let result = context.restore_one(head, candidate, &plan).await;
        match result {
            Ok(Some(path)) => {
                if let Some(row) = plan.iter_mut().find(|row| row.stream == candidate.stream) {
                    row.saved = Some(path.clone());
                }
                saved.push(path);
            }
            Ok(None) => {}
            Err(error) if saved.is_empty() => return Err(error),
            Err(error) => {
                let paths = saved
                    .iter()
                    .map(|path: &PathBuf| path.to_string_lossy().replace(char::is_control, " "))
                    .collect::<Vec<_>>()
                    .join("\n");
                return Err(format!(
                    "恢复中断：{error}\n此前已恢复 {} 项：\n{paths}",
                    saved.len()
                ));
            }
        }
    }
    Ok((saved, plan))
}

const NO_KEY: &str = "无法试还原：本机没有可用的备份密钥。下一步：在原设备执行 kiana backup key export <新文件>，通过私密渠道传到本机后执行 kiana backup key import <新文件>，再运行 kiana backup restore --dry-run。";
const CONFLICT_HINT: &str = "正式恢复时本机已有同名内容，可运行 kiana backup restore --copy 另存副本，或加 --skip-existing 跳过。";
const MISSING_HINT: &str = "备份引用了未包含的归档内容，无法从这份备份找回。请回到原设备确认归档存在，并将 backup.content 设为 full、backup.scope 设为 sessionsAndArtifacts 或 projects 后重新执行 kiana backup now。";
const NEWER_HINT: &str = "备份由更新版本的 Kiana 写入，当前版本无法读取。请升级 Kiana 后重试试还原，不要用当前版本直接恢复。";
const FAILED_HINT: &str = "该备份无法完整读取，可能已损坏或分片不完整。请用 kiana backup status 查看其他完整备份，或回到原设备重新执行 kiana backup now。";
const TEXT_ONLY_HINT: &str = "这份备份只有会话文字，工具记录与会话归档未包含。需要完整记录时，请将 backup.content 设为 full、backup.scope 设为 sessionsAndArtifacts 或 projects 后重新执行 kiana backup now。";
const NO_ARTIFACT_HINT: &str = "这份备份未包含交付文件。需要一并检查交付文件时，请将 backup.scope 设为 sessionsAndArtifacts 或 projects 后重新执行 kiana backup now。";
pub(super) async fn trial(
    dir: &Path,
    remote: &Remote,
    keys: &Keys,
    words: &[&str],
) -> Result<Report> {
    let mut selector = None;
    let mut merge = false;
    let mut maps = std::collections::BTreeMap::new();
    for value in words {
        match *value {
            "--dry-run" => {}
            "--merge" if !merge => merge = true,
            arg if arg.starts_with("--map=") => add_map(&mut maps, arg)?,
            name if !name.starts_with('-') && selector.is_none() => selector = Some(name),
            _ => return Err(super::USAGE.into()),
        }
    }
    if merge && !maps.is_empty() {
        return Err(super::USAGE.into());
    }
    let scratch = tempfile::tempdir().map_err(|_| "无法创建隔离临时目录。".to_owned())?;
    let cwd = std::env::current_dir().map_err(|_| "无法读取当前工作目录。".to_owned())?;
    if maps.is_empty() {
        return trial_in(dir, &cwd, remote, keys, selector, scratch.path()).await;
    }
    let candidates = select(remote, keys, selector).await?;
    let mut plan = destinations(&candidates, &cwd);
    apply_maps(&mut plan, &maps)?;
    Ok(check_plan(dir, &cwd, &candidates, scratch.path(), plan))
}

pub(super) async fn trial_in(
    dir: &Path,
    cwd: &Path,
    reader: &dyn Reader,
    keys: &Keys,
    selector: Option<&str>,
    scratch: &Path,
) -> Result<Report> {
    let candidates = select(reader, keys, selector).await?;
    Ok(check_in(dir, cwd, &candidates, scratch))
}

fn check_in(dir: &Path, cwd: &Path, candidates: &[Candidate], scratch: &Path) -> Report {
    check_plan(dir, cwd, candidates, scratch, destinations(candidates, cwd))
}

fn check_plan(
    dir: &Path,
    cwd: &Path,
    candidates: &[Candidate],
    scratch: &Path,
    plan: Vec<Destination>,
) -> Report {
    let (items, temp_cleaned) = match tempfile::tempdir_in(scratch) {
        Ok(temp) => {
            let root = temp.path().to_path_buf();
            let items = candidates
                .iter()
                .enumerate()
                .map(|(index, candidate)| {
                    let base = root.join(format!("item-{index}"));
                    let target = plan
                        .iter()
                        .find(|row| row.stream == candidate.stream)
                        .map(|row| row.directory.as_path())
                        .unwrap_or(cwd);
                    inspect(dir, target, candidate, &base)
                })
                .collect::<Vec<_>>();
            let cleaned = temp.close().is_ok() && !root.exists();
            (items, cleaned)
        }
        Err(_) => (
            candidates
                .iter()
                .map(|candidate| {
                    verdict(candidate, Status::Failed, "无法创建隔离临时目录。".into())
                })
                .collect::<Vec<_>>(),
            false,
        ),
    };
    let mut report = report(items, temp_cleaned, candidates);
    report.destinations = plan;
    report
}

fn inspect(dir: &Path, cwd: &Path, candidate: &Candidate, base: &Path) -> Check {
    if let Some(error) = &candidate.error {
        let status = if candidate.newer {
            Status::Incompatible
        } else {
            Status::Failed
        };
        return verdict(candidate, status, error.clone());
    }
    let Some(bytes) = &candidate.data else {
        return verdict(candidate, Status::Failed, "没有读取到备份内容。".into());
    };
    let (item, body) = match Item::decode(bytes) {
        Ok(value) => value,
        Err(error) => {
            let status = if snapshot::newer_item(bytes) {
                Status::Incompatible
            } else {
                Status::Failed
            };
            return verdict(candidate, status, error);
        }
    };
    match item {
        Item::Session { id, created, .. } => {
            inspect_session(dir, cwd, candidate, base, &id, &created, body)
        }
        Item::Artifact { project, name } => {
            inspect_artifact(dir, candidate, base, &project, &name, body)
        }
    }
}

fn inspect_session(
    dir: &Path,
    cwd: &Path,
    candidate: &Candidate,
    base: &Path,
    id: &str,
    created: &str,
    body: &[u8],
) -> Check {
    if let Err(error) = archives::verify_session(base, id, created, body) {
        let status = if snapshot::newer_body(payload(body)) || archives::newer_archive(body) {
            Status::Incompatible
        } else {
            Status::Failed
        };
        return verdict(candidate, status, error);
    }
    let conflict = session_conflict(dir, cwd, id);
    let missing = archives::missing(body);
    if !missing.is_empty() {
        let mut detail = format!("引用的归档未包含在备份中：{}。", missing.join("、"));
        if conflict {
            detail.push_str("本机已有同名内容。");
        }
        let mut check = verdict(candidate, Status::Missing, detail);
        if conflict {
            check.hint = format!("{CONFLICT_HINT}\n{}", check.hint);
        }
        return check;
    }
    if conflict {
        return verdict(candidate, Status::Conflict, "本机已有同名内容。".into());
    }
    let mut check = verdict(
        candidate,
        Status::Restorable,
        "已在隔离临时目录中成功读取、解密并解析。".into(),
    );
    if !snapshot::has_history(payload(body)) && !body.contains(&archives::SEPARATOR) {
        check.hint = TEXT_ONLY_HINT.into();
    }
    check
}

fn inspect_artifact(
    dir: &Path,
    candidate: &Candidate,
    base: &Path,
    project: &str,
    name: &str,
    body: &[u8],
) -> Check {
    if let Err(error) = files::verify_artifact(base, project, name, body) {
        return verdict(candidate, Status::Failed, error.to_string());
    }
    if files::artifact_exists(dir, project, name) {
        return verdict(
            candidate,
            Status::Conflict,
            "本机恢复目录已有同名交付文件。".into(),
        );
    }
    verdict(
        candidate,
        Status::Restorable,
        "已在隔离临时目录中成功读取并校验交付文件。".into(),
    )
}

fn verdict(candidate: &Candidate, status: Status, detail: String) -> Check {
    let hint = match status {
        Status::Restorable => "",
        Status::Conflict => CONFLICT_HINT,
        Status::Missing => MISSING_HINT,
        Status::Incompatible => NEWER_HINT,
        Status::Failed => FAILED_HINT,
    };
    Check {
        stream: candidate.stream.clone(),
        label: candidate.label.clone(),
        kind: candidate.kind,
        project: candidate.project.clone(),
        status,
        detail,
        hint: hint.into(),
    }
}

fn report(items: Vec<Check>, temp_cleaned: bool, candidates: &[Candidate]) -> Report {
    let bodies = candidates
        .iter()
        .filter(|candidate| candidate.kind == Some("session"))
        .filter_map(|candidate| candidate.data.as_deref())
        .collect::<Vec<_>>();
    let has_session = candidates
        .iter()
        .any(|candidate| candidate.kind == Some("session"));
    let has_artifact = candidates
        .iter()
        .any(|candidate| candidate.kind == Some("artifact"));
    let with_history = bodies
        .iter()
        .any(|body| snapshot::has_history(payload(body)));
    let has_archive = bodies
        .iter()
        .any(|body| body.contains(&archives::SEPARATOR));
    let mut not_included = Vec::new();
    if !has_session {
        not_included.push("会话记录".into());
    }
    if !has_artifact {
        not_included.push("交付文件（deliverables）".into());
    }
    if has_session && !bodies.is_empty() {
        if !has_archive {
            not_included.push("会话归档内容".into());
        }
        if !with_history {
            not_included.push("工具记录（本备份只有会话文字）".into());
        }
    }
    not_included.push("定时任务、审批权限、登录凭据、设置与仓库/工作树".into());
    let mut hints = Vec::new();
    if !has_artifact {
        hints.push(NO_ARTIFACT_HINT.into());
    }
    if !bodies.is_empty() && !with_history && !has_archive {
        hints.push(TEXT_ONLY_HINT.into());
    }
    if items.iter().any(|check| check.status == Status::Conflict) {
        hints.push(CONFLICT_HINT.into());
    }
    if items.iter().any(|check| check.status == Status::Missing) {
        hints.push(MISSING_HINT.into());
    }
    if items
        .iter()
        .any(|check| check.status == Status::Incompatible)
    {
        hints.push(NEWER_HINT.into());
    }
    if items.iter().any(|check| check.status == Status::Failed) {
        hints.push(FAILED_HINT.into());
    }
    if !items.is_empty() && items.iter().all(|check| check.status == Status::Restorable) {
        hints.push(
            "以上项目均可在隔离目录中打开。确认后请另行运行 kiana backup restore 正式恢复；本命令没有改动现有目录。"
                .into(),
        );
    }
    if !temp_cleaned {
        hints.push("临时目录未能确认清理，请检查系统临时目录并手动删除残留。".into());
    }
    Report {
        items,
        destinations: Vec::new(),
        not_included,
        hints,
        temp_cleaned,
        notes: super::NOTES.iter().map(|note| (*note).to_owned()).collect(),
    }
}

fn payload(body: &[u8]) -> &[u8] {
    body.split(|b| *b == archives::SEPARATOR)
        .next()
        .unwrap_or_default()
}

fn session_conflict(dir: &Path, cwd: &Path, id: &str) -> bool {
    let folder = get_default_session_dir_path(&cwd.to_string_lossy(), &dir.to_string_lossy());
    let Some(name) = Path::new(&folder).file_name().and_then(|s| s.to_str()) else {
        return true;
    };
    let bucket = dir.join("sessions").join(name);
    existing(&bucket, id).unwrap_or(true) || bucket.join(id).symlink_metadata().is_ok()
}

pub(super) fn key_hint(dir: &Path, id: &str, error: String) -> String {
    if keys::local(dir, id) {
        return error;
    }
    format!("{NO_KEY}\n（原始错误：{error}）")
}

pub(super) fn load_keys(dir: &Path, server: &Remote) -> Result<Keys> {
    let id = keys::account(&server.session);
    server
        .keys(dir, false)
        .map_err(|error| key_hint(dir, &id, error))
}
