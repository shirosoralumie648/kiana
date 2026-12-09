use serde_json::{Map, Value};

/// Node's `os.tmpdir()` on Windows.
///
/// 依次取 `TEMP`、`TMP`，都没有时用 `%SystemRoot%\temp`（`windir` 兜底）。保留盘符根
/// `C:\` 的尾反斜杠，其他路径最多去掉一个尾 `\`。
pub fn tmpdir() -> String {
    let variable = |key: &str| std::env::var(key).ok().filter(|value| !value.is_empty());
    let mut path = variable("TEMP")
        .or_else(|| variable("TMP"))
        .unwrap_or_else(|| {
            format!(
                "{}\\temp",
                variable("SystemRoot")
                    .or_else(|| variable("windir"))
                    .unwrap_or_default()
            )
        });
    if path.len() > 1 && path.ends_with('\\') && !path.ends_with(":\\") {
        path.pop();
    }
    path
}

/// libuv's `uv_os_homedir`: `USERPROFILE` first.
///
/// 没有 `USERPROFILE` 时返回空串，`hello.home` 原样上报。
pub fn home() -> String {
    std::env::var("USERPROFILE").unwrap_or_default()
}

/// The per-drive working directories of the `=C:` variables, which Node's `path.resolve` uses for drive-relative paths.
///
/// Windows 为每个盘符维护一个隐藏环境变量 `=C:`，记录该盘的当前目录；Node 的 `path.resolve`
/// 处理 `C:foo` 这类盘符相对路径时需要它。这里只收集名字恰好是 `=X:` 的变量，把键截成
/// 大写盘符（如 `C:`），值按字符串上报给 `hello.driveCwds`。
pub fn drive_cwds() -> Map<String, Value> {
    std::env::vars_os()
        .filter_map(|(key, value)| {
            let key = key.to_str()?;
            let bytes = key.as_bytes();
            (bytes.len() == 3
                && bytes[0] == b'='
                && bytes[1].is_ascii_alphabetic()
                && bytes[2] == b':')
                .then(|| {
                    (
                        key[1..].to_ascii_uppercase(),
                        Value::String(value.to_string_lossy().into_owned()),
                    )
                })
        })
        .collect()
}

/// Variables libuv copies from the parent into every child environment that lacks them.
const REQUIRED_VARIABLES: [&str; 11] = [
    "HOMEDRIVE",
    "HOMEPATH",
    "LOGONSERVER",
    "PATH",
    "SYSTEMDRIVE",
    "SYSTEMROOT",
    "TEMP",
    "USERDOMAIN",
    "USERNAME",
    "USERPROFILE",
    "WINDIR",
];

/// The child environment as Node builds it on Windows: the variables in object order, sorted by UTF-16 code units,
/// keeping the first of names that differ only in case; then libuv adds required variables the result lacks.
///
/// 细节：`set` 只合并**完全相同**的键（后写覆盖先写、位置不变）；排序按 UTF-16 码元
/// （`encode_utf16` 的比较），与 JavaScript 的字符串比较一致；`retain` 按 `to_uppercase()`
/// 去重，保留排序后第一个，因此 `Path` 与 `PATH` 同时存在时只留下一个；最后把
/// `REQUIRED_VARIABLES` 中缺失且能从守护进程环境取到的项追加到末尾。`inherit_env = false`
/// 时起点为空表，但仍会补齐这些必需变量（libuv 的行为）。
pub(super) fn child_environment(
    env: &Map<String, Value>,
    inherit_env: bool,
) -> Vec<(String, String)> {
    let mut entries: Vec<(String, String)> = Vec::new();
    let mut set =
        |key: String, value: String| match entries.iter_mut().find(|(name, _)| *name == key) {
            Some(entry) => entry.1 = value,
            None => entries.push((key, value)),
        };
    if inherit_env {
        for (key, value) in std::env::vars_os() {
            set(
                key.to_string_lossy().into_owned(),
                value.to_string_lossy().into_owned(),
            );
        }
    }
    for (key, value) in env {
        if let Some(value) = value.as_str() {
            set(key.clone(), value.to_string());
        }
    }
    entries.sort_by(|(a, _), (b, _)| a.encode_utf16().cmp(b.encode_utf16()));
    let mut seen = std::collections::HashSet::new();
    entries.retain(|(name, _)| seen.insert(name.to_uppercase()));
    for required in REQUIRED_VARIABLES {
        if !entries
            .iter()
            .any(|(name, _)| name.eq_ignore_ascii_case(required))
            && let Ok(value) = std::env::var(required)
        {
            entries.push((required.to_string(), value));
        }
    }
    entries
}

/// CreateProcessW requires a sorted, double-NUL-terminated UTF-16 environment.
pub(crate) fn environment_block(
    env: &Map<String, Value>,
    inherit_env: bool,
) -> std::io::Result<Vec<u16>> {
    let mut entries = child_environment(env, inherit_env);
    entries.sort_by_cached_key(|(key, _)| key.to_uppercase().encode_utf16().collect::<Vec<_>>());
    let mut block = Vec::new();
    for (key, value) in entries {
        let name = key.strip_prefix('=').unwrap_or(&key);
        if name.is_empty() || name.contains(['=', '\0']) || value.contains('\0') {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "invalid environment entry",
            ));
        }
        block.extend(key.encode_utf16().chain([b'=' as u16]));
        block.extend(value.encode_utf16().chain([0]));
    }
    if block.is_empty() {
        block.push(0);
    }
    block.push(0);
    Ok(block)
}
