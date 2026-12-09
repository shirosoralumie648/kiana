//! Reads session headers and locates session storage for a workspace.

use std::io::{BufReader, Read};
use std::path::Path;
use std::time::UNIX_EPOCH;

use kiana_ai::types::JsonValue;

use super::entry::from_object;
use super::jsonl::{Utf8StreamDecoder, parse_session_entry_value};
use super::paths::{path_join, resolve_path_default};
use super::{
    MAX_SESSION_HEADER_SCAN_BYTES, SESSION_HEADER_READ_BUFFER_SIZE, SessionHeader,
    SessionManagerError, js_trim, js_truthy, node_fs_error,
};

/// 读取会话头（最多扫描 1 MiB）。
///
/// 返回值：`Ok(Some(header))` 命中；`Ok(None)` 表示首条真值行不是 session header（或者
/// 扫描到 EOF 仍未命中）；`Err(HeaderScanLimit)` 表示读满 1 MiB 后 EOF 探测仍读到字节
/// （文件还有未读内容）——可能由超大 header 造成，也可能由大量空行/畸形行铺满 1 MiB 前缀
/// 造成（扫描过程中确实会遇到并处理换行，只是总字节数先到上限）。`open` 用
/// `is_header_scan_limit()` 识别这种情况并回退到全量流式加载，其余错误原样上抛。
///
/// 空白行与畸形行会被跳过并继续向前找；一旦读到“真值且不是 header”的行就立即停止，
/// 不会越过它继续向后找。
///
/// TS: `session-manager.ts#readSessionHeader`
pub(super) fn read_session_header(
    file_path: &str,
) -> Result<Option<SessionHeader>, SessionManagerError> {
    let file = std::fs::File::open(file_path)?;
    let mut reader = BufReader::with_capacity(SESSION_HEADER_READ_BUFFER_SIZE, file);
    let mut decoder = Utf8StreamDecoder::default();
    let mut line_chunks = String::new();
    let mut scanned_bytes = 0usize;
    let mut buffer = vec![0u8; SESSION_HEADER_READ_BUFFER_SIZE];

    // 按块读到扫描上限；只有遇到换行才把累计的 `line_chunks` 当作完整一行解析，
    // 一命中（header 或“确定不是 header”）就返回，不再读后续内容。
    while scanned_bytes < MAX_SESSION_HEADER_SCAN_BYTES {
        let read_length = buffer
            .len()
            .min(MAX_SESSION_HEADER_SCAN_BYTES - scanned_bytes);
        let bytes_read = reader.read(&mut buffer[..read_length])?;
        if bytes_read == 0 {
            line_chunks.push_str(&decoder.end());
            return Ok(parse_session_header_candidate(&line_chunks).unwrap_or(None));
        }
        scanned_bytes += bytes_read;
        let chunk = decoder.write(&buffer[..bytes_read]);
        let mut line_start = 0usize;
        while let Some(offset) = chunk[line_start..].find('\n') {
            let newline_index = line_start + offset;
            line_chunks.push_str(&chunk[line_start..newline_index]);
            if let Some(candidate) = parse_session_header_candidate(&line_chunks) {
                return Ok(candidate);
            }
            line_chunks.clear();
            line_start = newline_index + 1;
        }
        line_chunks.push_str(&chunk[line_start..]);
    }

    // 探测 EOF：恰好结束在扫描上限的、无换行的 header 仍然允许。
    let mut probe = [0u8; 1];
    if reader.read(&mut probe)? == 0 {
        line_chunks.push_str(&decoder.end());
        return Ok(parse_session_header_candidate(&line_chunks).unwrap_or(None));
    }
    Err(SessionManagerError::HeaderScanLimit {
        path: file_path.to_string(),
    })
}

/// `Some(Some(header))` 命中；`Some(None)` 停止（解析出非 header）；`None` 继续扫描。
fn parse_session_header_candidate(line: &str) -> Option<Option<SessionHeader>> {
    if js_trim(line).is_empty() {
        return None;
    }
    let value = parse_session_entry_value(line)?;
    // TS: `if (!entry) return undefined`（解析出的假值按畸形行跳过）。
    if !js_truthy(&value) {
        return None;
    }
    match value {
        JsonValue::Object(map) => {
            let object = kiana_ai::utils::json_parse::json_object_from_map(map);
            if object.get("type").and_then(JsonValue::as_str) == Some("session")
                && let Some(header) = from_object::<SessionHeader>(&object)
            {
                return Some(Some(header));
            }
            Some(None)
        }
        // 非对象没有 `.type` → 停止扫描。
        _ => Some(None),
    }
}

/// 发现用头部读取：吞掉一切异常返回 `None`。
pub(super) fn read_session_header_for_discovery(file_path: &str) -> Option<SessionHeader> {
    read_session_header(file_path).ok().flatten()
}

/// `sessionCwdMatches(cwd, resolvedCwd)`。
pub(super) fn session_cwd_matches(cwd: Option<&str>, resolved_cwd: &str) -> bool {
    match cwd {
        Some(cwd) if !cwd.is_empty() => resolve_path_default(cwd) == resolved_cwd,
        _ => false,
    }
}

// ---------------------------------------------------------------------------
// 会话目录
// ---------------------------------------------------------------------------

/// 默认 agent 目录（`getAgentDir()`）。
pub(super) fn default_agent_dir() -> String {
    kiana_core::config::get_agent_dir()
        .to_string_lossy()
        .into_owned()
}

/// `getDefaultSessionDirPath(cwd, agentDir?)`。
///
/// 目录名形如 `<agentDir>/sessions/--<cwd>--`：先解析为绝对路径，去掉开头的 `/` 或 `\`，
/// 再把 `/`、`\`、`:` 替换成 `-`。它只是**路径计算**，不创建目录，也不检查是否存在。
///
/// TS: `session-manager.ts#getDefaultSessionDirPath`
pub fn get_default_session_dir_path(cwd: &str, agent_dir: &str) -> String {
    let resolved_cwd = resolve_path_default(cwd);
    let resolved_agent_dir = resolve_path_default(agent_dir);
    let stripped = resolved_cwd
        .strip_prefix('/')
        .or_else(|| resolved_cwd.strip_prefix('\\'))
        .unwrap_or(&resolved_cwd);
    let safe_path = format!(
        "--{}--",
        stripped
            .chars()
            .map(|c| match c {
                '/' | '\\' | ':' => '-',
                other => other,
            })
            .collect::<String>()
    );
    path_join(&[&resolved_agent_dir, "sessions", &safe_path])
}

/// `getDefaultSessionDir(cwd, agentDir?)`：目录不存在时递归创建。
///
/// `agent_dir` 缺省时用 `kiana_core::config::get_agent_dir()`。创建失败会把 `io::Error`
/// 包装成 Node 风格文案（`EACCES: permission denied, mkdir '<dir>'`），因为 CLI 直接打印
/// 错误信息。已存在时不验证它是不是目录。
///
/// TS: `session-manager.ts#getDefaultSessionDir`
pub fn get_default_session_dir(
    cwd: &str,
    agent_dir: Option<&str>,
) -> Result<String, SessionManagerError> {
    let agent_dir = agent_dir
        .map(str::to_string)
        .unwrap_or_else(default_agent_dir);
    let session_dir = get_default_session_dir_path(cwd, &agent_dir);
    if !Path::new(&session_dir).exists() {
        std::fs::create_dir_all(&session_dir)
            .map_err(|error| node_fs_error(error, "mkdir", &session_dir))?;
    }
    Ok(session_dir)
}

/// `sessionDir ? normalizePath(sessionDir) : getDefaultSessionDir(cwd)`。
pub(super) fn resolve_session_dir(
    cwd: &str,
    session_dir: Option<&str>,
) -> Result<String, SessionManagerError> {
    match session_dir {
        Some(dir) if !dir.is_empty() => {
            Ok(kiana_core::paths::normalize_path(dir, &Default::default()))
        }
        _ => get_default_session_dir(cwd, None),
    }
}

/// `findMostRecentSession(sessionDir, cwd?)`。
///
/// 按文件 mtime 降序（`NaN`/相同值视为相等，稳定排序）扫描 `.jsonl`，返回第一条 header
/// 有效且（可选的）cwd 匹配的文件路径；header 读取失败或超过扫描上限的文件被跳过。
/// 目录不可读、任一条目读取失败或 stat 失败都会直接返回 `None`（TS 把整段逻辑包在
/// try/catch 里，一次失败就放弃整个查找），不会跳过该文件继续找。
///
/// TS: `session-manager.ts#findMostRecentSession`
pub fn find_most_recent_session(session_dir: &str, cwd: Option<&str>) -> Option<String> {
    let resolved_session_dir = kiana_core::paths::normalize_path(session_dir, &Default::default());
    // TS: `const resolvedCwd = cwd ? resolvePath(cwd) : undefined`（空串是假值，不过滤）。
    let resolved_cwd = cwd.filter(|cwd| !cwd.is_empty()).map(resolve_path_default);
    let entries = std::fs::read_dir(&resolved_session_dir).ok()?;
    let mut files: Vec<(String, f64)> = Vec::new();
    for entry in entries {
        // 与 TS 的 try/catch 一致：任意条目/stat 失败都会让整个查找返回 None。
        let entry = entry.ok()?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if !name.ends_with(".jsonl") {
            continue;
        }
        let path = path_join(&[&resolved_session_dir, &name]);
        let metadata = std::fs::metadata(&path).ok()?;
        files.push((path, mtime_ms(&metadata)));
    }
    // 降序；mtime 相同或为 NaN 时返回 Equal，保留 readdir 的原始相对顺序（稳定排序）。
    files.sort_by(|a, b| {
        let delta = b.1 - a.1;
        if delta.is_nan() || delta == 0.0 {
            std::cmp::Ordering::Equal
        } else if delta < 0.0 {
            std::cmp::Ordering::Less
        } else {
            std::cmp::Ordering::Greater
        }
    });
    for (path, _) in files {
        let Some(header) = read_session_header_for_discovery(&path) else {
            continue;
        };
        if let Some(resolved_cwd) = &resolved_cwd
            && !session_cwd_matches(header.cwd_string(), resolved_cwd)
        {
            continue;
        }
        return Some(path);
    }
    None
}

/// `Stats.mtimeMs`（浮点毫秒）。
pub(super) fn mtime_ms(metadata: &std::fs::Metadata) -> f64 {
    metadata
        .modified()
        .ok()
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .map(|delta| delta.as_secs_f64() * 1000.0)
        .unwrap_or(f64::NAN)
}
