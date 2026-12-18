//! 续跑时先核对原隔离目录归属。只有满足清理与恢复条件时才能创建替代目录。

use super::*;

/// Reuse an owned isolation, or create fresh isolation when an unchanged checkout was cleaned up.
pub(super) fn resume_workspace(
    transcript: SubagentTranscript,
    parent: &mut SubagentParentContext,
    options: &SubagentRuntimeOptions,
    mode: IsolationMode,
    path: &str,
    expected_workspace: Option<&Path>,
) -> Result<(SubagentTranscript, Option<IsolatedWorkspace>, bool), SubagentError> {
    let recorded = PathBuf::from(transcript.recorded_workspace());
    if let Some(expected) = expected_workspace {
        let paths = std::fs::canonicalize(expected)
            .ok()
            .zip(std::fs::canonicalize(&recorded).ok());
        if paths.is_none_or(|(expected, recorded)| expected != recorded) {
            return Err(unclaimable(path, &recorded));
        }
    }
    if recorded != parent.cwd && recorded.is_dir() {
        if let Some(workspace) = adopt_workspace(&recorded) {
            if mode != IsolationMode::Shared
                && (workspace.mode() != mode
                    || std::fs::canonicalize(&parent.cwd).ok().as_ref()
                        != Some(&workspace.ownership().original_root))
            {
                return Err(unclaimable(path, &recorded));
            }
            workspace.claim()?;
            parent.cwd = recorded;
            return Ok((transcript, Some(workspace), true));
        }
        if expected_workspace.is_some()
            || mode != IsolationMode::Shared
            || workspace_has_ownership_record(&recorded)
        {
            return Err(unclaimable(path, &recorded));
        }
        if SubagentRuntime::resume_cwd_in_scope_path(&recorded, parent) {
            parent.cwd = recorded;
            return Ok((transcript, None, false));
        }
    }
    if expected_workspace.is_some() {
        return Err(unclaimable(path, &recorded));
    }
    if mode == IsolationMode::Shared {
        if recorded == parent.cwd && recorded.is_dir() {
            return Ok((transcript, None, false));
        }
        let cwd = parent.cwd.to_string_lossy();
        return Ok((SubagentTranscript::resume(path, Some(&cwd))?, None, false));
    }
    let workspace = create_workspace(mode, &parent.cwd, &options.isolation_options)?;
    let cwd = workspace.root().to_string_lossy();
    let restored = SubagentTranscript::resume(path, Some(&cwd)).and_then(|mut transcript| {
        transcript.record_workspace(&cwd)?;
        Ok(transcript)
    });
    match restored {
        Ok(transcript) => {
            parent.cwd = workspace.root().to_path_buf();
            Ok((transcript, Some(workspace), false))
        }
        Err(error) => {
            let _ = workspace.cleanup();
            Err(error.into())
        }
    }
}

fn unclaimable(path: &str, recorded: &Path) -> SubagentError {
    SubagentError::ResumeMismatch {
        message: format!(
            "session `{path}` records isolated workspace `{}`, but its ownership record cannot be adopted (owned by another live process or invalid)",
            recorded.display()
        ),
    }
}
