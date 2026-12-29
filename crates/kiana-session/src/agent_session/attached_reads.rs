//! 记下 `@` 引用附上的文件内容，让紧接着的编辑不用再读一遍。

use super::*;
use std::io::Read;
use std::path::{Component, Path, PathBuf};

const FILE_OPEN: &str = "<file name=\"";
const FILE_CLOSE: &str = "\n</file>";
const REF_CLOSE: &str = "\n--- 引用结束 ---";
const TEXT_BYTES: usize = 256 * 1024;

impl Core {
    /// 扫描 prompt 里附上的 `<file name="...">` 块和行号引用块，内容与磁盘一致的记为已读。
    pub(crate) async fn note_attached_reads(&self, text: String) -> String {
        // 远端工作区的文件不在本机，本地附件不能当作远端文件的已读凭据。
        if self.remote_tools.is_some() {
            return text;
        }
        let root = Path::new(&self.cwd).to_path_buf();
        let scope = self.read_state.session_scope(&self.session_id());
        let fallback = text.clone();
        tokio::task::spawn_blocking(move || note_attached(&scope, &root, text))
            .await
            .unwrap_or(fallback)
    }
}

fn note_attached(scope: &kiana_tools::read::ReadScope, root: &Path, text: String) -> String {
    let Ok(root) = root.canonicalize() else {
        return text;
    };
    if root.as_os_str().is_empty() {
        return text;
    }
    let mut cursor = 0;
    while cursor < text.len() {
        let file = text[cursor..].find(FILE_OPEN).map(|i| cursor + i);
        let line = text[cursor..].find("\n--- ").map(|i| cursor + i + 1);
        let (at, is_file) = match (file, line) {
            (None, None) => break,
            (Some(at), None) => (at, true),
            (None, Some(at)) => (at, false),
            (Some(a), Some(b)) => {
                if a <= b {
                    (a, true)
                } else {
                    (b, false)
                }
            }
        };
        let next = if is_file {
            parse_file_block(scope, &root, &text, at)
        } else {
            parse_reference_block(scope, &root, &text, at)
        };
        cursor = next.unwrap_or(at + 1);
    }
    text
}

fn parse_file_block(
    scope: &kiana_tools::read::ReadScope,
    root: &Path,
    text: &str,
    at: usize,
) -> Option<usize> {
    let name_start = at + FILE_OPEN.len();
    let name_end = name_start + text.get(name_start..)?.find('"')?;
    let gt = text.get(name_end..)?.find('>')?;
    let header = text.get(name_end + 1..name_end + gt)?;
    let name = text.get(name_start..name_end)?;
    let mut body_start = name_end + gt + 1;
    if text.as_bytes().get(body_start) != Some(&b'\n') {
        return None;
    }
    body_start += 1;
    let path = resolve_block_path(root, name)?;
    if let Some(bytes) = attr(header, "content-bytes") {
        let body_end = body_start.checked_add(usize::try_from(bytes).ok()?)?;
        let body = text.get(body_start..body_end)?;
        if !text.get(body_end..)?.starts_with(FILE_CLOSE) {
            return None;
        }
        return record_block(scope, &path, header, body).then(|| body_end + FILE_CLOSE.len());
    }
    // 老格式（@file / file_processor）没有长度前缀：逐个候选结尾找内容匹配的那一个。
    let mut search = body_start;
    loop {
        let body_end = search + text.get(search..)?.find(FILE_CLOSE)?;
        let body = text.get(body_start..body_end)?;
        if record_block(scope, &path, header, body) {
            return Some(body_end + FILE_CLOSE.len());
        }
        search = body_end + 1;
    }
}

fn resolve_block_path(root: &Path, name: &str) -> Option<PathBuf> {
    let path = Path::new(name);
    if !path.is_absolute() || path.components().any(|c| matches!(c, Component::ParentDir)) {
        return None;
    }
    let canonical = path.canonicalize().ok()?;
    if !canonical.starts_with(root) || !canonical.is_file() {
        return None;
    }
    Some(canonical)
}

fn record_block(
    scope: &kiana_tools::read::ReadScope,
    path: &Path,
    header: &str,
    body: &str,
) -> bool {
    if let Some(total_lines) = attr(header, "total-lines") {
        record_large(scope, path, total_lines, body)
    } else {
        record_small(scope, path, body)
    }
}

fn record_small(scope: &kiana_tools::read::ReadScope, path: &Path, body: &str) -> bool {
    let Some(mut file) = open_regular(path) else {
        return false;
    };
    let Ok(before) = file.metadata() else {
        return false;
    };
    let mut bytes = Vec::new();
    if file
        .by_ref()
        .take(body.len() as u64 + 4)
        .read_to_end(&mut bytes)
        .is_err()
    {
        return false;
    }
    let Ok(after) = file.metadata() else {
        return false;
    };
    if !same_file_state(&before, &after)
        || kiana_core::text::strip_bom(&String::from_utf8_lossy(&bytes)) != body
    {
        return false;
    }
    let line_count = bytes.iter().filter(|b| **b == b'\n').count() as u64 + 1;
    let Some(record) = scope.record_read(
        path,
        &bytes,
        vec![kiana_tools::read::LineRange::new(1, line_count)],
        true,
    ) else {
        return false;
    };
    if !record_matches_file(&record, &after) {
        scope.invalidate(path);
        return false;
    }
    true
}

fn record_large(
    scope: &kiana_tools::read::ReadScope,
    path: &Path,
    total_lines: u64,
    body: &str,
) -> bool {
    let Some(mut file) = open_regular(path) else {
        return false;
    };
    let Ok(before) = file.metadata() else {
        return false;
    };
    let mut prefix = Vec::new();
    if file
        .by_ref()
        .take(TEXT_BYTES as u64 + 1)
        .read_to_end(&mut prefix)
        .is_err()
    {
        return false;
    }
    let Some((hash, line_count)) = digest_of_open_file(&mut file, &prefix) else {
        return false;
    };
    let Ok(after) = file.metadata() else {
        return false;
    };
    if !same_file_state(&before, &after) || line_count != total_lines {
        return false;
    }
    if body.is_empty() {
        return false;
    }
    let shown = body.split('\n').count();
    if normalized_head(&prefix, shown) != body {
        return false;
    }
    let complete = if shown_lines_are_complete(&prefix, shown) {
        shown
    } else {
        shown.saturating_sub(1)
    };
    if complete == 0 {
        return false;
    }
    let Some(record) = scope.record_read_digest(
        path,
        hash,
        line_count,
        vec![kiana_tools::read::LineRange::new(1, complete as u64)],
    ) else {
        return false;
    };
    if !record_matches_file(&record, &after) {
        scope.invalidate(path);
        return false;
    }
    true
}

fn shown_lines_are_complete(prefix: &[u8], shown: usize) -> bool {
    let text = kiana_core::text::strip_bom(&String::from_utf8_lossy(prefix));
    let lines = text.lines().count();
    if lines > shown {
        return true;
    }
    if lines < shown {
        return false;
    }
    prefix.len() <= TEXT_BYTES || text.ends_with('\n')
}

fn normalized_head(prefix: &[u8], shown: usize) -> String {
    let head = if prefix.len() > TEXT_BYTES {
        let cut = prefix[..TEXT_BYTES]
            .iter()
            .rposition(|byte| *byte == b'\n')
            .map_or(TEXT_BYTES, |index| index + 1);
        &prefix[..cut]
    } else {
        prefix
    };
    let text = kiana_core::text::strip_bom(&String::from_utf8_lossy(head));
    let lines: Vec<&str> = text.lines().take(shown).collect();
    lines.join("\n")
}

fn parse_reference_block(
    scope: &kiana_tools::read::ReadScope,
    root: &Path,
    text: &str,
    at: usize,
) -> Option<usize> {
    let rest = text.get(at..)?.strip_prefix("--- ")?;
    let token_end = rest.find(" ---\n")?;
    let token = rest.get(..token_end)?;
    let body_start = at + "--- ".len() + token_end + " ---\n".len();
    let body_end = body_start + text.get(body_start..)?.find(REF_CLOSE)?;
    let slice = text.get(body_start..body_end)?;
    if let Some((relative, start, end)) = parse_reference_token(token) {
        record_reference(scope, root, &relative, start, end, slice);
    }
    Some(body_end + REF_CLOSE.len())
}

fn parse_reference_token(token: &str) -> Option<(String, u64, u64)> {
    let token = token
        .strip_prefix('"')
        .and_then(|inner| inner.strip_suffix('"'))
        .unwrap_or(token);
    let token = token.strip_prefix('@')?;
    let (relative, range) = token.rsplit_once(':')?;
    let (start, end) = range.split_once('-')?;
    let start: u64 = start.parse().ok()?;
    let end: u64 = end.parse().ok()?;
    if start == 0 || end < start {
        return None;
    }
    Some((relative.to_owned(), start, end))
}

fn record_reference(
    scope: &kiana_tools::read::ReadScope,
    root: &Path,
    relative: &str,
    start: u64,
    end: u64,
    slice: &str,
) {
    if !safe_relative(relative) {
        return;
    }
    let Ok(path) = root.join(relative).canonicalize() else {
        return;
    };
    if !path.starts_with(root) || !path.is_file() {
        return;
    }
    let Some(mut file) = open_regular(&path) else {
        return;
    };
    let Ok(before) = file.metadata() else {
        return;
    };
    let mut prefix = Vec::new();
    if file
        .by_ref()
        .take(TEXT_BYTES as u64 + 1)
        .read_to_end(&mut prefix)
        .is_err()
    {
        return;
    }
    let head = if prefix.len() > TEXT_BYTES {
        let cut = prefix[..TEXT_BYTES]
            .iter()
            .rposition(|byte| *byte == b'\n')
            .map_or(TEXT_BYTES, |index| index + 1);
        &prefix[..cut]
    } else {
        &prefix[..]
    };
    let text = String::from_utf8_lossy(head);
    let lines: Vec<&str> = text.lines().collect();
    let (Ok(first), Ok(last)) = (usize::try_from(start), usize::try_from(end)) else {
        return;
    };
    let Some(selected) = lines.get(first - 1..last) else {
        return;
    };
    if selected.join("\n") != slice {
        return;
    }
    let Some((hash, line_count)) = digest_of_open_file(&mut file, &prefix) else {
        return;
    };
    let Ok(after) = file.metadata() else {
        return;
    };
    if !same_file_state(&before, &after) || end > line_count {
        return;
    }
    let Some(record) = scope.record_read_digest(
        &path,
        hash,
        line_count,
        vec![kiana_tools::read::LineRange::new(start, end)],
    ) else {
        kiana_core::tracing::debug!("行号引用块未能记为已读：{}", path.display());
        return;
    };
    if !record_matches_file(&record, &after) {
        scope.invalidate(&path);
        kiana_core::tracing::debug!("行号引用块未能记为已读：{}", path.display());
    }
}

fn safe_relative(relative: &str) -> bool {
    !(relative.is_empty()
        || relative.starts_with(['~', '/'])
        || relative.contains(['\\', '"', ':'])
        || relative.chars().any(char::is_control)
        || relative.split('/').any(|part| {
            matches!(
                part,
                "" | "."
                    | ".."
                    | ".git"
                    | ".kiana"
                    | "node_modules"
                    | "target"
                    | ".venv"
                    | "__pycache__"
            )
        })
        || !Path::new(relative)
            .components()
            .all(|c| matches!(c, Component::Normal(_))))
}

fn open_regular(path: &Path) -> Option<std::fs::File> {
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC);
    }
    let file = options.open(path).ok()?;
    if !file.metadata().ok()?.is_file() {
        return None;
    }
    Some(file)
}

fn same_file_state(before: &std::fs::Metadata, after: &std::fs::Metadata) -> bool {
    if before.len() != after.len() || before.modified().ok() != after.modified().ok() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if before.dev() != after.dev() || before.ino() != after.ino() {
            return false;
        }
    }
    true
}

fn record_matches_file(
    record: &kiana_tools::read::ReadRecord,
    metadata: &std::fs::Metadata,
) -> bool {
    if record.size != metadata.len() || record.mtime != metadata.modified().ok() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if record.dev != metadata.dev() || record.ino != metadata.ino() {
            return false;
        }
    }
    true
}

const FNV_OFFSET_BASIS: u64 = 0xcbf2_9ce4_8422_2325;
const FNV_PRIME: u64 = 0x0000_0100_0000_01b3;

fn fold_digest(hash: &mut u64, line_count: &mut u64, bytes: &[u8]) {
    for byte in bytes {
        *hash ^= u64::from(*byte);
        *hash = hash.wrapping_mul(FNV_PRIME);
        if *byte == b'\n' {
            *line_count += 1;
        }
    }
}

/// 在同一个已打开的句柄上接着把剩下的字节读完，算出与 `fingerprint_file_digest`
/// 相同的 FNV-1a 指纹和行数。
fn digest_of_open_file(file: &mut std::fs::File, prefix: &[u8]) -> Option<(u64, u64)> {
    let mut hash = FNV_OFFSET_BASIS;
    let mut line_count = 1u64;
    fold_digest(&mut hash, &mut line_count, prefix);
    let mut buffer = [0u8; 64 * 1024];
    loop {
        let read = file.read(&mut buffer).ok()?;
        if read == 0 {
            break;
        }
        fold_digest(&mut hash, &mut line_count, &buffer[..read]);
    }
    Some((hash, line_count))
}

fn attr(header: &str, name: &str) -> Option<u64> {
    let prefix = format!("{name}=\"");
    header.split_whitespace().find_map(|part| {
        let value = part.strip_prefix(&prefix)?.strip_suffix('"')?;
        value.parse().ok()
    })
}

#[cfg(test)]
mod tests;
