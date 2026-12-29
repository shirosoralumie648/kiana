//! Plan a branch rewind from the tool effects that actually ran on that branch.

use super::*;
use crate::checkpoint::history::{FileRevision, RestoreHistory, ToolFileChange};

const MAX_MERGE_DISK_BYTES: u64 = 2 * 1024 * 1024;

pub(in crate::checkpoint) fn classify_history(
    git: &GitRunner<'_>,
    snapshot: &BTreeMap<String, TreeEntry>,
    batch: &mut Option<BatchReader>,
    workdir: &Path,
    changed: &[String],
    history: &RestoreHistory,
    report: &mut RestoreReport,
) -> Result<RestorePlan, CheckpointError> {
    let mut plan = RestorePlan {
        to_restore: Vec::new(),
        expected_disk_sha: HashMap::new(),
        history_contents: HashMap::new(),
        retain_in: HashMap::new(),
    };
    let mut paths = BTreeMap::<&str, Vec<&ToolFileChange>>::new();
    let mut peers = Vec::new();
    let mut blocked = HashSet::new();
    if history.iter().all(Option::is_some) {
        for tool in history.iter().rev().flatten() {
            for change in tool {
                paths.entry(&change.path).or_default().push(change);
                if let Some(peer) = change.peer.as_deref() {
                    peers.push((change.path.as_str(), peer));
                }
            }
        }
    }
    let ignored = ignored_paths(
        git,
        &paths
            .keys()
            .map(|path| path.to_string())
            .collect::<Vec<_>>(),
    )?;
    for (path, effects) in &paths {
        if ignored.contains(*path) {
            blocked.insert(*path);
            skip(report, path, "no_ledger", "被 Git 忽略，没有快照");
            continue;
        }
        match plan_path(git, snapshot, batch, workdir, path, effects)? {
            PathPlan::Unchanged => {}
            PathPlan::Skip(category, reason) => {
                blocked.insert(*path);
                skip(report, path, category, &reason);
            }
            PathPlan::Restore {
                original,
                bytes,
                merged,
            } => {
                if merged {
                    let Some(holder) = guarded::archive_parent(
                        workdir,
                        git.manager.state_dir(),
                        &workdir.join(path),
                    ) else {
                        blocked.insert(*path);
                        skip(
                            report,
                            path,
                            "unsupported",
                            "没有同设备且位于仓库外的私有位置保存合并前文件，保留现状",
                        );
                        continue;
                    };
                    plan.retain_in.insert(path.to_string(), holder);
                }
                plan.expected_disk_sha.insert(path.to_string(), original);
                plan.history_contents.insert(path.to_string(), bytes);
            }
        }
    }
    loop {
        let before = blocked.len();
        for (path, peer) in &peers {
            if blocked.contains(path)
                || blocked.contains(peer)
                || !paths.contains_key(peer)
                || !paths.contains_key(path)
            {
                blocked.insert(path);
                blocked.insert(peer);
            }
        }
        if before == blocked.len() {
            break;
        }
    }
    for path in blocked {
        if plan.history_contents.remove(path).is_some() {
            plan.expected_disk_sha.remove(path);
            skip(
                report,
                path,
                "user_edits",
                "改名有一端无法安全恢复，两端都保持不动",
            );
        }
    }
    for path in changed {
        if !paths.contains_key(path.as_str()) {
            let reason = if history.iter().any(Option::is_none) {
                "相关回合缺少实际工具写入证据，文件保持不动"
            } else {
                "这些回合没有此文件的工具写入证据，文件保持不动"
            };
            skip(report, path, "no_ledger", reason);
        }
    }
    plan.to_restore = plan.history_contents.keys().cloned().collect();
    plan.to_restore.sort();
    report.skipped_user_edits.sort();
    report.skipped_no_ledger.sort();
    report.skipped_unsupported.sort();
    report.skipped_details.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(plan)
}

enum PathPlan {
    Unchanged,
    Skip(&'static str, String),
    Restore {
        original: Option<String>,
        bytes: Option<Vec<u8>>,
        merged: bool,
    },
}

fn plan_path(
    git: &GitRunner<'_>,
    snapshot: &BTreeMap<String, TreeEntry>,
    batch: &mut Option<BatchReader>,
    workdir: &Path,
    path: &str,
    effects: &[&ToolFileChange],
) -> Result<PathPlan, CheckpointError> {
    if !is_safe_relative(path) || effects.iter().any(|change| !change.proven) {
        return Ok(PathPlan::Skip(
            "no_ledger",
            "没有可验证的工具写入内容".into(),
        ));
    }
    let Ok(target) = undo::undo_target(workdir, path) else {
        return Ok(PathPlan::Skip(
            "unsupported",
            "文件路径不支持安全恢复".into(),
        ));
    };
    match fs::symlink_metadata(&target) {
        Ok(meta) if !meta.is_file() || meta.len() > MAX_MERGE_DISK_BYTES => {
            return Ok(PathPlan::Skip(
                "unsupported",
                "文件类型或大小不支持逐回合恢复".into(),
            ));
        }
        Ok(_) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(error.into()),
    }
    let mut contents = undo::read_regular_file(&target)?;
    let original = contents.as_deref().map(sha256_hex);
    let mut observed_sha = original.clone();
    let mut merged = false;
    for effect in effects {
        let before_sha = effect.before.as_ref().map(|value| value.sha.as_str());
        let after_sha = effect.after.as_ref().map(|value| value.sha.as_str());
        if observed_sha.as_deref() == before_sha {
            continue;
        }
        if observed_sha.as_deref() == after_sha {
            contents = match effect.before.as_ref() {
                Some(before) => {
                    let Some(bytes) = revision_bytes(git, snapshot, batch, path, before)? else {
                        return Ok(PathPlan::Skip(
                            "no_ledger",
                            "缺少经校验的原始字节，文件保持不动".into(),
                        ));
                    };
                    Some(bytes)
                }
                None => None,
            };
        } else if effect.allow_merge
            && effect.peer.is_none()
            && let (Some(before), Some(after), Some(bytes)) =
                (&effect.before, &effect.after, &contents)
            && let (Some(before), Some(after), Ok(current)) = (
                verified_text(before),
                verified_text(after),
                std::str::from_utf8(bytes),
            )
            && !bytes.contains(&0)
        {
            match merge::reverse(before, after, current) {
                Ok(text) => {
                    merged = true;
                    contents = Some(text.into_bytes());
                }
                Err(error) => return Ok(PathPlan::Skip("user_edits", merge_reason(error))),
            }
        } else {
            return Ok(PathPlan::Skip(
                "user_edits",
                "当前内容与工具最后写入不同，缺少可安全合并的改动位置".into(),
            ));
        }
        observed_sha = contents.as_deref().map(sha256_hex);
    }
    if original == observed_sha {
        return Ok(PathPlan::Unchanged);
    }
    Ok(PathPlan::Restore {
        original,
        bytes: contents,
        merged,
    })
}

fn revision_bytes(
    git: &GitRunner<'_>,
    snapshot: &BTreeMap<String, TreeEntry>,
    batch: &mut Option<BatchReader>,
    path: &str,
    revision: &FileRevision,
) -> Result<Option<Vec<u8>>, CheckpointError> {
    if let Some(text) = verified_text(revision) {
        return Ok(Some(text.as_bytes().to_vec()));
    }
    let Some(entry) = snapshot.get(path) else {
        return Ok(None);
    };
    if batch.is_none() {
        *batch = Some(BatchReader::start(git)?);
    }
    let bytes = batch.as_mut().expect("batch initialized").read(entry)?;
    Ok((sha256_hex(&bytes) == revision.sha).then_some(bytes))
}

fn verified_text(revision: &FileRevision) -> Option<&str> {
    revision
        .text
        .as_deref()
        .filter(|text| sha256_hex(text.as_bytes()) == revision.sha && !text.contains('\0'))
}

fn merge_reason(error: merge::MergeError) -> String {
    match error {
        merge::MergeError::Unproven => "无法唯一确定行的对应关系，文件保持不动".into(),
        merge::MergeError::Conflict {
            current_line,
            agent_lines,
        } => {
            let mut lines = agent_lines
                .iter()
                .take(8)
                .map(|range| match range.len() {
                    0 => format!("第 {} 行前的删除", range.start + 1),
                    1 => format!("第 {} 行", range.start + 1),
                    _ => format!("第 {}–{} 行", range.start + 1, range.end),
                })
                .collect::<Vec<_>>();
            if agent_lines.len() > lines.len() {
                lines.push(format!("另 {} 处", agent_lines.len() - lines.len()));
            }
            format!(
                "工作区第 {current_line} 行冲突，文件保持不动。Agent 的改动仍保留（按其写完时的行号）{}",
                lines.join("、"),
            )
        }
    }
}
