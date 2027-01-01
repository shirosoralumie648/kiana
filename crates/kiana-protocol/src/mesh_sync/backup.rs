//! Public, opaque metadata for the append-only backup API. Clients authenticate
//! the same fields as associated data. Only a device with the recovery key
//! can turn an object or a stream identifier back into personal information.
use serde::{Deserialize, Serialize};

/// 备份对象的固定前缀，用于在读取时快速确认对象格式。
pub const MAGIC: &[u8; 4] = b"KBA1";
/// 每个加密块使用的 nonce 字节数（12 字节，ChaCha20-Poly1305）。
pub const NONCE_SIZE: usize = 12;
/// 一个备份对象的固定开销字节数：MAGIC + nonce + 认证标签。
pub const OVERHEAD: usize = MAGIC.len() + NONCE_SIZE + 16;
/// 单个备份分块的最大明文字节数；写入时超过要拆分。
pub const MAX_CHUNK: usize = 256 * 1024;
/// 一条备份流允许的最大总字节数；超过的流不接受。
pub const MAX_STREAM: u64 = 128 * 1024 * 1024;
/// 64 个 '0' 组成的全零占位符，表示没有前一个分块或未设置。
pub const ZERO: &str = "0000000000000000000000000000000000000000000000000000000000000000";
/// 备份分块携带的 5 个 HTTP 头名，顺序与 `Part::values` 一致。
pub const HEADERS: [&str; 5] = [
    "x-kiana-vault",
    "x-kiana-project",
    "x-kiana-previous",
    "x-kiana-tag",
    "x-kiana-final",
];

/// 判断一个标识符是否为 64 位小写十六进制：这是加密后的不透明值，不能反推出明文。
pub fn opaque(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// 一次备份流最新的头部元数据；`committed` 之前的连续分块才能拼成完整快照。
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Head {
    /// 所属 vault 的不透明标识。
    pub vault: String,
    /// 所属备份流的不透明标识。
    pub stream: String,
    /// 所属项目的不透明标识。
    pub project: String,
    /// 最新分块的密钥化承诺，用于验证已写入的明文。
    pub tag: String,
    /// 这条流已写入的分块总数。
    pub parts: u32,
    /// Number of contiguous parts up to the most recent complete snapshot.
    pub committed: u32,
    /// 明文总字节数，受 `MAX_STREAM` 限制。
    pub length: u64,
    /// 最近一次更新的 Unix 毫秒时间戳。
    pub updated_at: u64,
}

impl Head {
    /// 检查头部字段是否满足不变量：四个标识都是不透明 token，分块数大于 0，已提交分块不超过分块总数，分块数不超过明文字节数且明文字节数不超过 `MAX_STREAM`。
    pub fn valid(&self) -> bool {
        [self.vault.as_str(), &self.project, &self.stream, &self.tag]
            .into_iter()
            .all(opaque)
            && self.parts > 0
            && self.committed <= self.parts
            && u64::from(self.parts) <= self.length
            && self.length <= MAX_STREAM
    }
}

/// 一页备份流头部列表；`more` 为真时还有下一页。
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Listing {
    /// 本页返回的头部记录。
    pub items: Vec<Head>,
    /// 是否还有更多记录可继续拉取。
    pub more: bool,
}

/// The tag is a keyed commitment to the plaintext up to the end of this part.
/// It lets a client recover after losing the response to a successful write.
#[derive(Clone, Debug)]
pub struct Part {
    /// 所属 vault 的不透明标识。
    pub vault: String,
    /// 所属项目的不透明标识。
    pub project: String,
    /// 所属备份流的不透明标识。
    pub stream: String,
    /// 分块在流中的序号，从 0 开始。
    pub index: u32,
    /// 前一分块的 `tag`；第一块用 `ZERO` 占位。
    pub previous: String,
    /// 本分块对截至末尾明文的密钥化承诺，用于断点恢复。
    pub tag: String,
    /// 这个分块是否标记为完整快照的边界。
    pub complete: bool,
}
impl Part {
    /// 返回参与认证数据与承诺计算的 5 个字段：vault、project、previous、tag 和 complete（`"1"`/`"0"`）。
    pub fn values(&self) -> [&str; 5] {
        [
            &self.vault,
            &self.project,
            &self.previous,
            &self.tag,
            if self.complete { "1" } else { "0" },
        ]
    }
    /// 检查分块字段是否满足不变量：stream 与 vault、project、previous、tag 都是不透明 token，tag 不是 `ZERO`，只有第 0 块用 `ZERO` 占位 previous，index 小于 `MAX_STREAM`。
    pub fn valid(&self) -> bool {
        opaque(&self.stream)
            && self.values()[..4].iter().all(|s| opaque(s))
            && self.tag != ZERO
            && (self.index == 0) == (self.previous == ZERO)
            && u64::from(self.index) < MAX_STREAM
    }
    /// 按 `HEADERS` 顺序从响应头读取分块头并校验；任一字段缺失、complete 不是 `"1"`/`"0"` 或 `valid()` 不通过时返回 `None`。
    pub fn from_headers(
        stream: &str,
        index: u32,
        read: impl Fn(&str) -> Option<String>,
    ) -> Option<Self> {
        let [vault, project, previous, tag, complete] = HEADERS.map(read);
        let part = Self {
            vault: vault?,
            project: project?,
            stream: stream.to_owned(),
            index,
            previous: previous?,
            tag: tag?,
            complete: match complete?.as_str() {
                "1" => true,
                "0" => false,
                _ => return None,
            },
        };
        part.valid().then_some(part)
    }
    /// 返回分块在备份 API 中的路径 `/api/backups/{stream}/{index}`。
    pub fn path(&self) -> String {
        format!("/api/backups/{}/{}", self.stream, self.index)
    }
    /// 返回 AEAD 附加认证数据 `KBA1/{stream}/{index}/{vault}/{project}/{previous}/{tag}/{complete}`；除十进制 index 外各字段长度固定，可以无歧义拼接。
    pub fn aad(&self) -> Vec<u8> {
        // All values except the decimal index have fixed lengths.
        format!(
            "KBA1/{}/{}/{}",
            self.stream,
            self.index,
            self.values().join("/")
        )
        .into_bytes()
    }
}

/// 检查对象长度与前缀是否落在允许的备份对象范围内。
pub fn valid_object(data: &[u8]) -> bool {
    data.starts_with(MAGIC) && data.len() > OVERHEAD && data.len() <= MAX_CHUNK + OVERHEAD
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn part_addresses_and_commit_boundaries_are_authenticated() {
        let name = "e".repeat(64);
        let p = Part {
            stream: name.clone(),
            index: 0,
            vault: name.clone(),
            project: name.clone(),
            previous: ZERO.into(),
            tag: name,
            complete: false,
        };
        assert!(p.valid());
        let values = p.values();
        let read = |key: &str| {
            HEADERS
                .iter()
                .position(|h| *h == key)
                .map(|idx| values[idx].to_string())
        };
        let mut restored = Part::from_headers(&p.stream, 0, read)
            .expect("part zero must be recoverable from its own backup headers");
        assert_eq!(p.aad(), restored.aad());
        restored.complete = true;
        assert_ne!(p.aad(), restored.aad());
        assert!(Part::from_headers(&p.stream, 1, read).is_none());
        assert!(Part::from_headers("../session", 0, read).is_none());
    }
}
