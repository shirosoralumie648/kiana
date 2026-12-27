//! `apply_patch` 的“已读过”检查：新鲜读记录要覆盖到这次改动涉及的行。

use crate::read::{ReadRecord, read_range_not_seen_error};

use super::*;

impl ApplyPatchExecute {
    pub(super) async fn require_prior_read(
        &self,
        read_state: &ReadScope,
        path: &Path,
        hunks: &[Hunk],
        policy: &ExecutionPolicy,
    ) -> Result<(), AgentToolError> {
        let metadata = self
            .operations
            .metadata(path)
            .await
            .map_err(|error| apply_error(error.message))?;
        if !metadata.exists || !metadata.is_file {
            return Ok(());
        }
        match read_state.check_prior_read(path) {
            PriorReadStatus::Fresh(record) => {
                self.require_hunk_coverage(&record, path, hunks, policy)
                    .await
            }
            PriorReadStatus::Missing => Err(read_before_write_error(path)),
            PriorReadStatus::Changed(reason) => Err(file_changed_since_read_error(path, &reason)),
            PriorReadStatus::Unverifiable(reason) => {
                Err(prior_read_verification_error(path, &reason))
            }
            PriorReadStatus::NotText => Err(read_not_text_error(path)),
        }
    }

    /// 大附件只把展示过的行记为已读；`apply_patch` 改到没读过的行时和 `edit` 一样拒绝。
    async fn require_hunk_coverage(
        &self,
        record: &ReadRecord,
        path: &Path,
        hunks: &[Hunk],
        policy: &ExecutionPolicy,
    ) -> Result<(), AgentToolError> {
        if record.covers_all_lines() {
            return Ok(());
        }
        let mut chunks: Vec<UpdateFileChunk> = Vec::new();
        for hunk in hunks {
            let Hunk::UpdateFile {
                path: hunk_path,
                chunks: hunk_chunks,
                ..
            } = hunk
            else {
                continue;
            };
            let Ok(absolute) = resolve_patch_path(policy, &self.cwd, hunk_path) else {
                continue;
            };
            if absolute == path {
                chunks.extend(hunk_chunks.iter().cloned());
            }
        }
        if chunks.is_empty() {
            // 删除没有行号可定位，按整文件要求（前面 covers_all_lines 已判过）。
            return Err(read_range_not_seen_error(path, 1, record.line_count.max(1)));
        }
        let contents = read_optional_text(&*self.operations, path)
            .await
            .map_err(|error| apply_error(error.to_string()))?
            .unwrap_or_default();
        let lines = SourceFile::parse(&contents).line_texts();
        let replacements = compute_replacements(&lines, &path.display().to_string(), &chunks)
            .map_err(|error| apply_error(error.to_string()))?;
        for (start, count, _) in replacements {
            let first = start as u64 + 1;
            let last = first + count.saturating_sub(1) as u64;
            if !record.covers(first, last) {
                return Err(read_range_not_seen_error(path, first, last));
            }
        }
        Ok(())
    }
}
