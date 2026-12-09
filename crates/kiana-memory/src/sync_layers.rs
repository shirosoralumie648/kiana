//! 跨设备记忆的共享边界、出站筛选和单条记录合并。

use std::collections::BTreeSet;
use std::sync::LazyLock;

use kiana_json::js_object::stringify;
pub use kiana_protocol::mesh_sync::policy::MemoryLayer;
use regex::Regex;
use serde::{Deserialize, Serialize};

use crate::{content_digest, redact_secrets};

mod capability_card;
mod ephemeral;

pub use capability_card::{
    ENV_CAPABILITY_CARD_TTL, ENV_CAPABILITY_CARD_VERSION, EnvCapabilityCard, EnvCapabilityInput,
    RepoCapability, RepoCapabilityInput,
};
pub(crate) use capability_card::{has_sensitive_text, is_repo_fingerprint};
pub use ephemeral::{EphemeralMemory, EphemeralMemoryHit};

/// 仅用户全局层和指定项目具有可配置的出站权限，默认均关闭。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MemorySharingPolicy {
    pub allow_user_global_sync: bool,
    pub allowed_project_ids: BTreeSet<String>,
}

impl MemorySharingPolicy {
    /// 以项目标识的原始值精确匹配白名单。
    pub fn can_sync_outbound(&self, layer: MemoryLayer, project_id: Option<&str>) -> bool {
        if !is_shareable_scope(layer, project_id) {
            return false;
        }
        match project_id {
            Some(id) => self.allowed_project_ids.contains(id),
            None => self.allow_user_global_sync,
        }
    }

    /// 设备本地层的只读出站权限。
    pub fn allow_device_local_sync(&self) -> bool {
        self.can_sync_outbound(MemoryLayer::DeviceLocal, None)
    }

    /// 临时会话层始终留在内存中。
    pub const fn can_persist_local(layer: MemoryLayer) -> bool {
        !matches!(layer, MemoryLayer::EphemeralSession)
    }
}

fn is_shareable_scope(layer: MemoryLayer, project_id: Option<&str>) -> bool {
    match (layer, project_id) {
        (MemoryLayer::UserGlobal, None) => true,
        (MemoryLayer::ProjectShared, Some(id)) => is_repo_fingerprint(id),
        _ => false,
    }
}

/// 单条记录的修订快照。墓碑沿用已获准共享记录的内容指纹，载荷必须为空。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemorySyncEnvelope {
    pub entry_id: String,
    pub layer: MemoryLayer,
    pub project_id: Option<String>,
    pub device_id: String,
    #[serde(with = "wire_u64")]
    pub revision: u64,
    #[serde(with = "wire_u64")]
    pub updated_at_ms: u64,
    pub content_sha256: String,
    pub tombstone: bool,
    pub payload: Option<String>,
}

impl MemorySyncEnvelope {
    /// 以规范 JSON 导出。超出 JavaScript 安全范围的整数用十进制字符串保留精度。
    /// 待发送的记录先经 [`build_outbound_batch`] 检查出站权限。
    pub fn to_json(&self) -> String {
        let value = serde_json::to_value(self).expect("memory sync fields are JSON values");
        stringify(&value)
    }

    fn is_shareable(&self) -> bool {
        let project_id = self.project_id.as_deref();
        self.revision != 0
            && !self.entry_id.trim().is_empty()
            && is_shareable_scope(self.layer, project_id)
            && is_portable_sync_text(&self.entry_id)
            && project_id.is_none_or(is_portable_sync_text)
            && self.has_valid_content()
    }

    fn has_valid_content(&self) -> bool {
        match (self.tombstone, self.payload.as_deref()) {
            (true, None) => {
                self.content_sha256.len() == 64
                    && self
                        .content_sha256
                        .bytes()
                        .all(|byte| byte.is_ascii_digit() || matches!(byte, b'a'..=b'f'))
            }
            (false, Some(payload)) => {
                is_portable_sync_text(payload)
                    && content_digest(payload.as_bytes()) == self.content_sha256
            }
            _ => false,
        }
    }

    fn key(&self) -> (&str, MemoryLayer, Option<&str>) {
        (&self.entry_id, self.layer, self.project_id.as_deref())
    }
}

/// 外发批次保持输入顺序，使用发送设备标识，跳过无权共享或含本机路径、密钥的记录。
pub fn build_outbound_batch(
    entries: &[MemorySyncEnvelope],
    policy: &MemorySharingPolicy,
    device_id: &str,
) -> Vec<MemorySyncEnvelope> {
    if !is_portable_device_id(device_id) {
        return Vec::new();
    }
    entries
        .iter()
        .filter(|entry| {
            policy.can_sync_outbound(entry.layer, entry.project_id.as_deref())
                && entry.is_shareable()
        })
        .map(|entry| MemorySyncEnvelope {
            device_id: device_id.to_owned(),
            ..entry.clone()
        })
        .collect()
}

/// 入站合并的判定，由调用方在存储事务中提交。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SyncMergeOutcome {
    /// 可提交的新快照。删除时一并保存墓碑和修订号。
    Applied(MemorySyncEnvelope),
    /// 同一修订的内容与墓碑状态已经存在。
    Unchanged,
    /// 记录标识或修订号不匹配，需要调用方处理。
    Conflict { local_rev: u64, incoming_rev: u64 },
    /// 入站信封的分类、元数据或内容无效。
    Rejected,
}

/// 无本地记录时可从有效快照初始化。已有记录采用下一修订号作为隐式 CAS 基线。
/// 调用方先核验入站来源及共享范围，再在同一事务内读取、比较和保存。删除后保留墓碑。
/// 修订号由宿主在同一记录的修订链上分配。信封只携带当前内容摘要；若设备曾独立生成
/// 同号修订，宿主须先解决这次分叉，才能安全应用后续修订。
pub fn merge_inbound_envelope(
    local: Option<&MemorySyncEnvelope>,
    incoming: &MemorySyncEnvelope,
) -> SyncMergeOutcome {
    if !is_portable_device_id(&incoming.device_id) || !incoming.is_shareable() {
        return SyncMergeOutcome::Rejected;
    }
    let Some(local) = local else {
        return SyncMergeOutcome::Applied(incoming.clone());
    };
    if local.key() == incoming.key() {
        if local.revision == incoming.revision
            && local.content_sha256 == incoming.content_sha256
            && local.tombstone == incoming.tombstone
        {
            return SyncMergeOutcome::Unchanged;
        }
        if local.revision.checked_add(1) == Some(incoming.revision) {
            return SyncMergeOutcome::Applied(incoming.clone());
        }
    }
    SyncMergeOutcome::Conflict {
        local_rev: local.revision,
        incoming_rev: incoming.revision,
    }
}

pub(crate) fn is_portable_device_id(device_id: &str) -> bool {
    capability_card::is_safe_device_id(device_id)
}

pub(crate) fn is_portable_sync_text(text: &str) -> bool {
    !contains_local_path(text) && redact_secrets(text).text == text
}

// 匹配明文中的路径起点。已有网络地址的域名和路径整体跳过，查询值仍单独检查。
static PATH_TOKENS: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r#"(?ix)
        (?P<file_uri>(?-u:\b)file(?::|%3a)(?:[/\\]|%2f|%5c))
        | (?-u:\b)(?:https?|wss?|ssh|sftp|ftps?|git)://
          (?: \[[a-f0-9:.]+\] | [^/\\\s"'`<>()\[\]{},;?&\x23，。；（）【】“”‘’]+ )
          [^\\\s"'`<>()\[\]{},;?&\x23，。；（）【】“”‘’]*
        | (?P<path>
            ["'`]/["'`]
            | (?:^|[\s\p{Cc}\p{Han}\p{Hiragana}\p{Katakana}\p{Hangul}
                    "'`=,;:|&!?<>\x23()\[\]{}，。；：、！？（）【】“”‘’《》])
              (?: @ | -(?:[filtoi]|isystem|iquote|idirafter) )?
              (?:
                  [a-z](?::|%3a)(?:[/\\]|%2f|%5c)
                | (?:\\|%5c){2}(?:[a-z0-9_.-]+|\?)(?:\\|%5c)
                | //[a-z0-9_.-]+/[^/\s"'`<>]+
                | (?:\\|%5c)(?:Users|Windows|Program\x20Files|ProgramData)(?:\\|%5c)
                | (?:/|%2f)(?:Users|home|etc|private(?:-[a-z0-9_-]+)?|var|tmp|opt|usr|
                                bin|sbin|lib(?:64)?|dev|proc|sys|root|run|mnt|media|Volumes|
                                Applications|Library|System|workspace|workspaces)
                  (?:/|%2f)
                | (?:/|%2f)private(?:$|[\s"'`<>()\[\]{},;?&\x23，。；（）【】“”‘’])
                | ~(?:/|%2f)
              )
          )"#,
    )
    .expect("static memory path pattern")
});

fn contains_local_path(text: &str) -> bool {
    PATH_TOKENS
        .captures_iter(text)
        .any(|captures| captures.name("path").is_some() || captures.name("file_uri").is_some())
}

pub(crate) mod wire_u64 {
    use serde::{Deserialize, Deserializer, Serializer, de};

    const MAX_SAFE_INTEGER: u64 = (1 << 53) - 1;

    pub fn serialize<S: Serializer>(value: &u64, serializer: S) -> Result<S::Ok, S::Error> {
        if *value <= MAX_SAFE_INTEGER {
            serializer.serialize_u64(*value)
        } else {
            serializer.serialize_str(&value.to_string())
        }
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<u64, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum WireInteger {
            Number(u64),
            Decimal(String),
        }

        match WireInteger::deserialize(deserializer)? {
            WireInteger::Number(value) if value <= MAX_SAFE_INTEGER => Ok(value),
            WireInteger::Decimal(decimal) => {
                let value = decimal.parse::<u64>().map_err(de::Error::custom)?;
                if value > MAX_SAFE_INTEGER && value.to_string() == decimal {
                    return Ok(value);
                }
                Err(de::Error::custom(
                    "expected a canonical large decimal integer",
                ))
            }
            WireInteger::Number(_) => Err(de::Error::custom("large integers must be strings")),
        }
    }
}
