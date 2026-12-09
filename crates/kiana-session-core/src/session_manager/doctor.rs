//! Diagnoses malformed or inconsistent session JSONL and parent links.

use std::collections::HashSet;
use std::path::Path;

use indexmap::IndexMap;
use kiana_ai::types::JsonValue;

use crate::session_writer_lease::{SessionWriterLease, SessionWriterLeaseError};

use super::entry::from_object;
use super::entry_types::SessionTypeMarker;
use super::file_backup::{create_session_backup, write_bytes_atomically};
use super::js::now_iso_string;
use super::jsonl::parse_session_entry_value;
use super::paths::resolve_path_default;
use super::{
    CURRENT_SESSION_VERSION, FileEntry, SessionHeader, SessionManagerError,
    assert_valid_session_id, create_session_id, entry_json_string, js_trim, js_truthy,
    node_fs_error,
};

// ---------------------------------------------------------------------------
// 会话文件体检与修复（`sessions doctor` / `--repair` 的库 API）
// ---------------------------------------------------------------------------

/// 会话文件体检结论。
///
/// 判定与加载器一致：前导空行与畸形行会被跳过，**首个**成功解析且为真值的行必须是合法
/// header（`type == "session"` 且 `id` 是字符串），否则文件整体视为
/// [`SessionManagerError::InvalidSessionFile`]。体检只读，不会补写末尾换行。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SessionFileHealth {
    /// 0 字节文件；首次打开时会写入新 header。
    Empty,
    /// 可正常加载。
    Loadable {
        /// 可加载的普通条目数（不含 header）。
        entry_count: usize,
        /// 加载时会被跳过的畸形行数（JSON 解析失败的非空行）。
        malformed_lines: usize,
    },
    /// 非空但无法解析出合法 header；打开时返回 `InvalidSessionFile`。
    InvalidSessionFile {
        /// 加载时会被跳过的畸形行数。
        malformed_lines: usize,
    },
}

impl SessionFileHealth {
    /// 是否可以正常加载。
    pub fn is_loadable(&self) -> bool {
        matches!(self, SessionFileHealth::Loadable { .. })
    }

    /// 加载时会被跳过的畸形行数。
    pub fn malformed_lines(&self) -> usize {
        match self {
            SessionFileHealth::Loadable {
                malformed_lines, ..
            }
            | SessionFileHealth::InvalidSessionFile { malformed_lines } => *malformed_lines,
            SessionFileHealth::Empty => 0,
        }
    }
}

/// 单个会话文件的体检结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionFileDiagnosis {
    /// 绝对化后的文件路径（与 [`SessionManager::open`](super::SessionManager::open) 的路径解析一致）。
    pub path: String,
    /// 体检结论。
    pub health: SessionFileHealth,
    /// 可加载文件中各个独立的 `parentId` 环。每个环按父链顺序列出条目 id，不重复起点。
    pub parent_cycles: Vec<Vec<String>>,
}

/// 会话目录体检报告（`files` 按路径排序）。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SessionDoctorReport {
    /// 目录下每个 `*.jsonl` 的体检结果。
    pub files: Vec<SessionFileDiagnosis>,
}

impl SessionDoctorReport {
    /// 可正常加载的文件数。
    pub fn loadable_count(&self) -> usize {
        self.files
            .iter()
            .filter(|file| file.health.is_loadable())
            .count()
    }

    /// 含畸形行的文件数（含可加载但丢行的文件）。
    pub fn malformed_file_count(&self) -> usize {
        self.files
            .iter()
            .filter(|file| file.health.malformed_lines() > 0)
            .count()
    }

    /// 含 `parentId` 环的文件数。
    pub fn parent_cycle_file_count(&self) -> usize {
        self.files
            .iter()
            .filter(|file| !file.parent_cycles.is_empty())
            .count()
    }

    /// `InvalidSessionFile` 文件数。
    pub fn invalid_count(&self) -> usize {
        self.files
            .iter()
            .filter(|file| matches!(file.health, SessionFileHealth::InvalidSessionFile { .. }))
            .count()
    }

    /// 0 字节文件数。
    pub fn empty_count(&self) -> usize {
        self.files
            .iter()
            .filter(|file| matches!(file.health, SessionFileHealth::Empty))
            .count()
    }
}

/// 体检单个会话文件（只读）。
pub fn diagnose_session_file(path: &str) -> Result<SessionFileDiagnosis, SessionManagerError> {
    let resolved = resolve_path_default(path);
    let bytes = std::fs::read(&resolved)?;
    let (health, parent_cycles) = diagnose_session_bytes(&bytes);
    Ok(SessionFileDiagnosis {
        path: resolved,
        health,
        parent_cycles,
    })
}

/// 体检目录下的全部 `*.jsonl`（不递归；`.bak-*` 备份不会被扫描）。
pub fn diagnose_session_dir(dir: &str) -> Result<SessionDoctorReport, SessionManagerError> {
    let resolved = resolve_path_default(dir);
    let mut paths = Vec::new();
    for entry in std::fs::read_dir(&resolved)? {
        let entry = entry?;
        let path = entry.path();
        if path
            .extension()
            .is_some_and(|extension| extension == "jsonl")
            && path.is_file()
        {
            paths.push(path.to_string_lossy().into_owned());
        }
    }
    paths.sort();
    let mut files = Vec::with_capacity(paths.len());
    for path in paths {
        files.push(diagnose_session_file(&path)?);
    }
    Ok(SessionDoctorReport { files })
}

fn diagnose_session_bytes(bytes: &[u8]) -> (SessionFileHealth, Vec<Vec<String>>) {
    if bytes.is_empty() {
        return (SessionFileHealth::Empty, Vec::new());
    }
    let scan = scan_session_file(bytes);
    match scan.first_truthy_index {
        Some(index) if scan.lines[index].header.is_some() => (
            SessionFileHealth::Loadable {
                entry_count: scan.truthy_lines.saturating_sub(scan.header_lines),
                malformed_lines: scan.malformed_lines,
            },
            find_parent_cycles(&scan),
        ),
        _ => (
            SessionFileHealth::InvalidSessionFile {
                malformed_lines: scan.malformed_lines,
            },
            Vec::new(),
        ),
    }
}

fn find_parent_cycles(scan: &SessionFileScan) -> Vec<Vec<String>> {
    // 与分支索引一致：只沿非空字符串父指针，重复条目 id 以后出现的为准。
    let mut parents = IndexMap::new();
    for line in &scan.lines {
        let Some(JsonValue::Object(entry)) = &line.value else {
            continue;
        };
        if entry.get("type").and_then(JsonValue::as_str) == Some("session") {
            continue;
        }
        if let Some(id) = entry.get("id").and_then(JsonValue::as_str) {
            let parent = entry
                .get("parentId")
                .and_then(JsonValue::as_str)
                .filter(|id| !id.is_empty());
            parents.insert(id, parent);
        }
    }

    let mut checked: HashSet<&str> = HashSet::new();
    let mut path: Vec<&str> = Vec::new();
    let mut cycles = Vec::new();
    for &start in parents.keys() {
        path.clear();
        let mut current = Some(start);
        while let Some(id) = current {
            let Some(&parent) = parents.get(id) else {
                break;
            };
            if !checked.insert(id) {
                // 到达本次路径中的 id 才是新环；已检查的其它路径无需重走。
                if let Some(offset) = path.iter().position(|&visited| visited == id) {
                    cycles.push(path[offset..].iter().map(|&id| id.to_owned()).collect());
                }
                break;
            }
            path.push(id);
            current = parent;
        }
    }
    cycles
}

/// 修复策略。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionRepairStrategy {
    /// 文件已健康（无畸形行），未做修改。
    NotNeeded,
    /// 空文件（或只有空白行）：写入新 header。
    EmptyFileHeader,
    /// header 有效但有畸形行：丢弃畸形行后重写（原内容保留在备份中）。
    RemovedMalformedLines,
    /// 没有合法 header：在现有可解析记录前补写合法 header。
    PrependedHeader,
    /// 存在合法 header：截取到首个合法 header，丢弃其前的损坏前缀。
    TruncatedToHeader,
}

/// 修复结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionRepairOutcome {
    /// 绝对化后的文件路径。
    pub path: String,
    /// 实际采用的修复策略。
    pub strategy: SessionRepairStrategy,
    /// 修复前的备份路径；`NotNeeded` 与空文件修复时为 `None`。
    pub backup_path: Option<String>,
    /// 未能保留的非空行数（畸形行、假值行、被替换的损坏 header 行）。修复前的完整内容
    /// 始终在 `backup_path` 中，绝不会静默丢数据。
    pub dropped_lines: usize,
    /// 保留下来的普通条目数（不含 header）。
    pub kept_entries: usize,
}

/// 体检并修复一个会话文件（幂等；重复调用不会重复备份或改写）。
///
/// 规则：
/// - 已健康（可加载且无畸形行）→ [`SessionRepairStrategy::NotNeeded`]，不写盘；
/// - 0 字节或只有空白行 → 写入新 header（没有数据可丢，不备份）；
/// - 可加载但有畸形行 → 先备份，再丢弃畸形行/假值行；
/// - `InvalidSessionFile` → 先备份，再“截取到首个合法 header”或“补写合法 header”；
///   没有任何可解析记录时返回 [`SessionManagerError::SessionRepairFailed`]，备份保留。
///
/// 写盘走同目录临时文件 + `rename`；写失败也返回 `SessionRepairFailed` 并给出备份路径。
pub fn repair_session_file(path: &str) -> Result<SessionRepairOutcome, SessionManagerError> {
    let resolved = resolve_path_default(path);
    // 与会话 append/rewrite 共用 writer lease：既拒绝其它进程的活跃写者，也在本进程内
    // 串行化 repair 与 SessionManager。lease 覆盖读取、决策、备份和 rename 的整个事务。
    let lease = SessionWriterLease::acquire(Path::new(&resolved)).map_err(|error| match error {
        SessionWriterLeaseError::Busy { path } => SessionManagerError::SessionBusy { path },
        SessionWriterLeaseError::Io { error, path } => node_fs_error(error, "open", &path),
    })?;
    let _write_guard = lease.lock();
    let bytes = std::fs::read(&resolved)?;

    if bytes.is_empty() {
        return write_empty_session_header(&resolved);
    }

    let scan = scan_session_file(&bytes);
    let invalid = match scan.first_truthy_index {
        Some(index) => scan.lines[index].header.is_none(),
        None => true,
    };

    if !invalid && scan.malformed_lines == 0 {
        return Ok(SessionRepairOutcome {
            path: resolved,
            strategy: SessionRepairStrategy::NotNeeded,
            backup_path: None,
            dropped_lines: 0,
            kept_entries: scan.truthy_lines.saturating_sub(scan.header_lines),
        });
    }

    // 只有空白行：与空文件等价，直接补 header（没有数据可丢）。
    if invalid && scan.truthy_lines == 0 && scan.malformed_lines == 0 {
        return write_empty_session_header(&resolved);
    }

    let backup_path = create_session_backup(&resolved)?;

    if !invalid {
        let kept: Vec<&ScannedSessionLine> = scan
            .lines
            .iter()
            .filter(|line| line.kind == ScannedLineKind::Truthy)
            .collect();
        let content = join_session_lines(kept.iter().map(|line| line.raw.as_str()));
        write_repaired_session(&resolved, &content, &backup_path)?;
        return Ok(SessionRepairOutcome {
            path: resolved,
            strategy: SessionRepairStrategy::RemovedMalformedLines,
            backup_path: Some(backup_path),
            dropped_lines: non_blank_line_count(&scan) - kept.len(),
            kept_entries: kept.len() - kept.iter().filter(|line| line.header.is_some()).count(),
        });
    }

    // 存在合法 header：丢弃它之前的全部内容（损坏前缀），保留 header 及其后的可解析记录。
    if let Some(header_index) = scan.lines.iter().position(|line| line.header.is_some()) {
        let kept: Vec<&ScannedSessionLine> = scan.lines[header_index..]
            .iter()
            .filter(|line| line.kind == ScannedLineKind::Truthy)
            .collect();
        let content = join_session_lines(kept.iter().map(|line| line.raw.as_str()));
        write_repaired_session(&resolved, &content, &backup_path)?;
        return Ok(SessionRepairOutcome {
            path: resolved,
            strategy: SessionRepairStrategy::TruncatedToHeader,
            backup_path: Some(backup_path),
            dropped_lines: non_blank_line_count(&scan) - kept.len(),
            kept_entries: kept.len() - kept.iter().filter(|line| line.header.is_some()).count(),
        });
    }

    // 没有合法 header：补写一个，保留所有可解析的非 session 记录。
    let kept: Vec<&ScannedSessionLine> = scan
        .lines
        .iter()
        .filter(|line| {
            line.kind == ScannedLineKind::Truthy
                && line
                    .value
                    .as_ref()
                    .is_some_and(|value| !is_session_object(value))
        })
        .collect();
    if kept.is_empty() {
        return Err(SessionManagerError::SessionRepairFailed {
            path: resolved,
            backup_path: Some(backup_path),
            reason: "no recoverable records".to_string(),
        });
    }
    let header = synthesized_session_header(first_session_object(&scan));
    let header_line = entry_json_string(&FileEntry::Header(header));
    let content = join_session_lines(
        std::iter::once(header_line.as_str()).chain(kept.iter().map(|line| line.raw.as_str())),
    );
    write_repaired_session(&resolved, &content, &backup_path)?;
    Ok(SessionRepairOutcome {
        path: resolved,
        strategy: SessionRepairStrategy::PrependedHeader,
        backup_path: Some(backup_path),
        dropped_lines: non_blank_line_count(&scan) - kept.len(),
        kept_entries: kept.len(),
    })
}

/// 空文件/纯空白文件的修复：写入一个新 header（不备份，因为没有内容可丢）。
fn write_empty_session_header(path: &str) -> Result<SessionRepairOutcome, SessionManagerError> {
    let header = synthesized_session_header(None);
    let header_line = entry_json_string(&FileEntry::Header(header));
    let content = join_session_lines(std::iter::once(header_line.as_str()));
    write_bytes_atomically(path, content.as_bytes()).map_err(|error| {
        SessionManagerError::SessionRepairFailed {
            path: path.to_string(),
            backup_path: None,
            reason: error.to_string(),
        }
    })?;
    Ok(SessionRepairOutcome {
        path: path.to_string(),
        strategy: SessionRepairStrategy::EmptyFileHeader,
        backup_path: None,
        dropped_lines: 0,
        kept_entries: 0,
    })
}

/// 把修复结果原子写回原文件；失败时把备份路径带进错误。
fn write_repaired_session(
    path: &str,
    content: &str,
    backup_path: &str,
) -> Result<(), SessionManagerError> {
    write_bytes_atomically(path, content.as_bytes()).map_err(|error| {
        SessionManagerError::SessionRepairFailed {
            path: path.to_string(),
            backup_path: Some(backup_path.to_string()),
            reason: error.to_string(),
        }
    })
}

fn join_session_lines<'a>(lines: impl IntoIterator<Item = &'a str>) -> String {
    let mut content = String::new();
    for line in lines {
        content.push_str(line);
        content.push('\n');
    }
    content
}

fn non_blank_line_count(scan: &SessionFileScan) -> usize {
    scan.lines
        .iter()
        .filter(|line| line.kind != ScannedLineKind::Blank)
        .count()
}

/// 一行会话文件的分类结果。
struct ScannedSessionLine {
    /// 原始行内容（不含换行符）。
    raw: String,
    kind: ScannedLineKind,
    /// `JSON.parse` 成功的值（空行/畸形行为 `None`）。
    value: Option<JsonValue>,
    /// `value` 是合法 session header 时的反序列化结果。
    header: Option<SessionHeader>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ScannedLineKind {
    /// 空行（`js_trim` 后为空）。
    Blank,
    /// JSON 解析失败的非空行。
    Malformed,
    /// 解析成功且为真值：加载器会保留的行。
    Truthy,
    /// 解析成功但为假值（`null`/`false`/`0`/`""`）：加载器会跳过。
    Falsy,
}

struct SessionFileScan {
    lines: Vec<ScannedSessionLine>,
    malformed_lines: usize,
    truthy_lines: usize,
    /// 合法 header 行数（正常文件为 1；后续重复 header 也算）。
    header_lines: usize,
    /// 第一条真值行在 `lines` 中的下标（不要求是 header）。
    first_truthy_index: Option<usize>,
}

/// 逐行扫描会话文件字节（与加载器相同的解码与分行语义）。
fn scan_session_file(bytes: &[u8]) -> SessionFileScan {
    let text = String::from_utf8_lossy(bytes);
    let mut scan = SessionFileScan {
        lines: Vec::new(),
        malformed_lines: 0,
        truthy_lines: 0,
        header_lines: 0,
        first_truthy_index: None,
    };
    for raw in text.split('\n') {
        if js_trim(raw).is_empty() {
            scan.lines.push(ScannedSessionLine {
                raw: raw.to_string(),
                kind: ScannedLineKind::Blank,
                value: None,
                header: None,
            });
            continue;
        }
        let Some(value) = parse_session_entry_value(raw) else {
            scan.malformed_lines += 1;
            scan.lines.push(ScannedSessionLine {
                raw: raw.to_string(),
                kind: ScannedLineKind::Malformed,
                value: None,
                header: None,
            });
            continue;
        };
        let truthy = js_truthy(&value);
        let header = truthy.then(|| session_header_from_value(&value)).flatten();
        if truthy {
            scan.truthy_lines += 1;
            if scan.first_truthy_index.is_none() {
                scan.first_truthy_index = Some(scan.lines.len());
            }
        }
        if header.is_some() {
            scan.header_lines += 1;
        }
        scan.lines.push(ScannedSessionLine {
            raw: raw.to_string(),
            kind: if truthy {
                ScannedLineKind::Truthy
            } else {
                ScannedLineKind::Falsy
            },
            value: Some(value),
            header,
        });
    }
    scan
}

/// 值是否是合法 session header；是则返回反序列化结果。
fn session_header_from_value(value: &JsonValue) -> Option<SessionHeader> {
    let JsonValue::Object(map) = value else {
        return None;
    };
    let object = kiana_ai::utils::json_parse::json_object_from_map(map.clone());
    if object.get("type").and_then(JsonValue::as_str) != Some("session") {
        return None;
    }
    from_object::<SessionHeader>(&object)
}

/// 值是否是 `type == "session"` 的对象（不要求 header 合法）。
fn is_session_object(value: &JsonValue) -> bool {
    match value {
        JsonValue::Object(map) => map.get("type").and_then(JsonValue::as_str) == Some("session"),
        _ => false,
    }
}

/// 扫描到的第一个 `type == "session"` 对象（用于修复时抢救 id/cwd 等字段）。
fn first_session_object(scan: &SessionFileScan) -> Option<&JsonValue> {
    scan.lines
        .iter()
        .find_map(|line| line.value.as_ref().filter(|value| is_session_object(value)))
}

/// 为修复后的文件生成合法 header：尽量沿用原损坏 header 里的字符串字段。
fn synthesized_session_header(source: Option<&JsonValue>) -> SessionHeader {
    let mut id = None;
    let mut timestamp = None;
    let mut cwd = None;
    let mut parent_session = None;
    if let Some(JsonValue::Object(map)) = source {
        if let Some(value) = map.get("id").and_then(JsonValue::as_str)
            && assert_valid_session_id(value).is_ok()
        {
            id = Some(value.to_string());
        }
        timestamp = map
            .get("timestamp")
            .and_then(JsonValue::as_str)
            .map(str::to_string);
        cwd = map
            .get("cwd")
            .and_then(JsonValue::as_str)
            .map(str::to_string);
        parent_session = map
            .get("parentSession")
            .and_then(JsonValue::as_str)
            .map(str::to_string);
    }
    SessionHeader {
        kind: SessionTypeMarker::Marker,
        version: Some(CURRENT_SESSION_VERSION),
        id: id.unwrap_or_else(create_session_id),
        timestamp: Some(timestamp.unwrap_or_else(now_iso_string)),
        cwd,
        parent_session,
    }
}
