use super::*;

pub(super) async fn resolve_directory(
    operations: &dyn LsOperations,
    path: Option<&str>,
    ctx: &Arc<dyn ExtensionToolContextApi>,
    fallback: &str,
) -> Result<PathBuf, AgentToolError> {
    let path = path.unwrap_or(".");
    if let Some(remote) = operations.remote() {
        remote.resolve_path(path).await.map_err(operation_error)
    } else {
        Ok(resolve_to_cwd(path, &effective_cwd(ctx, fallback)))
    }
}

pub(super) async fn check_directory(
    operations: &dyn LsOperations,
    dir_path: &Path,
) -> Result<(), AgentToolError> {
    // 阶段 2：存在性与目录类型。只有 `Ok(false)` 会产生下面的固定文案；操作返回的
    // `Err` 走 `operation_error`，保留实现给的 message。
    if !operations.exists(dir_path).await.map_err(operation_error)? {
        return Err(AgentToolError {
            message: format!("Path not found: {}", dir_path.display()),
            name: None,
            stack: None,
        });
    }

    if !operations
        .stat_is_directory(dir_path)
        .await
        .map_err(operation_error)?
    {
        return Err(AgentToolError {
            message: format!("Not a directory: {}", dir_path.display()),
            name: None,
            stack: None,
        });
    }

    Ok(())
}
