//! Safe restore classification shared by previews and real restores.

use std::collections::{BTreeMap, HashMap, HashSet};

use super::*;

/// One skipped file with a user-facing reason.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkippedFileDetail {
    pub path: String,
    pub reason: String,
}

pub(super) struct RestorePlan {
    pub to_restore: Vec<String>,
    pub expected_disk_sha: HashMap<String, Option<String>>,
}

pub(super) fn classify(
    git: &GitRunner<'_>,
    commit: &str,
    workdir: &Path,
    ledger: &AgentWriteLedger,
    changed: Vec<String>,
    report: &mut RestoreReport,
) -> Result<RestorePlan, CheckpointError> {
    let snapshot = snapshot_blobs(git, commit)?;
    let ignored = ignored_paths(
        git,
        &changed
            .iter()
            .cloned()
            .chain(ledger.entries().keys().cloned())
            .collect::<Vec<_>>(),
    );
    let mut plan = RestorePlan {
        to_restore: Vec::new(),
        expected_disk_sha: HashMap::new(),
    };
    let (present, missing) = classify_changed(git, workdir, ledger, &changed, &mut plan, report)?;
    pair_unledgered_renames(
        git, commit, workdir, &snapshot, &present, &missing, &mut plan,
    );
    for relative in &present {
        if !plan.expected_disk_sha.contains_key(relative) {
            let reason = if ignored.contains(relative) {
                "被 Git 忽略，没有快照"
            } else {
                "没有写入记录或改名后又被修改，保留现状"
            };
            skip(report, relative, "no_ledger", reason);
        }
    }
    for relative in &missing {
        if !plan.expected_disk_sha.contains_key(relative) {
            skip(
                report,
                relative,
                "no_ledger",
                "改名的一端已被修改或未找到，两端都保持不动",
            );
        }
    }
    report_unsnapshot_ledger(
        workdir, ledger, &changed, &ignored, &snapshot, &plan, report,
    );
    block_partial_moves(ledger, &mut plan, report);

    report.skipped_user_edits.sort();
    report.skipped_no_ledger.sort();
    report.skipped_unsupported.sort();
    report.skipped_details.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(plan)
}

type Unledgered = (Vec<String>, Vec<String>);

fn classify_changed(
    _git: &GitRunner<'_>,
    workdir: &Path,
    ledger: &AgentWriteLedger,
    changed: &[String],
    plan: &mut RestorePlan,
    report: &mut RestoreReport,
) -> Result<Unledgered, CheckpointError> {
    let mut present = Vec::new();
    let mut missing = Vec::new();
    for relative in changed {
        if !is_safe_relative(relative) {
            skip(report, relative, "unsupported", "路径不受支持或不在项目内");
            continue;
        }
        let Some(entry) = ledger.entry_by_relative(relative) else {
            match fs::symlink_metadata(workdir.join(relative)) {
                Ok(meta) if meta.is_file() && !meta.file_type().is_symlink() => {
                    present.push(relative.clone());
                }
                Ok(_) => skip(
                    report,
                    relative,
                    "unsupported",
                    "目录或符号链接不支持自动恢复",
                ),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                    missing.push(relative.clone());
                }
                Err(error) => return Err(CheckpointError::Io(error)),
            }
            continue;
        };
        let absolute = workdir.join(relative);
        match fs::symlink_metadata(&absolute) {
            Ok(metadata) if metadata.file_type().is_symlink() || metadata.is_dir() => {
                skip(
                    report,
                    relative,
                    "unsupported",
                    "目录或符号链接不支持自动恢复",
                );
            }
            Ok(_) => {
                let sha = sha256_hex(&fs::read(&absolute)?);
                if !entry.deleted && sha == entry.sha256 {
                    plan.expected_disk_sha.insert(relative.clone(), Some(sha));
                    plan.to_restore.push(relative.clone());
                } else {
                    skip(
                        report,
                        relative,
                        "user_edits",
                        "Agent 写入后内容又被修改过，保留当前内容",
                    );
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                if entry.deleted {
                    plan.expected_disk_sha.insert(relative.clone(), None);
                    plan.to_restore.push(relative.clone());
                } else {
                    skip(
                        report,
                        relative,
                        "user_edits",
                        "Agent 写入的文件后来被删除，未改动",
                    );
                }
            }
            Err(error) => return Err(CheckpointError::Io(error)),
        }
    }
    Ok((present, missing))
}

/// Fallback for incomplete ledger records: an unledgered new file whose bytes equal
/// a snapshot file missing from disk is the other half of a rename. Pair both ends
/// together so restore handles them as one move.
fn pair_unledgered_renames(
    git: &GitRunner<'_>,
    commit: &str,
    workdir: &Path,
    snapshot: &BTreeMap<String, String>,
    present: &[String],
    missing: &[String],
    plan: &mut RestorePlan,
) {
    let mut missing_blobs = Vec::new();
    for source in missing {
        if !snapshot.contains_key(source) {
            continue;
        }
        let spec = format!("{commit}:{source}");
        if let Ok(blob) = git.run(&["cat-file", "blob", &spec]) {
            missing_blobs.push((source.clone(), sha256_hex(&blob.stdout)));
        }
    }
    let dest_shas: Vec<(String, String)> = present
        .iter()
        .filter_map(|dest| {
            fs::read(workdir.join(dest))
                .ok()
                .map(|bytes| (dest.clone(), sha256_hex(&bytes)))
        })
        .collect();
    for (source, blob_sha) in &missing_blobs {
        let candidate = dest_shas
            .iter()
            .find(|(dest, sha)| sha == blob_sha && !plan.expected_disk_sha.contains_key(dest));
        if let Some((dest, disk_sha)) = candidate {
            plan.expected_disk_sha.insert(source.clone(), None);
            plan.expected_disk_sha
                .insert(dest.clone(), Some(disk_sha.clone()));
            plan.to_restore.push(source.clone());
            plan.to_restore.push(dest.clone());
        }
    }
}

fn report_unsnapshot_ledger(
    workdir: &Path,
    ledger: &AgentWriteLedger,
    changed: &[String],
    ignored: &HashSet<String>,
    snapshot: &BTreeMap<String, String>,
    plan: &RestorePlan,
    report: &mut RestoreReport,
) {
    // Files touched by the agent that never entered the snapshot (e.g. gitignored) do
    // not appear in `git diff --cached`. Surface them instead of dropping them silently.
    for (path, entry) in ledger.entries() {
        if changed.contains(path) || plan.to_restore.contains(path) {
            continue;
        }
        let already = report
            .skipped_no_ledger
            .iter()
            .chain(&report.skipped_user_edits)
            .chain(&report.skipped_unsupported)
            .any(|p| p == path);
        if !already
            && is_safe_relative(path)
            && !snapshot.contains_key(path)
            && ledger_entry_matches_disk(workdir, path, entry)
        {
            let reason = if ignored.contains(path) {
                "被 Git 忽略，没有快照"
            } else {
                "在排除目录内，没有快照"
            };
            skip(report, path, "no_ledger", reason);
        }
    }
}

fn block_partial_moves(
    ledger: &AgentWriteLedger,
    plan: &mut RestorePlan,
    report: &mut RestoreReport,
) {
    let eligible: HashSet<String> = plan.to_restore.iter().cloned().collect();
    let mut blocked = HashSet::new();
    for (path, entry) in ledger.entries() {
        if let Some(peer) = &entry.moved_with
            && (!eligible.contains(path) || !eligible.contains(peer))
        {
            blocked.insert(path.clone());
            blocked.insert(peer.clone());
        }
    }
    plan.to_restore.retain(|path| {
        if blocked.contains(path) {
            plan.expected_disk_sha.remove(path);
            skip(
                report,
                path,
                "user_edits",
                "改名的一端已被修改或无法安全恢复，两端都保持不动",
            );
            false
        } else {
            true
        }
    });
}

fn ledger_entry_matches_disk(workdir: &Path, path: &str, entry: &AgentWriteEntry) -> bool {
    match fs::read(workdir.join(path)) {
        Ok(bytes) => !entry.deleted && sha256_hex(&bytes) == entry.sha256,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => entry.deleted,
        Err(_) => false,
    }
}

fn skip(report: &mut RestoreReport, path: &str, category: &str, reason: &str) {
    let list = match category {
        "user_edits" => &mut report.skipped_user_edits,
        "unsupported" => &mut report.skipped_unsupported,
        _ => &mut report.skipped_no_ledger,
    };
    if !list.iter().any(|item| item == path) {
        list.push(path.to_string());
    }
    if !report.skipped_details.iter().any(|item| item.path == path) {
        report.skipped_details.push(SkippedFileDetail {
            path: path.to_string(),
            reason: reason.to_string(),
        });
    }
}

fn snapshot_blobs(
    git: &GitRunner<'_>,
    commit: &str,
) -> Result<BTreeMap<String, String>, CheckpointError> {
    let out = git.run(&["ls-tree", "-r", "-z", commit])?;
    let mut map = BTreeMap::new();
    for field in split_nul(&out.stdout) {
        let Some((meta, path)) = field.split_once('\t') else {
            continue;
        };
        let mut parts = meta.split_whitespace();
        let (Some(mode), Some(kind), Some(oid)) = (parts.next(), parts.next(), parts.next()) else {
            continue;
        };
        if kind == "blob" && mode != "120000" {
            map.insert(path.to_string(), oid.to_string());
        }
    }
    Ok(map)
}

fn ignored_paths(git: &GitRunner<'_>, candidates: &[String]) -> HashSet<String> {
    let mut result = HashSet::new();
    for batch in candidates.chunks(128) {
        let mut args = vec!["check-ignore", "--no-index", "-z", "--"];
        args.extend(batch.iter().map(String::as_str));
        let Ok(out) = git.run_allow_status(&args, &[0, 1]) else {
            continue;
        };
        if out.status.success() {
            result.extend(split_nul(&out.stdout));
        }
    }
    result
}

/// Undo a previous restore: verify every file still matches what restore installed,
/// then write back the pre-restore bytes. Nothing is touched when any check fails.
pub fn apply_restore_undo(
    workdir: &Path,
    files: &[RestoreUndoFile],
) -> Result<Vec<String>, CheckpointError> {
    for file in files {
        if !is_safe_relative(&file.path) {
            return Err(CheckpointError::Metadata(format!(
                "unsafe path in undo: {}",
                file.path
            )));
        }
        let absolute = workdir.join(&file.path);
        let current = fs::read(&absolute);
        match (&file.installed, &current) {
            (Some(rev), Ok(bytes)) if sha256_hex(bytes) == rev.sha256 => {}
            (None, Err(error)) if error.kind() == std::io::ErrorKind::NotFound => {}
            _ => {
                return Err(CheckpointError::Metadata(format!(
                    "file changed since restore: {}",
                    file.path
                )));
            }
        }
    }
    let mut restored = Vec::new();
    for file in files {
        let absolute = workdir.join(&file.path);
        if let Some(bytes) = &file.previous_bytes {
            if let Some(parent) = absolute.parent() {
                fs::create_dir_all(parent)?;
            }
            let temp = temp_path(&absolute);
            fs::write(&temp, bytes)?;
            #[cfg(unix)]
            if let Some(mode) = file.previous_mode {
                use std::os::unix::fs::PermissionsExt;
                fs::set_permissions(&temp, fs::Permissions::from_mode(mode))?;
            }
            fs::rename(&temp, &absolute)?;
        } else {
            match fs::remove_file(&absolute) {
                Ok(()) => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => return Err(CheckpointError::Io(error)),
            }
            remove_empty_ancestors(workdir, absolute.parent());
        }
        restored.push(file.path.clone());
    }
    Ok(restored)
}

fn remove_empty_ancestors(workdir: &Path, mut dir: Option<&Path>) {
    while let Some(current) = dir {
        if current == workdir || !current.starts_with(workdir) {
            break;
        }
        if fs::remove_dir(current).is_err() {
            break;
        }
        dir = current.parent();
    }
}

impl CheckpointManager {
    pub(super) fn restore_one(
        &self,
        git: &GitRunner<'_>,
        commit: &str,
        workdir: &Path,
        relative: &str,
        report: &mut RestoreReport,
    ) -> Result<(), CheckpointError> {
        let in_commit = git.run_allow_status(
            &["cat-file", "-e", &format!("{commit}:{relative}")],
            &[0, 1, 128],
        )?;
        let absolute = workdir.join(relative);
        let installed = if in_commit.status.success() {
            let blob = git.run(&["cat-file", "blob", &format!("{commit}:{relative}")])?;
            let mode = git.file_mode(commit, relative)?;
            ensure_parent(&absolute, &mut report.transaction.created_dirs)?;
            let temp = temp_path(&absolute);
            fs::write(&temp, &blob.stdout)?;
            if let Some(mode) = mode {
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    let permissions = if mode == 0o100755 {
                        fs::Permissions::from_mode(0o755)
                    } else {
                        fs::Permissions::from_mode(0o644)
                    };
                    fs::set_permissions(&temp, permissions)?;
                }
                #[cfg(not(unix))]
                {
                    let _ = mode;
                }
            }
            fs::rename(&temp, &absolute)?;
            Some(super::RestoredFileRevision {
                sha256: super::sha256_hex(&blob.stdout),
                size: blob.stdout.len() as u64,
                mode: mode.map(|mode| if mode == 0o100755 { 0o755 } else { 0o644 }),
            })
        } else {
            // checkpoint 里没有这个文件：agent 在 checkpoint 之后创建了它，删除即恢复。
            match fs::remove_file(&absolute) {
                Ok(()) => remove_empty_ancestors(workdir, absolute.parent()),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => return Err(CheckpointError::Io(error)),
            }
            None
        };
        if let Some(backup) = report
            .transaction
            .backups
            .iter_mut()
            .find(|backup| backup.relative == relative)
        {
            backup.installed = installed;
        }
        Ok(())
    }
}

#[cfg(test)]
#[path = "tests/undo.rs"]
mod undo_tests;
