//! Safe restore classification shared by previews and real restores.

use super::*;

pub(super) fn classify(
    workdir: &Path,
    ledger: &AgentWriteLedger,
    changed: Vec<String>,
    report: &mut RestoreReport,
) -> Result<Vec<String>, CheckpointError> {
    // 分类：哪些文件可以安全还原。
    let mut to_restore = Vec::new();
    for relative in changed {
        if !is_safe_relative(&relative) {
            report.skipped_unsupported.push(relative);
            continue;
        }
        let Some(entry) = ledger.entry_by_relative(&relative) else {
            report.skipped_no_ledger.push(relative);
            continue;
        };
        let absolute = workdir.join(&relative);
        match fs::symlink_metadata(&absolute) {
            Ok(metadata) if metadata.file_type().is_symlink() => {
                report.skipped_unsupported.push(relative);
            }
            Ok(metadata) if metadata.is_dir() => {
                report.skipped_unsupported.push(relative);
            }
            Ok(_metadata) => {
                let bytes = fs::read(&absolute)?;
                if !entry.deleted && sha256_hex(&bytes) == entry.sha256 {
                    to_restore.push(relative);
                } else {
                    report.skipped_user_edits.push(relative);
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                if entry.deleted {
                    to_restore.push(relative);
                } else {
                    report.skipped_user_edits.push(relative);
                }
            }
            Err(error) => return Err(CheckpointError::Io(error)),
        }
    }

    // Never remove one end of a move when its partner was edited or untracked.
    let eligible = to_restore
        .iter()
        .cloned()
        .collect::<std::collections::HashSet<_>>();
    let mut blocked = std::collections::HashSet::new();
    for (path, entry) in ledger.entries() {
        if let Some(peer) = &entry.moved_with
            && (!eligible.contains(path) || !eligible.contains(peer))
        {
            blocked.insert(path.clone());
            blocked.insert(peer.clone());
        }
    }
    to_restore.retain(|path| {
        if blocked.contains(path) {
            report.skipped_user_edits.push(path.clone());
            false
        } else {
            true
        }
    });

    Ok(to_restore)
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
                Ok(()) => {}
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
