//! Preview and apply checkpoint restore plans.

use super::*;

enum RestoreEvidence<'a> {
    Latest(&'a AgentWriteLedger),
    Branch(&'a history::RestoreHistory),
}

impl CheckpointManager {
    /// 安全恢复。
    ///
    /// 只还原仍匹配 agent 最后一次写入或显式删除记录的文件，用户手改过的文件进入
    /// `skipped_user_edits`。恢复前先做一次 `restore-transaction` checkpoint，并在内存
    /// 里保留每个目标文件的旧内容； [`RestoreReport::rollback`] 可撤销本次恢复。
    pub fn restore(
        &self,
        workdir: impl AsRef<Path>,
        commit: Option<&str>,
        ledger: &AgentWriteLedger,
    ) -> Result<RestoreReport, CheckpointError> {
        self.restore_inner(workdir.as_ref(), commit, ledger, false)
    }

    /// Compute the same file classification as restore without creating a
    /// rollback snapshot or touching any workspace file.
    pub fn preview_restore(
        &self,
        workdir: impl AsRef<Path>,
        commit: &str,
        ledger: &AgentWriteLedger,
    ) -> Result<RestorePreview, CheckpointError> {
        Ok(self
            .restore_inner(workdir.as_ref(), Some(commit), ledger, true)?
            .into_preview())
    }

    fn restore_inner(
        &self,
        workdir: &Path,
        commit: Option<&str>,
        ledger: &AgentWriteLedger,
        preview: bool,
    ) -> Result<RestoreReport, CheckpointError> {
        self.restore_inner_with_sync(workdir, commit, ledger, preview, |file| file.sync_all())
    }

    pub(in crate::checkpoint) fn restore_inner_with_sync(
        &self,
        workdir: &Path,
        commit: Option<&str>,
        ledger: &AgentWriteLedger,
        preview: bool,
        sync_file: impl Fn(&fs::File) -> std::io::Result<()>,
    ) -> Result<RestoreReport, CheckpointError> {
        self.restore_with_evidence(
            workdir,
            commit,
            RestoreEvidence::Latest(ledger),
            preview,
            sync_file,
        )
    }

    pub(crate) fn restore_branch(
        &self,
        workdir: &Path,
        commit: &str,
        history: &history::RestoreHistory,
        preview: bool,
    ) -> Result<RestoreReport, CheckpointError> {
        self.restore_with_evidence(
            workdir,
            Some(commit),
            RestoreEvidence::Branch(history),
            preview,
            |file| file.sync_all(),
        )
    }

    fn restore_with_evidence(
        &self,
        workdir: &Path,
        commit: Option<&str>,
        evidence: RestoreEvidence<'_>,
        preview: bool,
        sync_file: impl Fn(&fs::File) -> std::io::Result<()>,
    ) -> Result<RestoreReport, CheckpointError> {
        let workdir = canonical_workdir(workdir)?;
        if let Some(reason) = self.too_broad_reason(&workdir) {
            return Err(match reason {
                CheckpointSkip::TooBroad { workdir } => CheckpointError::TooBroad(workdir),
                CheckpointSkip::NotADirectory { workdir } => {
                    CheckpointError::NotADirectory(workdir)
                }
                _ => CheckpointError::TooBroad(workdir.to_string_lossy().into_owned()),
            });
        }
        if let RestoreEvidence::Latest(ledger) = &evidence {
            let ledger_workdir = ledger
                .workdir()
                .canonicalize()
                .unwrap_or_else(|_| ledger.workdir().to_path_buf());
            if ledger_workdir != workdir {
                return Err(CheckpointError::Metadata(format!(
                    "agent-write ledger belongs to {}, not {}",
                    ledger.workdir().to_string_lossy(),
                    workdir.to_string_lossy()
                )));
            }
        }
        let paths = self.project_paths(&workdir);
        let git = GitRunner {
            manager: self,
            paths: &paths,
            workdir: &workdir,
        };
        let (metadata, changed, snapshot) = self.prepare_restore(&git, commit)?;

        // Dry runs must not publish a rollback checkpoint.
        let rollback_commit = if preview {
            None
        } else {
            match self.take(&workdir, "restore-transaction snapshot", true)? {
                TakeOutcome::Created(metadata) | TakeOutcome::Unchanged(metadata) => {
                    Some(metadata.commit)
                }
                TakeOutcome::Skipped(_) => None,
            }
        };

        let mut report = RestoreReport {
            checkpoint: metadata.clone(),
            restored: Vec::new(),
            skipped_user_edits: Vec::new(),
            skipped_no_ledger: Vec::new(),
            skipped_unsupported: Vec::new(),
            skipped_details: Vec::new(),
            retained_originals: Vec::new(),
            refused_nested_repos: Vec::new(),
            rollback_commit: rollback_commit.clone(),
            transaction: RestoreTransaction {
                workdir: workdir.clone(),
                backups: Vec::new(),
                created_dirs: Vec::new(),
            },
        };

        let mut batch = None;
        let plan = match evidence {
            RestoreEvidence::Latest(ledger) => classify(
                &git,
                &snapshot
                    .iter()
                    .filter(|(_, entry)| entry.kind == "blob" && entry.mode != 0o120000)
                    .map(|(path, entry)| (path.clone(), entry.oid.clone()))
                    .collect(),
                &workdir,
                ledger,
                changed,
                &mut report,
            )?,
            RestoreEvidence::Branch(history) => classify_history(
                &git,
                &snapshot,
                &mut batch,
                &workdir,
                &changed,
                history,
                &mut report,
            )?,
        };
        if preview {
            report.restored = plan.to_restore;
            return Ok(report);
        }

        apply_plan(&git, &snapshot, batch, plan, report, sync_file)
    }

    fn prepare_restore(
        &self,
        git: &GitRunner<'_>,
        commit: Option<&str>,
    ) -> Result<(CheckpointMetadata, Vec<String>, BTreeMap<String, TreeEntry>), CheckpointError>
    {
        let index_guard = self
            .operation_lock
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let metadata = read_metadata(&git.paths.metadata)?.ok_or_else(|| {
            CheckpointError::NoCheckpoint(git.workdir.to_string_lossy().into_owned())
        })?;
        let commit = match commit {
            Some(commit) => validate_commit(commit)?,
            None => metadata.commit.clone(),
        };

        // 审计：commit 必须真实存在且是 commit 对象。
        let kind = git.run(&["cat-file", "-t", &commit])?;
        if String::from_utf8_lossy(&kind.stdout).trim() != "commit" {
            return Err(CheckpointError::InvalidCommit(commit));
        }

        // 拒绝含 gitlink 的 checkpoint（嵌套 repo 无法安全恢复）。
        let tree = git.run(&["ls-tree", "-r", "-z", &commit])?;
        let nested = nested_gitlinks(&tree.stdout);
        if !nested.is_empty() {
            return Err(CheckpointError::NestedRepository { paths: nested });
        }

        // 把当前工作树 stage 进私有 index，再与目标 commit 比对，得到变更集。
        git.stage_all()?;
        let diff = git.run(&[
            "diff",
            "--name-only",
            "--no-renames",
            "-z",
            &commit,
            "--cached",
        ])?;
        let changed = split_nul(&diff.stdout);
        // index 回到 ref 指向的树，避免把“当前状态”留成下次 checkpoint 的基线。
        git.run(&["read-tree", &metadata.commit])?;
        drop(index_guard);

        let current_nested = detect_current_nested_repos(git.workdir, &changed);
        if !current_nested.is_empty() {
            return Err(CheckpointError::NestedRepository {
                paths: current_nested,
            });
        }
        Ok((metadata, changed, snapshot_tree(&tree.stdout)?))
    }
}

fn apply_plan(
    git: &GitRunner<'_>,
    snapshot: &BTreeMap<String, TreeEntry>,
    mut batch: Option<BatchReader>,
    mut plan: RestorePlan,
    mut report: RestoreReport,
    sync_file: impl Fn(&fs::File) -> std::io::Result<()>,
) -> Result<RestoreReport, CheckpointError> {
    // Publish content before removing any path. For a move, a failed creation
    // must leave the other name intact regardless of their lexical order.
    plan.to_restore.sort_by_key(|path| {
        let creates_content = plan
            .history_contents
            .get(path)
            .map_or_else(|| snapshot.contains_key(path), Option::is_some);
        !creates_content
    });
    // 恢复前的内存快照。
    for relative in &plan.to_restore {
        let absolute = undo::undo_target(git.workdir, relative)?;
        let backup = FileBackup::read(relative, &absolute)?;
        let unchanged = plan
            .expected_disk_sha
            .get(relative)
            .is_some_and(|expected| match (&backup.bytes, expected) {
                (Some(bytes), Some(sha)) => sha256_hex(bytes) == *sha,
                (None, None) => true,
                _ => false,
            });
        if !unchanged {
            return Err(CheckpointError::Metadata(format!(
                "file changed while preparing restore: {relative}"
            )));
        }
        report.transaction.backups.push(backup);
    }
    let to_restore = plan.to_restore;
    for relative in to_restore {
        if let Err(error) = restore_one_with_sync(
            git,
            snapshot.get(&relative),
            &mut batch,
            &relative,
            plan.history_contents.remove(&relative),
            plan.retain_in.get(&relative).map(PathBuf::as_path),
            &mut report,
            |file| sync_file(file),
        ) {
            let rollback = report.transaction.rollback();
            let rolled_back =
                rollback.is_ok() && !matches!(error, CheckpointError::RestoreRecovery { .. });
            if let Ok(rollback) = rollback {
                report
                    .retained_originals
                    .extend(rollback.retained_originals);
            }
            return Err(CheckpointError::RestoreFailed {
                path: relative,
                message: undo::recovery_diagnostic(error, &report.retained_originals).to_string(),
                rolled_back,
            });
        }
        report.restored.push(relative);
    }

    Ok(report)
}
