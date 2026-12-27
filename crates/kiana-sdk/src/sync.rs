//! 【云端 / 远控纯契约】跨端记忆、配置的共享边界和单条记录的同步契约，与本地子进程 [`crate::KianaClient`] 零耦合。
//!
//! 设备先用本地策略判断目标是否可接收该层的数据，再发送同步信封。接收端在同一存储事务中
//! 比较已保存的修订号并提交更新。删除也保留修订号和墓碑，以便识别迟到的旧数据。

use std::collections::{BTreeMap, BTreeSet};

use kiana_json::js_object::stringify;
pub use kiana_protocol::mesh_sync::policy::{ConfigLayer, MemoryLayer};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Deserializer, Serialize};

/// 由宿主根据当前身份和受信任的项目上下文确定的云端目标。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SyncDestination<'a> {
    /// 当前登录账号的私有同步空间。
    Account,
    /// 项目共享空间，项目标识与信任范围都必须精确匹配本地白名单。
    Project {
        /// 项目共享空间的标识，必须与本地白名单中登记的项目精确匹配。
        project_id: &'a str,
        /// 该项目的信任范围，和 project_id 一起决定这条数据能否发出去。
        trust_scope: &'a str,
    },
}

/// 本地持有的共享授权，默认关闭全部云端上传。
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct SharingPolicy {
    user_global: bool,
    portable_profile: bool,
    project_scopes: BTreeMap<String, BTreeSet<String>>,
}

impl SharingPolicy {
    /// 设置跨设备同步用户级记忆的授权。
    pub fn set_user_global(&mut self, allowed: bool) {
        self.user_global = allowed;
    }

    /// 设置跨设备同步便携配置的授权。
    pub fn set_portable_profile(&mut self, allowed: bool) {
        self.portable_profile = allowed;
    }

    /// 按项目和信任范围添加显式授权。空白标识会被拒绝，已有授权返回 `false`。
    pub fn allow_project(&mut self, project_id: &str, trust_scope: &str) -> bool {
        if project_id.trim().is_empty() || trust_scope.trim().is_empty() {
            return false;
        }
        self.project_scopes
            .entry(project_id.to_owned())
            .or_default()
            .insert(trust_scope.to_owned())
    }

    /// 检查记忆层和目标的组合。设备本地、临时会话层始终禁止上传。
    pub fn permits_memory_upload(&self, layer: MemoryLayer, destination: SyncDestination) -> bool {
        match (layer, destination) {
            (MemoryLayer::UserGlobal, SyncDestination::Account) => self.user_global,
            (
                MemoryLayer::ProjectShared,
                SyncDestination::Project {
                    project_id,
                    trust_scope,
                },
            ) => self
                .project_scopes
                .get(project_id)
                .is_some_and(|scopes| scopes.contains(trust_scope)),
            _ => false,
        }
    }

    /// 仅在获得明确授权时允许上传便携配置到账号私有空间。
    pub fn permits_config_upload(&self, layer: ConfigLayer, destination: SyncDestination) -> bool {
        layer == ConfigLayer::PortableProfile
            && destination == SyncDestination::Account
            && self.portable_profile
    }
}

/// 单条记录的修订信封。墓碑省略 `content`，有内容的记录可携带其类型允许的 JSON `null`。
///
/// 宿主提供 `content_hash`，对内容计算摘要时使用规范 JSON，并在接收时验证摘要与设备身份。
/// 内容中需要无损保留的超出 JavaScript 安全范围的整数应使用字符串。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(bound(deserialize = "T: Deserialize<'de>"))]
pub struct SyncEnvelope<T> {
    /// 本条记录的修订号，必须在 `1..=MAX_SYNC_REVISION` 范围内。
    pub revision: u64,
    /// 写入该记录的设备标识；空白时校验失败。
    pub device_id: String,
    /// 内容摘要（宿主用规范 JSON 计算）；空白时校验失败。
    pub content_hash: String,
    /// 是否为删除墓碑；墓碑必须不带 `content`。
    pub tombstone: bool,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_content"
    )]
    /// 记录内容；墓碑必须省略，活记录必须存在（可为 JSON `null`）。
    pub content: Option<T>,
}

fn deserialize_content<'de, D: Deserializer<'de>, T: Deserialize<'de>>(
    deserializer: D,
) -> Result<Option<T>, D::Error> {
    T::deserialize(deserializer).map(Some)
}

/// 适用于 Rust 和 JavaScript 端的最大精确整数修订号。
pub const MAX_SYNC_REVISION: u64 = crate::MAX_SAFE_JSON_INTEGER;

/// 同步信封的结构错误。
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SyncEnvelopeError {
    /// 修订号不在 `1..=MAX_SYNC_REVISION` 范围内。
    #[error("sync revision must be within 1..={MAX_SYNC_REVISION}")]
    InvalidRevision,
    /// `device_id` 或 `content_hash` 为空。
    #[error("sync device ID and content hash must be non-empty")]
    MissingMetadata,
    /// 活记录缺 `content`，或墓碑仍带 `content`。
    #[error("sync content must be present for live records and omitted for tombstones")]
    InvalidContent,
}

impl<T> SyncEnvelope<T> {
    /// 校验修订号、必需元数据及内容和墓碑的互斥关系。
    pub fn validate(&self) -> Result<(), SyncEnvelopeError> {
        if !(1..=MAX_SYNC_REVISION).contains(&self.revision) {
            return Err(SyncEnvelopeError::InvalidRevision);
        }
        if self.device_id.trim().is_empty() || self.content_hash.trim().is_empty() {
            return Err(SyncEnvelopeError::MissingMetadata);
        }
        if self.tombstone == self.content.is_some() {
            return Err(SyncEnvelopeError::InvalidContent);
        }
        Ok(())
    }
}

/// 读写同步信封时的结构或 JSON 错误。
#[derive(Debug, thiserror::Error)]
pub enum SyncWireError {
    /// 信封结构校验失败。
    #[error(transparent)]
    InvalidEnvelope(#[from] SyncEnvelopeError),
    /// JSON 编解码失败。
    #[error(transparent)]
    Json(#[from] serde_json::Error),
}

impl<T: Serialize> SyncEnvelope<T> {
    /// 校验结构，并按 JavaScript 对象的键序和数字格式输出 JSON。
    pub fn to_json(&self) -> Result<String, SyncWireError> {
        self.validate()?;
        Ok(stringify(&serde_json::to_value(self)?))
    }
}

impl<T: DeserializeOwned> SyncEnvelope<T> {
    /// 解码并校验来自同步目标的信封。
    pub fn from_json(json: &str) -> Result<Self, SyncWireError> {
        let envelope: Self = serde_json::from_str(json)?;
        envelope.validate()?;
        Ok(envelope)
    }
}

/// 比较并交换（CAS）或修订顺序检查失败。
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SyncMergeError {
    /// 调用方给的 `expected` 修订号与已保存的 `current` 不一致。
    #[error("sync revision conflict: expected {expected}, found {current}")]
    Conflict {
        /// 调用方认为的当前修订号。
        expected: u64,
        /// 存储中实际保存的修订号；与 expected 不等时 CAS 失败。
        current: u64,
    },
    /// 传入的 `incoming` 修订号没有大于已保存的 `current`。
    #[error("incoming sync revision {incoming} does not advance current revision {current}")]
    NonMonotonic {
        /// 已保存的修订号。
        current: u64,
        /// 传入的修订号，必须严格大于 current。
        incoming: u64,
    },
    /// 传入信封未通过结构校验。
    #[error(transparent)]
    InvalidEnvelope(#[from] SyncEnvelopeError),
}

/// 检查同一条记录的 CAS，并返回可提交的新修订号。
///
/// `0` 表示记录尚不存在。新修订号可以跳过中间版本，但必须大于已保存的修订号。
/// 宿主必须原子地读取当前修订、执行比较并保存传入信封，且在删除后保留墓碑或其修订号。
pub fn merge_revision<T>(
    current_revision: u64,
    expected_revision: u64,
    incoming: &SyncEnvelope<T>,
) -> Result<u64, SyncMergeError> {
    if current_revision != expected_revision {
        return Err(SyncMergeError::Conflict {
            expected: expected_revision,
            current: current_revision,
        });
    }
    incoming.validate()?;
    if incoming.revision <= current_revision {
        return Err(SyncMergeError::NonMonotonic {
            current: current_revision,
            incoming: incoming.revision,
        });
    }
    Ok(incoming.revision)
}
