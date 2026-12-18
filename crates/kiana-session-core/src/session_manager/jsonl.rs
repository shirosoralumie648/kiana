//! Parses session entries from JSONL and decodes UTF-8 across read boundaries.

use std::io::{BufReader, Read};
use std::path::Path;

use kiana_ai::types::JsonValue;

use super::entry::{file_entry_from_object, file_entry_from_value};
use super::stored_entry::StoredFileEntry;
use super::{FileEntry, SESSION_READ_BUFFER_SIZE, SessionManagerError, js_trim, js_truthy};

// ---------------------------------------------------------------------------
// 解析
// ---------------------------------------------------------------------------

/// `content.trim().split("\n")`，逐行跳过空行与 JSON 解析失败行。
///
/// TS 不校验行内容：解析成功的任何值（含 `null`/数组/字符串）都会进入结果。
///
/// 与 [`load_entries_from_file`] 的差别：这里不读文件、不要求首条是 header、不修复末尾
/// 换行，也不做任何迁移；适合处理内存中的 JSONL 文本与测试 fixture。
///
/// TS: `session-manager.ts#parseSessionEntries`
pub fn parse_session_entries(content: &str) -> Vec<FileEntry> {
    let mut entries = Vec::new();
    for line in js_trim(content).split('\n') {
        if js_trim(line).is_empty() {
            continue;
        }
        if let Some(value) = parse_session_entry_value(line) {
            entries.push(file_entry_from_value(value));
        }
    }
    entries
}

/// `parseSessionEntryLine(line)`：空行/解析失败返回 `None`；成功时返回解析值（TS 不校验
/// 它是否是对象）。
///
/// 必须用 [`kiana_json::js_parse::parse`]（`JSON.parse` 的等价实现）而不是
/// `serde_json::from_str`：后者会拒绝 V8 接受的孤立代理项转义与超出 f64 范围的数字，
/// 从而把整行当作畸形行丢弃（ARCHITECTURE §8 决定 31/32）。
pub(super) fn parse_session_entry_value(line: &str) -> Option<JsonValue> {
    if js_trim(line).is_empty() {
        return None;
    }
    kiana_json::js_parse::parse(line).ok()
}

/// 增量 UTF-8 解码器（`StringDecoder("utf8")` 的等价物）。
///
/// 保留末尾不完整的多字节序列；其余部分按 WHATWG 规则解码（无效序列替换为 U+FFFD）。
#[derive(Default)]
pub(super) struct Utf8StreamDecoder {
    carry: Vec<u8>,
}

impl Utf8StreamDecoder {
    /// `decoder.write(chunk)`。
    pub(super) fn write(&mut self, chunk: &[u8]) -> String {
        let mut bytes = std::mem::take(&mut self.carry);
        bytes.extend_from_slice(chunk);
        let split = incomplete_utf8_suffix_len(&bytes);
        let (complete, tail) = bytes.split_at(bytes.len() - split);
        let text = String::from_utf8_lossy(complete).into_owned();
        self.carry = tail.to_vec();
        text
    }

    /// `decoder.end()`。
    pub(super) fn end(&mut self) -> String {
        let bytes = std::mem::take(&mut self.carry);
        String::from_utf8_lossy(&bytes).into_owned()
    }
}

/// 末尾不完整 UTF-8 序列的字节数（0..=3）。
pub(super) fn incomplete_utf8_suffix_len(bytes: &[u8]) -> usize {
    let len = bytes.len();
    let max = len.min(3);
    for back in 1..=max {
        let byte = bytes[len - back];
        if byte & 0b1100_0000 == 0b1000_0000 {
            // 续字节：继续向前找起始字节。
            continue;
        }
        let needed = if byte & 0b1000_0000 == 0 {
            1
        } else if byte & 0b1110_0000 == 0b1100_0000 {
            2
        } else if byte & 0b1111_0000 == 0b1110_0000 {
            3
        } else if byte & 0b1111_1000 == 0b1111_0000 {
            4
        } else {
            // 无效起始字节：不是「不完整」，交给 lossy 解码。
            return 0;
        };
        if needed > back {
            return back;
        }
        return 0;
    }
    0
}

/// 读取整个文件并按行解析（流式；1 MiB 块 + 增量解码）。
///
/// 与 [`parse_session_entries`] 的差别：校验首个条目是合法 header。
///
/// 返回值：文件不存在返回空 `Vec`（不报错）；首个**成功解析且为真值**的条目不是合法
/// header 时同样返回空 `Vec`，并把该文件视为“不是会话文件”。前导的空行/畸形行会被跳过，
/// 因此 header 不必出现在第一行（测试 `reads cwd from a session with leading malformed
/// lines` 锁定该行为）。真实 IO 失败（打开/读取）返回 [`SessionManagerError::Io`]。
///
/// **不修改文件**。TS 会在读取时给缺少末尾换行的文件补 `\n`；本实现把该修复推迟到
/// 持 writer lease 的 append 路径（写前检查末字节），避免读路径在无锁情况下写文件。
/// 行为差异见 `docs/wiki/reference/implementation/ARCHITECTURE-ADR.md` ADR-002。
///
/// TS: `session-manager.ts#loadEntriesFromFile`
pub fn load_entries_from_file(file_path: &str) -> Result<Vec<FileEntry>, SessionManagerError> {
    Ok(load_stored_entries_from_file(file_path)?
        .into_iter()
        .map(|stored| stored.entry)
        .collect())
}

/// [`load_entries_from_file`] 的实现，额外保留原始 JSON 对象。
pub(super) fn load_stored_entries_from_file(
    file_path: &str,
) -> Result<Vec<StoredFileEntry>, SessionManagerError> {
    let resolved = kiana_core::paths::normalize_path(file_path, &Default::default());
    // 文件不存在不是错误：会话发现与 `open` 都依赖“空结果=不可用”的约定。
    if !Path::new(&resolved).exists() {
        return Ok(Vec::new());
    }

    // 分块读取 + 增量 UTF-8 解码：`decoder` 会暂存跨块的不完整多字节序列。
    // `pending` 只保存“尚未遇到换行”的当前行片段（不是整个文件），因此不会构造一个与
    // 文件同大的字符串（测试 `opens_session_files_larger_than_nodes_max_string_length`
    // 依赖这一点；解析后的条目仍会累积在 `entries` 里）。
    let mut entries: Vec<StoredFileEntry> = Vec::new();
    let mut pending = String::new();
    let file = std::fs::File::open(&resolved)?;
    let mut reader = BufReader::with_capacity(SESSION_READ_BUFFER_SIZE, file);
    let mut decoder = Utf8StreamDecoder::default();
    let mut buffer = vec![0u8; SESSION_READ_BUFFER_SIZE];

    loop {
        let bytes_read = reader.read(&mut buffer)?;
        if bytes_read == 0 {
            break;
        }
        pending.push_str(&decoder.write(&buffer[..bytes_read]));
        let mut line_start = 0usize;
        while let Some(offset) = pending[line_start..].find('\n') {
            let newline_index = line_start + offset;
            if let Some(value) = parse_session_entry_value(&pending[line_start..newline_index]) {
                // TS: `if (entry) entries.push(entry)`（假值行被跳过）。
                // 注意这里与 `parse_session_entries` 不同：文件加载路径会丢弃
                // `null`/`false`/`0`/`""` 这类解析成功但为假值的行。
                if js_truthy(&value) {
                    entries.push(stored_entry_from_value(value));
                }
            }
            line_start = newline_index + 1;
        }
        // 保留最后一个换行之后的内容，作为下一块的起始片段。
        pending = pending[line_start..].to_string();
    }

    // 文件末尾没有换行时，`pending` 是最后一条记录；有换行时它是空串。
    pending.push_str(&decoder.end());
    if let Some(value) = parse_session_entry_value(&pending)
        && js_truthy(&value)
    {
        entries.push(stored_entry_from_value(value));
    }

    // 先校验 header，再修复文件（首个条目必须是 `{type:"session", id: string}`）。
    // 非空但无 header 的文件原样返回空，避免把用户文件截断成空会话。
    if entries.is_empty() || !matches!(&entries[0].entry, FileEntry::Header(_)) {
        return Ok(Vec::new());
    }

    // 末尾无换行由持锁的 append 路径修复；读取路径不写文件。
    Ok(entries)
}

/// 解析值 → 带原始对象的条目。
fn stored_entry_from_value(value: JsonValue) -> StoredFileEntry {
    match value {
        JsonValue::Object(map) => {
            let object = kiana_ai::utils::json_parse::json_object_from_map(map);
            let entry = file_entry_from_object(object.clone());
            StoredFileEntry {
                entry,
                raw: Some(object),
            }
        }
        other => StoredFileEntry {
            entry: FileEntry::Raw(other),
            raw: None,
        },
    }
}
