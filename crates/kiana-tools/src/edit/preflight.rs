//! 在本地内建 edit 请求审批前检查读记录和替换范围。这里只返回分类，
//! 不把匹配建议、文件原文或解析后的路径带出工具层。

use super::*;
use crate::find::PathFilter;
use crate::read::PriorReadStatus;

/// 仅用于反馈一次未执行的编辑。执行器仍在写入队列中重新校验。
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum EditBlock {
    #[error("还没读过这个文件，已让它先读一遍。请先用 read 读取当前内容，再按读到的内容修改。")]
    Unread,
    #[error("文件在读取后发生了变化。请用 read 重新读取后再修改。")]
    Changed,
    #[error("没有读过要修改的行。请用 read 读完相关内容再修改。")]
    Unseen,
    #[error("这条路径不允许修改或读取，无法预览。")]
    Restricted,
    #[error("无法核对这个文件，请检查路径和文件编码。")]
    Unavailable,
    #[error("请提供文件路径和至少一组要替换的原文和新内容。")]
    Invalid,
    #[error("找不到要替换的原文。请用 read 重新读取后调整原文。")]
    NotFound,
    #[error("原文匹配了多处。请补充上下文，让原文只匹配一处。")]
    Ambiguous,
    #[error("多处修改互相重叠，请合并后再修改。")]
    Overlap,
    #[error("文件已经包含目标内容，请检查后跳过重复修改。")]
    AlreadyApplied,
    #[error("修改已取消。")]
    Cancelled,
}

impl From<&MultiEditError> for EditBlock {
    fn from(error: &MultiEditError) -> Self {
        match error {
            MultiEditError::FileChanged { .. } => Self::Changed,
            MultiEditError::NotFound { .. } => Self::NotFound,
            MultiEditError::NotUnique { .. } => Self::Ambiguous,
            MultiEditError::AlreadyApplied { .. } => Self::AlreadyApplied,
            MultiEditError::Overlap { .. } => Self::Overlap,
            MultiEditError::EmptyReplacement { .. } => Self::Invalid,
        }
    }
}

/// Check only after tool identity, confinement, hooks and permission rules have been resolved.
/// The path filter applies the caller's read restrictions to both names of a symlink.
pub async fn check(
    policy: Arc<ExecutionPolicy>,
    registry: &ReadStateRegistry,
    scope_id: &str,
    params: &JsonValue,
    allow_read: PathFilter,
    signal: Option<&CancellationToken>,
) -> Result<(), EditBlock> {
    let (path, edits) = validate_edit_input(params).map_err(|_| EditBlock::Invalid)?;
    if path.is_empty() || encoding_io::reject_notebook(&path).is_err() {
        return Err(EditBlock::Invalid);
    }
    let scope = registry.existing_scope(scope_id);
    let cancel = signal.cloned().unwrap_or_default();
    let worker_cancel = cancel.clone();
    let task = tokio::task::spawn_blocking(move || {
        let absolute = resolve_to_cwd(&path, &policy.cwd().to_string_lossy());
        let real = encoding_io::resolve_edit_target(&policy, &absolute)
            .map_err(|_| EditBlock::Restricted)?;
        if !allow_read(&absolute) || !allow_read(&real) {
            return Err(EditBlock::Restricted);
        }
        let scope = scope.ok_or(EditBlock::Unread)?;
        let (prior, baseline, encoding) = scope.edit_prior_read(&real).into_parts();
        let record = match prior {
            PriorReadStatus::Fresh(record) => record,
            PriorReadStatus::Missing => return Err(EditBlock::Unread),
            PriorReadStatus::Changed(_) => return Err(EditBlock::Changed),
            PriorReadStatus::NotText | PriorReadStatus::Unverifiable(_) => {
                return Err(EditBlock::Unavailable);
            }
        };
        if worker_cancel.is_cancelled() {
            return Err(EditBlock::Cancelled);
        }
        let bytes = std::fs::read(&real).map_err(|_| EditBlock::Unavailable)?;
        let hash = fingerprint_bytes(&bytes);
        let (raw, _) = encoding_io::decode_for_edit(&bytes, hash, Some(&record), encoding)
            .map_err(|_| EditBlock::Unavailable)?;
        let text = normalize_to_lf(&raw);
        external_change(
            &path,
            hash,
            Some(&record),
            baseline.as_deref(),
            &text,
            &edits,
        )
        .map_err(|error| EditBlock::from(&error))?;
        if worker_cancel.is_cancelled() {
            return Err(EditBlock::Cancelled);
        }
        match plan_file_edits(&path, &text, &edits) {
            FileEditOutcome::Applied(plan) => {
                check_edit_coverage(&record, &plan, &real).map_err(|_| EditBlock::Unseen)
            }
            FileEditOutcome::Rejected(rejection) => Err(EditBlock::from(&rejection.error)),
        }
    });
    tokio::select! {
        biased;
        () = cancel.cancelled() => Err(EditBlock::Cancelled),
        result = task => result.map_err(|error| {
            kiana_core::tracing::warn!(target: "kiana::edit", "edit preflight task failed: {error}");
            EditBlock::Unavailable
        })?,
    }
}

/// A touch is harmless. Changes elsewhere are valid only while every original target
/// remains unique and identical, both before approval and under the mutation lock.
pub(super) fn external_change(
    path: &str,
    hash: u64,
    record: Option<&ReadRecord>,
    baseline: Option<&str>,
    current: &str,
    edits: &[ReplaceEdit],
) -> Result<bool, MultiEditError> {
    if record.is_none_or(|record| record.content_hash == hash) {
        return Ok(false);
    }
    let reason = match baseline {
        None => "content hash changed while the edit was starting",
        Some(previous)
            if crate::index::multi_edit::targets_unchanged_in_external_change(
                previous, current, edits,
            ) =>
        {
            return Ok(true);
        }
        Some(_) => "content changed inside the edit target since it was read",
    };
    Err(MultiEditError::FileChanged {
        path: path.to_owned(),
        reason: reason.to_owned(),
    })
}
