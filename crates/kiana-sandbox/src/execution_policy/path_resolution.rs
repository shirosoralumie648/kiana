use std::io;
use std::path::{Component, Path, PathBuf};

/// 符号链接展开的最大跳数（与 Linux 的 `MAXSYMLINKS` 一致）。
const MAX_SYMLINK_DEPTH: usize = 40;

/// 读取归一化后的真实路径。
///
/// 已存在的完整路径直接 `canonicalize`（展开符号链接、得到磁盘上的真实大小写）；
/// 路径里任何组件是符号链接时逐跳解析，**包括最终组件指向不存在目标的悬空链接**
/// （否则「工作区内 `<link>` 指向工作区外」会被误判为工作区内的新文件）。剩余不存在
/// 的组件做纯词法的 `.`/`..` 归一。任何非 `NotFound`/`NotADirectory` 的错误都上抛，
/// 让调用方 fail-closed。
pub fn resolve_real_path(path: &Path) -> io::Result<PathBuf> {
    resolve_path(path, false)
}

/// Resolve the searchable prefix of an ambient deny path if traversal is denied.
pub(crate) fn resolve_ambient_path(path: &Path) -> io::Result<PathBuf> {
    resolve_path(path, true)
}

fn resolve_path(path: &Path, allow_inaccessible: bool) -> io::Result<PathBuf> {
    let absolute = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()?.join(path)
    };
    resolve_real_path_inner(&absolute, 0, allow_inaccessible)
}

fn resolve_real_path_inner(
    path: &Path,
    depth: usize,
    allow_inaccessible: bool,
) -> io::Result<PathBuf> {
    if depth > MAX_SYMLINK_DEPTH {
        return Err(symlink_loop_error());
    }
    let inaccessible =
        |error: &io::Error| allow_inaccessible && error.kind() == io::ErrorKind::PermissionDenied;
    match std::fs::canonicalize(path) {
        Ok(resolved) => return Ok(normalize_lexical(&resolved)),
        Err(error) if is_missing(&error) || inaccessible(&error) => {}
        Err(error) => return Err(error),
    }

    let components: Vec<Component<'_>> = path.components().collect();
    let mut resolved = PathBuf::new();

    for (index, component) in components.iter().enumerate() {
        match component {
            Component::Prefix(prefix) => resolved.push(prefix.as_os_str()),
            Component::RootDir => resolved.push(Component::RootDir.as_os_str()),
            Component::CurDir => {}
            Component::ParentDir => {
                resolved.pop();
            }
            Component::Normal(name) => {
                let candidate = resolved.join(name);
                let remaining = &components[index + 1..];
                let result = match std::fs::symlink_metadata(&candidate) {
                    Ok(metadata) if metadata.file_type().is_symlink() => {
                        match std::fs::read_link(&candidate) {
                            Ok(target) => {
                                let mut next = if target.is_absolute() {
                                    target
                                } else {
                                    resolved.join(target)
                                };
                                next.extend(
                                    remaining.iter().map(|component| component.as_os_str()),
                                );
                                return resolve_real_path_inner(
                                    &next,
                                    depth + 1,
                                    allow_inaccessible,
                                );
                            }
                            Err(error) => Err(error),
                        }
                    }
                    Ok(_) => std::fs::canonicalize(&candidate),
                    Err(error) if is_missing(&error) => {
                        resolved = candidate;
                        continue;
                    }
                    Err(error) => Err(error),
                };
                match result {
                    Ok(path) => resolved = path,
                    Err(error) if inaccessible(&error) => {
                        let mut partial = candidate;
                        partial.extend(remaining.iter().map(|component| component.as_os_str()));
                        return Ok(normalize_lexical(&partial));
                    }
                    Err(error) => return Err(error),
                }
            }
        }
    }
    Ok(normalize_lexical(&resolved))
}

#[cfg(unix)]
fn symlink_loop_error() -> io::Error {
    io::Error::from_raw_os_error(libc::ELOOP)
}

#[cfg(not(unix))]
fn symlink_loop_error() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidInput,
        "too many levels of symbolic links",
    )
}

fn is_missing(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
    )
}

/// 纯词法归一化：去掉 `.`，把 `..` 折叠到前一个普通组件（不穿透符号链接）。
pub fn normalize_lexical(path: &Path) -> PathBuf {
    let mut output = PathBuf::new();
    for component in path.components() {
        match component {
            Component::Prefix(prefix) => output.push(prefix.as_os_str()),
            Component::RootDir => output.push(Component::RootDir.as_os_str()),
            Component::CurDir => {}
            Component::ParentDir => {
                output.pop();
            }
            Component::Normal(name) => output.push(name),
        }
    }
    output
}
