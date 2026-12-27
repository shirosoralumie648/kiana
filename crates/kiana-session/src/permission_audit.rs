//! 权限拒绝的结构化审计日志（ADR-005 Stage 1）。
//!
//! 审计文件与会话文件同目录：`<session>.audit.jsonl`，每行一条由 `kiana-json` 编码的
//! JSON。记录只包含已脱敏的目标/参数摘要（`PermissionRequest::target_summary` /
//! `redacted_args_summary`），不写完整命令与参数。
//!
//! 写入是 **best effort**：拿不到跨进程锁（另一个进程正在写）时直接跳过，追加失败由
//! 调用方转成诊断，不改变权限决策。审计是观察面，不是安全边界。

use std::io::Write;
use std::path::{Path, PathBuf};

/// 会话文件对应的审计文件路径（`abc.jsonl` → `abc.audit.jsonl`）。
pub(crate) fn audit_path_for_session(session_file: &Path) -> PathBuf {
    session_file.with_extension("audit.jsonl")
}

pub(crate) async fn append_async(session_file: PathBuf, record: serde_json::Value) {
    let field = |key: &str| {
        record
            .get(key)
            .and_then(|value| value.as_str())
            .unwrap_or("unknown")
            .to_owned()
    };
    let tool = field("toolName");
    let action = field("action");
    let decision = field("decision");
    let source = field("source");
    let result = tokio::task::spawn_blocking(move || append(&session_file, &record)).await;
    let error = match result {
        Ok(Ok(())) => None,
        Ok(Err(error)) => Some(error.to_string()),
        Err(error) => Some(error.to_string()),
    };
    match error {
        Some(error) => kiana_core::tracing::warn!(
            target: "permission_audit",
            "permission_decision tool={tool} action={action} decision={decision} source={source} append_error={error}"
        ),
        None => kiana_core::tracing::info!(
            target: "permission_audit",
            "permission_decision tool={tool} action={action} decision={decision} source={source}"
        ),
    }
}

/// 追加一条审计记录。
pub(crate) fn append(session_file: &Path, record: &serde_json::Value) -> std::io::Result<()> {
    let path = audit_path_for_session(session_file);
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)?;
    }
    let lock_path = PathBuf::from(format!("{}.lock", path.display()));
    let Some(_lock) = kiana_core::file_lock::FileLock::try_acquire_exclusive(&lock_path)? else {
        // 另一个进程正在写同一条审计流：跳过而不是阻塞工具调用。
        return Ok(());
    };
    let line = kiana_json::js_object::stringify(record);
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)?;
    file.write_all(line.as_bytes())?;
    file.write_all(b"\n")?;
    file.flush()?;
    file.sync_data()?;
    Ok(())
}
