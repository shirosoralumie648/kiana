//! Path operations that preserve the legacy session storage conventions.

use std::path::Path;

/// 当前工作目录（`process.cwd()`）。
pub(super) fn current_dir_string() -> String {
    std::env::current_dir()
        .map(|path| path.to_string_lossy().into_owned())
        .unwrap_or_else(|_| ".".to_string())
}

/// `process.cwd()` 替换点（测试注入用；保持与 Node 一致）。
pub(super) fn resolve_path_default(input: &str) -> String {
    kiana_core::paths::resolve_path(input, &current_dir_string(), &Default::default())
}

/// `path.join(...)` 的等价物（`node:path` 的平台语义）。
///
/// 注意不能用 `PathBuf::push`：它保留 `.` 段、且遇到绝对路径段会重置结果，而 Node 的
/// `join` 做词法归一（`join("./rel", "x")` → `"rel/x"`，`join("/a", "/b")` → `"/a/b"`）。
pub(super) fn path_join(parts: &[&str]) -> String {
    kiana_core::paths::join_path(parts)
}

/// `path.basename(...)`。
pub(super) fn path_basename(path: &str) -> String {
    Path::new(path)
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// `dirname(path)`（`path.resolve(path, "..")`）。
pub(super) fn path_dirname(path: &str) -> String {
    kiana_core::paths::resolve_path("..", path, &Default::default())
}
