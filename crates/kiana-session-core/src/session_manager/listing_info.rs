//! Builds session list metadata from the header and message activity.

use std::fs::File;
use std::io::{self, BufRead, BufReader, Read, Seek, SeekFrom};

use kiana_ai::types::JsonValue;
use kiana_ai::utils::abort::AbortScope;

use crate::messages::js_date_time;

use super::discovery::mtime_ms;
use super::{
    SessionListError, SessionManagerError, js_date_constructor_time, js_to_string, js_trim,
    js_truthy, throw_if_aborted,
};

const FULL_SCAN_MAX_BYTES: u64 = 1024 * 1024;
const HEAD_SCAN_BYTES: usize = 64 * 1024;
const TAIL_SCAN_BYTES: usize = 32 * 1024;
const LINE_READ_BUFFER_BYTES: usize = 8 * 1024;

/// 列表扫描时的文件身份，用于防止选择后打开了替换文件。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionFileSnapshot {
    #[cfg(unix)]
    dev: u64,
    #[cfg(unix)]
    ino: u64,
    #[cfg(windows)]
    volume: u64,
    #[cfg(windows)]
    file_index: u64,
    len: u64,
    modified: Option<std::time::SystemTime>,
}

impl SessionFileSnapshot {
    pub(super) fn same_file_as(&self, other: &Self) -> bool {
        #[cfg(unix)]
        {
            self.dev == other.dev && self.ino == other.ino
        }
        #[cfg(windows)]
        {
            self.volume == other.volume && self.file_index == other.file_index
        }
        #[cfg(not(any(unix, windows)))]
        {
            self == other
        }
    }

    pub(super) fn len(&self) -> u64 {
        self.len
    }

    pub(super) fn from_file(file: &File) -> io::Result<Self> {
        #[cfg(unix)]
        use std::os::unix::fs::MetadataExt;
        let metadata = file.metadata()?;
        #[cfg(windows)]
        let (volume, file_index) = {
            let info = winapi_util::file::information(file)?;
            let volume = info.volume_serial_number();
            let file_index = info.file_index();
            if volume == 0 || file_index == 0 {
                return Err(io::Error::other("file identity unavailable"));
            }
            (volume, file_index)
        };
        Ok(Self {
            #[cfg(unix)]
            dev: metadata.dev(),
            #[cfg(unix)]
            ino: metadata.ino(),
            #[cfg(windows)]
            volume,
            #[cfg(windows)]
            file_index,
            len: metadata.len(),
            modified: metadata.modified().ok(),
        })
    }
}

/// 会话列表项。
///
/// `created` / `modified` 是 JS `Date` 的 `getTime()` 语义（Unix 毫秒 `f64`；无效日期为
/// `NaN`）——TS 的 `SessionInfo` 里是 `Date` 对象，Rust 没有跨 crate 冻结的形状。
///
/// `modified` 的优先级：最新一条 user/assistant 消息的活动时间（必须 > 0）→ header 的
/// `timestamp`（必须能解析）→ 文件 mtime。`message_count` 统计所有 `type == "message"`
/// 的条目（含 system/toolResult，以及 `message` 为其它非对象值——字符串/数字/布尔/数组——
/// 的畸形条目）；`message` 缺失或为 `null` 会让整个会话不可读，`build_session_info` 随之
/// 返回 `Ok(None)`，因此不会产生带 `message_count` 的 `SessionInfo`。`first_message` /
/// `all_messages_text` 只统计能提取出非空文本的 user/assistant 消息。
/// 超过 1 MiB 的文件只读取开头 64 KiB 与末尾 32 KiB 中的完整条目，列表中的消息计数、
/// 搜索文本、预览与活动时间只反映所读窗口，标题取窗口内最新的设置。
///
/// TS: `session-manager.ts#SessionInfo`
#[derive(Debug, Clone, PartialEq)]
pub struct SessionInfo {
    /// 会话文件路径。
    pub path: String,
    /// 会话 id。
    pub id: String,
    /// 会话启动时的 cwd（旧会话为空串）。
    pub cwd: String,
    /// 用户设置的显示名。
    pub name: Option<String>,
    /// fork 来源路径。
    pub parent_session_path: Option<String>,
    /// `new Date(header.timestamp)` 的毫秒值（可能 `NaN`）。
    pub created: f64,
    /// 最后活动时间（毫秒；可能 `NaN`）。
    pub modified: f64,
    /// 扫描到的消息条目数（含 system/toolResult）。
    pub message_count: usize,
    /// 扫描到的第一条非空 user 文本（无则 `"(no messages)"`）。
    pub first_message: String,
    /// 扫描到的 user+assistant 文本以单个空格连接。
    pub all_messages_text: String,
}

/// 一次列表扫描产生的可安全恢复选择。
#[derive(Debug, Clone, PartialEq)]
pub struct SessionSelection {
    pub(super) info: SessionInfo,
    pub(super) snapshot: SessionFileSnapshot,
    sample_digest: [u8; 32],
}

impl SessionSelection {
    /// 判断两次列表扫描是否观察到相同文件与摘要窗口。
    pub fn same_snapshot(&self, other: &Self) -> bool {
        self.info.path == other.info.path
            && self.snapshot == other.snapshot
            && self.sample_digest == other.sample_digest
    }

    pub(super) fn verify_sample(&self) -> Result<(), SessionManagerError> {
        let mut file = File::open(&self.info.path)?;
        let before = SessionFileSnapshot::from_file(&file)?;
        if before != self.snapshot
            || sample_digest(&mut file, before.len())? != self.sample_digest
            || SessionFileSnapshot::from_file(&file)? != before
            || SessionFileSnapshot::from_file(&File::open(&self.info.path)?)? != before
        {
            return Err(SessionManagerError::SessionFileConflict {
                path: self.info.path.clone(),
                reason: "selected file changed since listing".to_string(),
            });
        }
        Ok(())
    }
}

fn sample_digest(file: &mut File, len: u64) -> io::Result<[u8; 32]> {
    use sha2::{Digest, Sha256};
    let mut hash = Sha256::new();
    for (offset, size) in [
        (0, len.min(HEAD_SCAN_BYTES as u64)),
        (
            len.saturating_sub(TAIL_SCAN_BYTES as u64),
            len.min(TAIL_SCAN_BYTES as u64),
        ),
    ] {
        file.seek(SeekFrom::Start(offset))?;
        let mut window = vec![0; size as usize];
        file.read_exact(&mut window)?;
        hash.update(&window);
    }
    Ok(hash.finalize().into())
}

impl std::ops::Deref for SessionSelection {
    type Target = SessionInfo;
    fn deref(&self) -> &SessionInfo {
        &self.info
    }
}

/// `getMessageActivityTime(entry)`（原始 JSON 版本）。
///
/// 只在 `message` 是对象、含 `content` 键且 `role` 是 user/assistant 时返回时间：
/// `message.timestamp` 是数字时直接用它（结束时间），否则把 `entry.timestamp` 按
/// `new Date(...).getTime()` 解析；都无效时返回 `None`。
fn message_activity_time(entry: &serde_json::Map<String, JsonValue>) -> Option<f64> {
    let message = entry.get("message")?.as_object()?;
    // TS `isMessageWithContent`：`typeof message.role === "string" && "content" in message`。
    if !message.contains_key("content") {
        return None;
    }
    let role = message.get("role")?.as_str()?;
    if role != "user" && role != "assistant" {
        return None;
    }
    if let Some(timestamp) = message.get("timestamp").and_then(JsonValue::as_f64) {
        return Some(timestamp);
    }
    // `new Date(entry.timestamp).getTime()`：非字符串也按 Date 构造器强制转换。
    let parsed = js_date_constructor_time(entry.get("timestamp"));
    if parsed.is_nan() { None } else { Some(parsed) }
}

/// `extractTextContent(message)`（原始 JSON 版本）。
///
/// 与 TS 一样不做类型校验：
/// - `content` 是字符串 → 原样；
/// - 是数组 → 过滤 `block.type === "text"`（访问 `null` 块的 `.type` 会抛 TypeError），
///   再按 `.map(block => block.text).join(" ")` 拼接（`undefined`/`null` 元素渲染为空串，
///   其它值按 JS `ToString`）；
/// - 其它（`null`/对象/数字/布尔…）→ `content.filter is not a function`，同样抛错。
///
/// `Err(())` 表示 TS 会抛错（整个会话不可读）；`Ok(None)` 表示没有 `content` 键
/// （调用方在 `isMessageWithContent` 处已跳过）。
fn extract_text_content(
    message: &serde_json::Map<String, JsonValue>,
) -> Result<Option<String>, ()> {
    let Some(content) = message.get("content") else {
        return Ok(None);
    };
    if let Some(text) = content.as_str() {
        return Ok(Some(text.to_string()));
    }
    let Some(blocks) = content.as_array() else {
        return Err(());
    };
    let mut parts: Vec<String> = Vec::with_capacity(blocks.len());
    for block in blocks {
        match block {
            // `block.type` on null/undefined 抛 TypeError（undefined 不会出现在 JSON 数组里）。
            JsonValue::Null => return Err(()),
            JsonValue::Object(object)
                if object.get("type").and_then(JsonValue::as_str) == Some("text") =>
            {
                // `Array.prototype.join`：undefined/null 元素写成空串，其余按 `String(value)`。
                parts.push(match object.get("text") {
                    None | Some(JsonValue::Null) => String::new(),
                    Some(value) => js_to_string(Some(value)),
                });
            }
            // 数字/布尔/字符串/数组/非 text 对象的 `.type` 不是 "text"，不过滤也不抛错。
            _ => {}
        }
    }
    Ok(Some(parts.join(" ")))
}

/// `buildSessionInfo(filePath, signal?, fileStats?)`。
///
/// IO/解析错误返回 `Ok(None)`（对应 TS 的 catch：一个损坏文件不影响整个列表）；取消返回
/// `Err`（对应 TS 的 `throwIfAborted`），错误名恒为 `AbortError`（除非 abort reason 自带
/// name/message）。`mtime` 由调用方传入时沿用列表取得的时间戳。
pub(super) async fn build_session_info(
    file_path: &str,
    signal: Option<&AbortScope>,
    mtime: Option<f64>,
) -> Result<Option<SessionSelection>, SessionListError> {
    // 读取和解析整份会话文件可能很大（超过 1MiB 时还会多次 seek 扫描），放到阻塞线程池，
    // 避免卡住主运行时线程。闭包拥有路径和 signal，取消检查仍在 `read_lines` 的每个检查点。
    let owned_path = file_path.to_owned();
    let owned_signal = signal.cloned();
    let worker_signal = owned_signal.clone();
    let joined = tokio::task::spawn_blocking(move || {
        build_session_info_inner(&owned_path, worker_signal.as_ref(), mtime)
    })
    .await;
    match joined {
        Ok(Ok(info)) => Ok(info),
        Ok(Err(_)) => {
            throw_if_aborted(owned_signal.as_ref())?;
            Ok(None)
        }
        Err(join_error) => Err(SessionListError {
            name: "Error".to_string(),
            message: format!("session info task failed: {join_error}"),
        }),
    }
}

/// `buildSessionInfo` 的实现（不吞错误，供列表与 `build_session_info` 共用）。
///
/// 扫描顺序固定：首个真值行必须是 `{type:"session"}` 对象，否则整个文件返回
/// `Ok(None)`；之后逐行处理：
/// - `session_info` 的 `name` 每次经过 JS trim，后出现的覆盖先前的（空串表示清空标题）；
/// - 每条 `message` 都计入 `message_count`（即使 `message` 不是对象），但只有
///   user/assistant 且能提取出非空文本的才进入 `all_messages_text`；
/// - `last_activity_time` 取各条消息活动时间的最大值（只有 > 0 才用于 `modified`）；
/// - 非法 `name` 类型、`message` 为 null/缺失、`content` 为 null/对象等会让 TS 抛
///   TypeError 的输入返回 `Err`，最终由 `build_session_info` 变成 `Ok(None)`。
pub(super) fn build_session_info_inner(
    file_path: &str,
    signal: Option<&AbortScope>,
    mtime: Option<f64>,
) -> Result<Option<SessionSelection>, SessionManagerError> {
    let mut file = File::open(file_path)?;
    let metadata = file.metadata()?;
    let snapshot = SessionFileSnapshot::from_file(&file)?;
    let stats_mtime = mtime.unwrap_or_else(|| mtime_ms(&metadata));
    let mut scan = SessionInfoScan::default();
    if metadata.len() <= FULL_SCAN_MAX_BYTES {
        let reader =
            BufReader::with_capacity(LINE_READ_BUFFER_BYTES, (&mut file).take(metadata.len()));
        scan.read_lines(reader, signal)?;
    } else {
        scan_file_windows(&mut file, metadata.len(), &mut scan, signal)?;
    }
    let Some(header) = scan.header.take() else {
        return Ok(None);
    };
    let sample_digest = sample_digest(&mut file, metadata.len())?;
    if SessionFileSnapshot::from_file(&file)? != snapshot
        || SessionFileSnapshot::from_file(&File::open(file_path)?)? != snapshot
    {
        return Ok(None);
    }
    let info = scan.into_info(file_path, &header, stats_mtime);
    Ok(Some(SessionSelection {
        info,
        snapshot,
        sample_digest,
    }))
}

fn scan_file_windows(
    file: &mut File,
    file_len: u64,
    scan: &mut SessionInfoScan,
    signal: Option<&AbortScope>,
) -> Result<(), SessionManagerError> {
    let mut head = vec![0; HEAD_SCAN_BYTES];
    file.read_exact(&mut head)?;
    if let Some(end) = head.iter().rposition(is_line_separator) {
        scan.read_lines(&head[..=end], signal)?;
    }
    if scan.header.is_none() {
        return Ok(());
    }

    // 单字节回看可区分尾窗从新行开始和正好截在一条记录中间。
    file.seek(SeekFrom::Start(file_len - TAIL_SCAN_BYTES as u64 - 1))?;
    let mut tail = vec![0; TAIL_SCAN_BYTES + 1];
    file.read_exact(&mut tail)?;
    let Some(start) = tail.iter().position(is_line_separator) else {
        return Ok(());
    };
    scan.read_lines(&tail[start + 1..], signal)
}

#[derive(Default)]
struct SessionInfoScan {
    header: Option<serde_json::Map<String, JsonValue>>,
    message_count: usize,
    first_message: String,
    all_messages: Vec<String>,
    name: Option<String>,
    last_activity_time: Option<f64>,
}

impl SessionInfoScan {
    fn read_lines(
        &mut self,
        reader: impl BufRead,
        signal: Option<&AbortScope>,
    ) -> Result<(), SessionManagerError> {
        let mut reader = LineReader::new(reader);
        loop {
            if signal.is_some_and(AbortScope::is_aborted) {
                return Err(SessionManagerError::Io(io::Error::other("aborted")));
            }
            let Some(line) = reader.next_line()? else {
                break;
            };
            let text = String::from_utf8_lossy(&line);
            // 注意：这里用的是 serde_json（而不是文件加载路径的 `kiana_json::js_parse`）。
            // V8 能接受但 serde_json 拒绝的行（例如孤立代理项转义、超出 f64 范围的数字）会被
            // 当作畸形行跳过，只影响本函数的统计字段，不影响 `load_stored_entries_from_file`。
            let Ok(value) = serde_json::from_str::<JsonValue>(&text) else {
                continue;
            };
            // TS: `if (!entry) continue;`（null/false/0/"" 视为畸形行）。
            if !js_truthy(&value) {
                continue;
            }
            if self.header.is_none() {
                // TS 对数组/字符串等取 `.type`（undefined）→ 不是 header → 整个文件无效；
                // 非对象行不能被跳过继续找 header。
                match value {
                    JsonValue::Object(entry)
                        if entry.get("type").and_then(JsonValue::as_str) == Some("session") =>
                    {
                        self.header = Some(entry);
                    }
                    _ => break,
                }
                continue;
            }
            if let JsonValue::Object(entry) = value {
                self.read_entry(&entry)?;
            }
        }
        Ok(())
    }

    fn read_entry(
        &mut self,
        entry: &serde_json::Map<String, JsonValue>,
    ) -> Result<(), SessionManagerError> {
        if entry.get("type").and_then(JsonValue::as_str) == Some("session_info") {
            // TS: `entry.name?.trim() || undefined`；非字符串 name 会抛 TypeError，
            // 外层 catch 把整个会话视为不可读（返回 None）。
            self.name = match entry.get("name") {
                None | Some(JsonValue::Null) => None,
                Some(JsonValue::String(text)) => {
                    let trimmed = js_trim(text);
                    (!trimmed.is_empty()).then(|| trimmed.to_string())
                }
                Some(_) => {
                    return Err(SessionManagerError::Io(io::Error::other(
                        "entry.name.trim is not a function",
                    )));
                }
            };
        }
        if entry.get("type").and_then(JsonValue::as_str) != Some("message") {
            return Ok(());
        }
        // TS 也在此处先 +1：message 字段畸形不影响计数，后续才决定能否提取文本。
        self.message_count += 1;
        // TS `isMessageWithContent(entry.message)` 在 message 缺失/null 时抛 TypeError
        // （整个会话视为不可读）；其它非对象值按「没有 content」处理。
        if entry.get("message").is_none_or(JsonValue::is_null) {
            return Err(SessionManagerError::Io(io::Error::new(
                io::ErrorKind::InvalidData,
                "session message is missing or null",
            )));
        }
        if let Some(activity_time) = message_activity_time(entry) {
            self.last_activity_time =
                Some(self.last_activity_time.unwrap_or(0.0).max(activity_time));
        }
        let Some(message) = entry.get("message").and_then(JsonValue::as_object) else {
            return Ok(());
        };
        let Some(role) = message.get("role").and_then(JsonValue::as_str) else {
            return Ok(());
        };
        if role != "user" && role != "assistant" {
            return Ok(());
        }
        // TS 对 `content: null`/对象、数组里的 null 块都会抛 TypeError，整个会话不可读。
        let text_content = match extract_text_content(message) {
            Ok(Some(text_content)) => text_content,
            Ok(None) => return Ok(()),
            Err(()) => {
                return Err(SessionManagerError::Io(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "session message content is malformed",
                )));
            }
        };
        if text_content.is_empty() {
            return Ok(());
        }
        if self.first_message.is_empty() && role == "user" {
            self.first_message = text_content.clone();
        }
        self.all_messages.push(text_content);
        Ok(())
    }

    fn into_info(
        self,
        file_path: &str,
        header: &serde_json::Map<String, JsonValue>,
        stats_mtime: f64,
    ) -> SessionInfo {
        // 派生字段：cwd/父会话按原始类型读取；created 用 Date 构造器的强制转换；
        // modified 三级回退（最新消息时间 > header 时间 > 文件 mtime）。
        let cwd = header
            .get("cwd")
            .and_then(JsonValue::as_str)
            .unwrap_or_default()
            .to_string();
        let parent_session_path = match header.get("parentSession") {
            None | Some(JsonValue::Null) => None,
            Some(JsonValue::String(text)) => Some(text.clone()),
            // TS 原样返回；Rust 的 `Option<String>` 用 JS `String(value)` 承载非字符串值。
            Some(value) => Some(js_to_string(Some(value))),
        };
        let header_time = header
            .get("timestamp")
            .and_then(JsonValue::as_str)
            .map(js_date_time)
            .unwrap_or(f64::NAN);
        // TS `created: new Date(header.timestamp)`：`null` → 0、布尔 → 0/1、数字 → 毫秒、
        // 字符串 → Date.parse、缺省/对象 → Invalid Date（`NaN`）。
        let created = js_date_constructor_time(header.get("timestamp"));
        let modified = match self.last_activity_time {
            Some(last_activity_time) if last_activity_time > 0.0 => last_activity_time,
            _ if !header_time.is_nan() => header_time,
            _ => stats_mtime,
        };
        // TS 原样返回 `header.id`；Rust 的 `String` 用 JS `String(value)` 承载非字符串值
        // （缺省仍为空串）。
        let id = match header.get("id") {
            None => String::new(),
            Some(JsonValue::String(text)) => text.clone(),
            Some(value) => js_to_string(Some(value)),
        };
        SessionInfo {
            path: file_path.to_string(),
            id,
            cwd,
            name: self.name,
            parent_session_path,
            created,
            modified,
            message_count: self.message_count,
            first_message: if self.first_message.is_empty() {
                "(no messages)".to_string()
            } else {
                self.first_message
            },
            all_messages_text: self.all_messages.join(" "),
        }
    }
}

/// 按行读取（`readline` + `crlfDelay: Infinity` 语义：`\r\n`、`\n`、`\r` 都分行）。
///
/// 面向字节而不是 `str`：调用方随后自行 `from_utf8_lossy`，这样不必假定输入是合法 UTF-8。
/// 扫描后立即消费已检查的缓冲区，所以跨多个缓冲区的长行只扫描一次。
/// `\r` 后在下一次读取时跳过紧邻的 `\n`，包括分处两个缓冲区的 CRLF。
struct LineReader<R: BufRead> {
    reader: R,
    skip_lf: bool,
}

impl<R: BufRead> LineReader<R> {
    fn new(reader: R) -> Self {
        LineReader {
            reader,
            skip_lf: false,
        }
    }

    fn next_line(&mut self) -> io::Result<Option<Vec<u8>>> {
        if self.skip_lf {
            if self.reader.fill_buf()?.first() == Some(&b'\n') {
                self.reader.consume(1);
            }
            self.skip_lf = false;
        }
        let mut line = Vec::new();
        loop {
            let chunk = self.reader.fill_buf()?;
            if chunk.is_empty() {
                return Ok((!line.is_empty()).then_some(line));
            }
            if let Some(position) = chunk.iter().position(is_line_separator) {
                line.extend_from_slice(&chunk[..position]);
                self.skip_lf = chunk[position] == b'\r';
                self.reader.consume(position + 1);
                return Ok(Some(line));
            }
            line.extend_from_slice(chunk);
            let consumed = chunk.len();
            self.reader.consume(consumed);
        }
    }
}

fn is_line_separator(byte: &u8) -> bool {
    matches!(byte, b'\r' | b'\n')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn line_reader_consumes_long_lines_and_crlf_at_buffer_boundaries() {
        let long_line = "a".repeat(LINE_READ_BUFFER_BYTES * 12 - 1);
        let input = format!("{long_line}\r\n\rnext\nlast");
        let mut reader = LineReader::new(BufReader::with_capacity(
            LINE_READ_BUFFER_BYTES,
            input.as_bytes(),
        ));

        assert_eq!(reader.next_line().unwrap(), Some(long_line.into_bytes()));
        assert_eq!(reader.next_line().unwrap(), Some(Vec::new()));
        assert_eq!(reader.next_line().unwrap(), Some(b"next".to_vec()));
        assert_eq!(reader.next_line().unwrap(), Some(b"last".to_vec()));
        assert_eq!(reader.next_line().unwrap(), None);
    }
    #[cfg(windows)]
    #[test]
    fn snapshot_identifies_same_file_after_append() {
        use std::io::Write;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("session.jsonl");
        std::fs::write(&path, b"original").unwrap();
        let before = SessionFileSnapshot::from_file(&File::open(&path).unwrap()).unwrap();
        let mut file = std::fs::OpenOptions::new()
            .append(true)
            .open(&path)
            .unwrap();
        file.write_all(b" appended").unwrap();
        let after = SessionFileSnapshot::from_file(&file).unwrap();
        assert!(before.same_file_as(&after));
        assert_ne!(before.len(), after.len());
    }

    #[cfg(windows)]
    #[test]
    fn snapshot_rejects_replacement_while_original_open() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("session.jsonl");
        std::fs::write(&path, b"original").unwrap();
        let original = File::open(&path).unwrap();
        let before = SessionFileSnapshot::from_file(&original).unwrap();
        std::fs::rename(&path, dir.path().join("old.jsonl")).unwrap();
        std::fs::write(&path, b"replacement").unwrap();
        let after = SessionFileSnapshot::from_file(&File::open(&path).unwrap()).unwrap();
        assert!(!before.same_file_as(&after));
    }
}
