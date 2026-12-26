//! 副本列表、磁盘占用与差异预览展示。

use std::path::{Path, PathBuf};

use super::super::WorkspaceOwnership;
use super::apply::capture_bundle;
use super::ops::{HandoffScope, resolve_unique};
use super::store::load_handoff_sidecar;

const DIFF_OUTPUT_LIMIT: usize = 200 * 1024;

/// 一个尚未放进用户项目的保留副本。
#[derive(Debug, Clone)]
pub(crate) struct PendingIsolatedCopy {
    pub id: String,
    pub path: PathBuf,
    pub state_dir: PathBuf,
    pub changed_files: usize,
    pub size_bytes: u64,
    pub has_sidecar: bool,
}

/// 列出 `scope` 下所有保留中的隔离副本（跨进程重启后同样能读到）。
pub(crate) fn list_pending_isolated_copies(scope: &HandoffScope) -> Vec<PendingIsolatedCopy> {
    scope
        .all_ownership()
        .into_iter()
        .map(|ownership| {
            let state_dir = ownership.state_dir.clone();
            let has_sidecar = load_handoff_sidecar(&state_dir, &ownership.id)
                .ok()
                .flatten()
                .is_some();
            let changed_files = capture_bundle(&ownership)
                .map(|bundle| bundle.files.len())
                .unwrap_or(0);
            PendingIsolatedCopy {
                path: copy_display_path(&ownership),
                size_bytes: dir_size(&ownership.workspace_root),
                id: ownership.id,
                state_dir,
                changed_files,
                has_sidecar,
            }
        })
        .collect()
}

fn copy_display_path(ownership: &WorkspaceOwnership) -> PathBuf {
    ownership
        .worktree_path
        .clone()
        .unwrap_or_else(|| ownership.workspace_root.clone())
}

/// 递归统计目录大小，不跟随符号链接。
fn dir_size(path: &Path) -> u64 {
    let Ok(meta) = std::fs::symlink_metadata(path) else {
        return 0;
    };
    if meta.file_type().is_symlink() {
        return 0;
    }
    if meta.is_file() {
        return meta.len();
    }
    let mut total = 0u64;
    if let Ok(entries) = std::fs::read_dir(path) {
        for entry in entries.filter_map(Result::ok) {
            total = total.saturating_add(dir_size(&entry.path()));
        }
    }
    total
}

fn format_size(bytes: u64) -> String {
    if bytes < 1024 {
        format!("{bytes} B")
    } else if bytes < 1024 * 1024 {
        format!("{:.1} KiB", bytes as f64 / 1024.0)
    } else {
        format!("{:.1} MiB", bytes as f64 / (1024.0 * 1024.0))
    }
}

/// `/tasks` 列表末尾的未处理副本段落。
pub(crate) fn format_pending_isolated_section(copies: &[PendingIsolatedCopy]) -> String {
    if copies.is_empty() {
        return String::new();
    }
    let total: u64 = copies.iter().map(|c| c.size_bytes).sum();
    let mut lines = vec![format!(
        "未放进项目的隔离副本 ({} 个，占用 {})：",
        copies.len(),
        format_size(total)
    )];
    for copy in copies {
        lines.push(format!(
            "  [{}] {} 个文件改动，占用 {}  目录：{}\n\
             \x20       放进项目：/tasks apply {}   看差异：/tasks diff {}   丢掉：/tasks discard {}",
            copy.id,
            copy.changed_files,
            format_size(copy.size_bytes),
            copy.path.display(),
            copy.id,
            copy.id,
            copy.id,
        ));
    }
    lines.join("\n")
}

/// 预览副本相对当前工作区的最新补丁（含文件清单与 diff）。
pub(super) fn format_isolated_diff(scope: &HandoffScope, id: &str) -> Result<String, String> {
    let all = scope.all_ownership();
    let ownership = resolve_unique(&all, id)?;
    let bundle = capture_bundle(ownership)?;
    let mut text = format!(
        "副本 `{}` 的差异（目录：{}，改动 {} 个文件）\n",
        ownership.id,
        copy_display_path(ownership).display(),
        bundle.files.len()
    );
    for file in &bundle.files {
        text.push_str(&format!("  {file}\n"));
    }
    if bundle.root_patch.is_empty() && bundle.nested.is_empty() {
        text.push_str("\n（没有文件级 diff；子代理可能只提交了提交树之外的改动或目录为空。）\n");
    }
    let patch = String::from_utf8_lossy(&bundle.root_patch);
    text.push_str("\n```diff\n");
    if patch.len() > DIFF_OUTPUT_LIMIT {
        let mut end = DIFF_OUTPUT_LIMIT;
        while !patch.is_char_boundary(end) {
            end -= 1;
        }
        text.push_str(&patch[..end]);
        text.push_str("\n…（补丁过大，已截断，完整差异可在副本目录查看）\n");
    } else {
        text.push_str(&patch);
    }
    text.push_str("\n```\n");
    Ok(text)
}
