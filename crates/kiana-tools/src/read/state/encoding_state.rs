//! 读取时识别出的编码及其在读取状态中的保存与查询。

use super::recording::DigestMeta;
use super::*;
use crate::encoding;
use crate::read::digest::count_lines;

impl ReadScope {
    pub(in crate::read) fn store_detected(
        &self,
        absolute_path: &Path,
        contents: &[u8],
        ranges: Vec<LineRange>,
        text: bool,
        selection: Option<ReadSelection>,
        encoding: Option<DetectedEncoding>,
    ) -> Option<(ReadRecord, bool)> {
        let content_hash = fingerprint_bytes(contents);
        let (line_count, baseline, encoding, excerpt_safe) = if text {
            let detected = encoding.or_else(|| encoding::detect(contents, None).ok());
            match detected.and_then(|detected| {
                encoding::decode_with(contents, detected)
                    .ok()
                    .map(|decoded| (detected, decoded))
            }) {
                Some((detected, decoded)) => (
                    decoded_line_count(decoded.as_bytes()),
                    Some(crate::edit_diff::normalize_to_lf(&decoded)),
                    Some(detected),
                    !decoded.contains('\r'),
                ),
                None => (
                    count_lines(contents),
                    Some(normalized_text_baseline(contents)),
                    detected,
                    false,
                ),
            }
        } else {
            (0, None, None, false)
        };
        let meta = DigestMeta {
            selection,
            baseline,
            encoding,
            excerpt_safe,
        };
        self.store_digest_with_baseline(absolute_path, content_hash, line_count, ranges, text, meta)
    }

    /// 上次成功读取该路径时识别出的编码（供 edit/write 按原编码写回）。
    pub(crate) fn stored_encoding(&self, absolute_path: &Path) -> Option<DetectedEncoding> {
        if self.remote {
            return self
                .lock_state()
                .remote
                .get(absolute_path)
                .and_then(|entry| entry.encoding);
        }
        let real_path = kiana_sandbox::resolve_real_path(absolute_path)
            .unwrap_or_else(|_| absolute_path.to_path_buf());
        let map = self.lock_state();
        if let Some(identity) = map.by_path.get(&real_path)
            && let Some(entry) = map.by_identity.get(identity)
        {
            return entry.encoding;
        }
        map.by_identity
            .values()
            .find(|entry| entry.record.real_path == real_path)
            .and_then(|entry| entry.encoding)
    }
}

/// 按 `\n` 计行（与 read 工具 `split('\n')` 的行数一致：空文件为 1 行）。
pub(super) fn decoded_line_count(contents: &[u8]) -> u64 {
    match encoding::decode(contents, None) {
        Ok((decoded, _)) => decoded.bytes().filter(|byte| *byte == b'\n').count() as u64 + 1,
        Err(_) => count_lines(contents),
    }
}

/// 把原始文本字节规范成 edit 使用的基线（去 BOM、统一 LF）。
fn normalized_text_baseline(contents: &[u8]) -> String {
    match encoding::decode(contents, None) {
        Ok((decoded, _)) => crate::edit_diff::normalize_to_lf(&decoded),
        Err(_) => {
            let decoded = crate::edit_diff::decode_utf8(contents);
            let split = kiana_core::text::split_bom(&decoded);
            crate::edit_diff::normalize_to_lf(&split.text)
        }
    }
}
