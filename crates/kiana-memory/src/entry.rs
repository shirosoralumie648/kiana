//! 记忆条目：类型、校验、frontmatter 往返。
//!
//! 主题文件格式（`topics/<id>.md`）：
//!
//! ```markdown
//! ---
//! id: "short-responses"
//! name: "Short responses"
//! description: "Use short responses when debugging"
//! type: feedback
//! revision: 3
//! derived_from: ["incident-42"]
//! source_key: "session-abc:4"
//! volatility: volatile
//! state_anchors: {"file_sha256s":{"src/main.rs":"<sha256>"},"verify_tool":"read"}
//! ---
//! Use short responses when debugging
//!
//! Why: The user prefers brevity in debug sessions.
//! How to apply: Keep replies to three sentences.
//! ```
//!
//! 约束：
//!
//! - `name` / `description` / `body` 必填；description 单行，写进索引时还会被截断。
//! - `feedback` / `project` 的正文以规则或事实开头，还需非空的 `Why:` / `原因：`
//!   和 `How to apply:` / `如何应用：` 行。两种语言均接受全角或半角冒号和 Markdown
//!   强调。缺失时返回字段级错误（`body.why` / `body.how_to_apply`）。
//! - `derived_from` 记录本条记忆由哪些条目整合而来；`forget` 用它做级联删除。
//! - `source_key` 是抽取幂等键（session + 消息区间）；重复抽取不会产生重复条目。

use serde::{Deserialize, Serialize};

use crate::error::{MemoryError, MemoryResult};

mod frontmatter;
mod metadata;
mod preference;
mod references;
mod slug;
pub(crate) use frontmatter::{parse_fields, split_frontmatter};
use frontmatter::{parse_string_array, required_field};
pub(crate) use metadata::{EntryMetadataChange, MAX_ALIASES, expiration_at};
pub use metadata::{
    MEMORY_TTL_MS, MemoryAlias, MemoryStateAnchors, MemoryStatus, MemoryVolatility,
    MemoryWriteMetadata,
};
pub use preference::{PreferenceScope, PreferenceUse};
pub(crate) use references::{MAX_REFERENCES, REFERENCE_VERSION, is_reference_path, is_symbol};
pub use references::{
    MemoryReference, MemoryReferenceLocator, ReferenceIndex, ReferenceLocation, ReferenceRequest,
    ReferenceTarget,
};
pub use slug::slugify;

/// 记忆类型。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MemoryType {
    /// 用户角色、偏好、知识背景。
    User,
    /// 用户对工作方式的反馈（rule + Why + How to apply）。
    Feedback,
    /// 项目进行中的事实/决定（fact + Why + How to apply）。
    Project,
    /// 外部系统指针。
    Reference,
}

impl MemoryType {
    /// 稳定字符串。
    pub fn as_str(self) -> &'static str {
        match self {
            Self::User => "user",
            Self::Feedback => "feedback",
            Self::Project => "project",
            Self::Reference => "reference",
        }
    }

    /// 解析；未知值返回 `None`（旧文件缺 type 时降级为「无类型」）。
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "user" => Some(Self::User),
            "feedback" => Some(Self::Feedback),
            "project" => Some(Self::Project),
            "reference" => Some(Self::Reference),
            _ => None,
        }
    }

    /// 是否要求 rule/fact + Why + How to apply 结构。
    pub fn requires_why_and_how(self) -> bool {
        matches!(self, Self::Feedback | Self::Project)
    }
}

/// 调用方提交的新条目（没有 id/revision；由 store 分配）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MemoryEntryDraft {
    /// 显示名称（唯一）。
    pub name: String,
    /// 一行描述，用于索引与召回选择。
    pub description: String,
    /// 类型。
    pub mtype: MemoryType,
    /// 正文。
    pub body: String,
    /// 派生来源条目 id。
    pub derived_from: Vec<String>,
    /// 抽取幂等键。
    pub source_key: Option<String>,
}

impl MemoryEntryDraft {
    /// 构造一个没有 derived/source 的条目。
    pub fn new(
        name: impl Into<String>,
        description: impl Into<String>,
        mtype: MemoryType,
        body: impl Into<String>,
    ) -> Self {
        Self {
            name: name.into(),
            description: description.into(),
            mtype,
            body: body.into(),
            derived_from: Vec::new(),
            source_key: None,
        }
    }

    /// 字段级校验。不会写盘；失败时调用方可以只报告字段名。
    pub fn validate(&self) -> MemoryResult<()> {
        let display = if self.name.trim().is_empty() {
            "<unnamed>".to_string()
        } else {
            self.name.clone()
        };

        if self.name.trim().is_empty() {
            return Err(MemoryError::MissingField {
                entry: display,
                field: "name",
            });
        }
        if self.name.chars().count() > 120 {
            return Err(MemoryError::InvalidField {
                entry: display,
                field: "name",
                message: "name must be at most 120 characters".into(),
            });
        }
        if self.name.contains('\n') || self.name.contains('\r') {
            return Err(MemoryError::InvalidField {
                entry: display,
                field: "name",
                message: "name must be a single line".into(),
            });
        }

        if self.description.trim().is_empty() {
            return Err(MemoryError::MissingField {
                entry: display,
                field: "description",
            });
        }
        if self.description.chars().count() > 300 {
            return Err(MemoryError::InvalidField {
                entry: display,
                field: "description",
                message: "description must be at most 300 characters".into(),
            });
        }
        if self.description.contains('\n') || self.description.contains('\r') {
            return Err(MemoryError::InvalidField {
                entry: display,
                field: "description",
                message: "description must be a single line".into(),
            });
        }

        if self.body.trim().is_empty() {
            return Err(MemoryError::MissingField {
                entry: display,
                field: "body",
            });
        }

        for derived in &self.derived_from {
            if !is_valid_id(derived) {
                return Err(MemoryError::InvalidField {
                    entry: display,
                    field: "derived_from",
                    message: format!("`{derived}` is not a valid entry id"),
                });
            }
        }
        if let Some(source_key) = &self.source_key
            && (source_key.is_empty() || source_key.chars().count() > 256)
        {
            return Err(MemoryError::InvalidField {
                entry: display,
                field: "source_key",
                message: "source_key must be 1..=256 characters".into(),
            });
        }

        if self.mtype.requires_why_and_how() {
            validate_reasoned_body(&display, &self.body)?;
        }
        Ok(())
    }
}

/// 已落盘条目。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MemoryEntry {
    /// 稳定 id（slug，同时是文件名）。
    pub id: String,
    /// 显示名称。
    pub name: String,
    /// 一行描述。
    pub description: String,
    /// 类型。
    pub mtype: MemoryType,
    /// 正文。
    pub body: String,
    /// 条目 revision（每次 replace/patch +1）。
    pub revision: u64,
    /// 派生来源。
    pub derived_from: Vec<String>,
    /// 抽取幂等键。
    pub source_key: Option<String>,
    /// 记录创建时间（Unix 毫秒）。
    pub created_at_ms: Option<u64>,
    /// 记录最后更新时间（Unix 毫秒）。
    pub updated_at_ms: Option<u64>,
    /// 事实有效期起点（含，Unix 毫秒）。
    pub valid_from_ms: Option<u64>,
    /// 事实有效期终点（不含，Unix 毫秒）。
    pub valid_until_ms: Option<u64>,
    /// 取代本条记忆的条目 id。
    pub superseded_by: Option<String>,
    /// 事实的易变性。v1 条目默认为静态。
    pub volatility: MemoryVolatility,
    /// 可供召回时重新检查的状态锚点。
    pub state_anchors: Option<MemoryStateAnchors>,
    /// Last explicit verification, in Unix milliseconds. Reading and editing do not refresh it.
    pub last_verified_at_ms: Option<u64>,
    /// A derived fact whose recorded source changed stays out of ordinary recall until reviewed.
    pub requires_reverification: bool,
    /// User-controlled recall suspension. Zero means manual release only.
    /// This is independent of verification age, validity dates and forget tombstones.
    pub withheld_until_ms: Option<u64>,
    /// Stable start of the grace period for an entry that has never been verified.
    pub ttl_started_at_ms: Option<u64>,
    /// Repository identity for the precise code references below.
    pub repo_fingerprint: Option<String>,
    /// Versioned, workspace-relative citations for code facts.
    pub references: Vec<MemoryReference>,
    pub preference_scope: Option<PreferenceScope>,
    /// 合并重复条目后保留的旧名称及来源版本。
    pub aliases: Vec<MemoryAlias>,
}

impl MemoryEntry {
    /// 由 draft 分配 id/revision。
    pub fn from_draft(draft: MemoryEntryDraft, id: String, revision: u64) -> Self {
        Self {
            id,
            name: draft.name,
            description: draft.description,
            mtype: draft.mtype,
            body: draft.body,
            revision,
            derived_from: draft.derived_from,
            source_key: draft.source_key,
            created_at_ms: None,
            updated_at_ms: None,
            valid_from_ms: None,
            valid_until_ms: None,
            superseded_by: None,
            volatility: MemoryVolatility::Static,
            state_anchors: None,
            last_verified_at_ms: None,
            requires_reverification: false,
            withheld_until_ms: None,
            ttl_started_at_ms: None,
            repo_fingerprint: None,
            references: Vec::new(),
            preference_scope: None,
            aliases: Vec::new(),
        }
    }

    /// 转回 draft（用于 replace 后重新校验）。
    pub fn to_draft(&self) -> MemoryEntryDraft {
        MemoryEntryDraft {
            name: self.name.clone(),
            description: self.description.clone(),
            mtype: self.mtype,
            body: self.body.clone(),
            derived_from: self.derived_from.clone(),
            source_key: self.source_key.clone(),
        }
    }

    /// 字段校验。
    pub fn validate(&self) -> MemoryResult<()> {
        self.to_draft().validate()?;
        self.validate_metadata()
    }

    /// 规范化文件字节。字段顺序即磁盘契约。
    pub fn to_file_bytes(&self) -> Vec<u8> {
        let mut out = String::new();
        out.push_str("---\n");
        out.push_str("id: ");
        out.push_str(&self.id);
        out.push('\n');
        out.push_str("name: ");
        out.push_str(&json_string(&self.name));
        out.push('\n');
        out.push_str("description: ");
        out.push_str(&json_string(&self.description));
        out.push('\n');
        out.push_str("type: ");
        out.push_str(self.mtype.as_str());
        out.push('\n');
        out.push_str("revision: ");
        out.push_str(&self.revision.to_string());
        out.push('\n');
        if !self.derived_from.is_empty() {
            out.push_str("derived_from: ");
            let values: Vec<String> = self.derived_from.iter().map(|v| json_string(v)).collect();
            out.push('[');
            out.push_str(&values.join(", "));
            out.push(']');
            out.push('\n');
        }
        if let Some(source_key) = &self.source_key {
            out.push_str("source_key: ");
            out.push_str(&json_string(source_key));
            out.push('\n');
        }
        self.write_metadata(&mut out);
        out.push_str("---\n");
        out.push_str(&self.body);
        out.into_bytes()
    }

    /// Parse a complete topic. A file identity is required when no filename is available.
    pub fn from_file_bytes(bytes: &[u8]) -> Result<Self, String> {
        Self::parse_and_validate(bytes, None)
    }

    /// Parse an edited topic, restoring a missing identity from its trusted filename stem.
    pub fn from_topic_bytes(bytes: &[u8], id: &str) -> Result<Self, String> {
        let entry = Self::parse_and_validate(bytes, Some(id))?;
        if entry.id != id {
            return Err(format!(
                "file name `{id}` does not match frontmatter id `{}`",
                entry.id
            ));
        }
        Ok(entry)
    }

    fn parse_and_validate(bytes: &[u8], fallback_id: Option<&str>) -> Result<Self, String> {
        let entry = Self::parse_file(bytes, fallback_id)?;
        if !is_valid_id(&entry.id) {
            return Err(format!("invalid id `{}`", entry.id));
        }
        entry.validate().map_err(|error| error.to_string())?;

        // 语义往返：解析 → 规范化 → 再解析，结构必须一致。这样既接受外部格式化，
        // 又拒绝会被规范化悄悄丢字段的输入。
        let canonical = entry.to_file_bytes();
        let reparsed = Self::parse_file(&canonical, None)?;
        if reparsed != entry {
            return Err("frontmatter does not round-trip".into());
        }
        Ok(entry)
    }

    fn parse_file(bytes: &[u8], fallback_id: Option<&str>) -> Result<Self, String> {
        let text = std::str::from_utf8(bytes).map_err(|error| format!("not UTF-8: {error}"))?;
        let (header, body) = split_frontmatter(text)?;
        let fields = parse_fields(&header)?;
        let id = fields
            .get("id")
            .map(String::as_str)
            .or(fallback_id)
            .ok_or("missing frontmatter field `id`")?
            .to_owned();
        let name = required_field(&fields, "name")?;
        let description = fields
            .get("description")
            .filter(|value| !value.trim().is_empty())
            .cloned()
            .unwrap_or_else(|| name.clone());
        let type_value = required_field(&fields, "type")?;
        let mtype =
            MemoryType::parse(&type_value).ok_or_else(|| format!("unknown type `{type_value}`"))?;
        let revision = fields
            .get("revision")
            .map_or("1", String::as_str)
            .parse::<u64>()
            .map_err(|_| "revision is not an unsigned integer".to_string())?;
        let derived_from = match fields.get("derived_from") {
            Some(value) => parse_string_array(value)?,
            None => Vec::new(),
        };
        let draft = MemoryEntryDraft {
            name,
            description,
            mtype,
            body,
            derived_from,
            source_key: fields.get("source_key").cloned(),
        };
        let mut entry = Self::from_draft(draft, id, revision);
        entry.read_metadata(&fields)?;
        Ok(entry)
    }
}

/// 只解析前 N 行得到的条目头（召回 manifest 只含 frontmatter）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MemoryHeader {
    /// 条目 id。
    pub id: String,
    /// 显示名称（缺失时退回 id）。
    pub name: String,
    /// 描述（缺失时为空串）。
    pub description: String,
    /// 类型（未知/缺失为 `None`）。
    pub mtype: Option<MemoryType>,
    /// revision（缺失为 0）。
    pub revision: u64,
    /// 派生来源。
    pub derived_from: Vec<String>,
    /// 抽取幂等键。
    pub source_key: Option<String>,
    /// 合并后保留的旧名称及来源版本。
    pub aliases: Vec<MemoryAlias>,
    /// 取代本条记忆的条目 id。
    pub superseded_by: Option<String>,
    pub(crate) preference_scope: Option<PreferenceScope>,
    pub(crate) ttl_started_at_ms: Option<u64>,
    pub(crate) withheld_until_ms: Option<u64>,
    pub(crate) last_verified_at_ms: Option<u64>,
}

impl MemoryHeader {
    /// 从文件前若干行（最多 30 行）解析 header。解析失败时返回错误消息。
    ///
    /// 该函数**宽松**：未知字段忽略、缺 name/description/revision 时用默认值；只有
    /// frontmatter 边界损坏或 type 明显非法才报错。召回扫描不应因为一个坏文件整体失败。
    pub fn from_prefix(prefix: &str, fallback_id: &str) -> Result<Self, String> {
        let (header, _) = split_frontmatter(prefix)?;
        let fields = parse_fields(&header)?;
        let id = fields
            .get("id")
            .cloned()
            .unwrap_or_else(|| fallback_id.to_string());
        if !is_valid_id(&id) {
            return Err(format!("invalid id `{id}`"));
        }
        let name = fields.get("name").cloned().unwrap_or_else(|| id.clone());
        let description = fields
            .get("description")
            .filter(|value| !value.trim().is_empty())
            .cloned()
            .unwrap_or_else(|| name.clone());
        let mtype = fields
            .get("type")
            .and_then(|value| MemoryType::parse(value));
        let revision = fields
            .get("revision")
            .and_then(|value| value.parse::<u64>().ok())
            .unwrap_or(1);
        let derived_from = match fields.get("derived_from") {
            Some(value) => parse_string_array(value).unwrap_or_default(),
            None => Vec::new(),
        };
        let source_key = fields.get("source_key").cloned();
        Ok(Self {
            id,
            name,
            description,
            mtype,
            revision,
            derived_from,
            source_key,
            aliases: fields
                .get("aliases")
                .map(|value| {
                    serde_json::from_str(value).map_err(|error| format!("invalid aliases: {error}"))
                })
                .transpose()?
                .unwrap_or_default(),
            superseded_by: fields.get("superseded_by").cloned(),
            preference_scope: fields
                .get("preference_scope")
                .map(|value| {
                    serde_json::from_str(value)
                        .map_err(|error| format!("invalid preference scope: {error}"))
                })
                .transpose()?,
            ttl_started_at_ms: metadata::timestamp(&fields, "ttl_started_at_ms")?,
            withheld_until_ms: metadata::timestamp(&fields, "withheld_until_ms")?,
            last_verified_at_ms: metadata::timestamp(&fields, "last_verified_at_ms")?,
        })
    }
}

/// 校验 id：`[a-z0-9][a-z0-9-]{0,63}`。
pub fn is_valid_id(id: &str) -> bool {
    if id.is_empty() || id.len() > 64 {
        return false;
    }
    let mut chars = id.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    if !(first.is_ascii_lowercase() || first.is_ascii_digit()) {
        return false;
    }
    chars.all(|ch| ch.is_ascii_lowercase() || ch.is_ascii_digit() || ch == '-')
}

/// 内容摘要（sha256 hex）。用于 tombstone 的正文指纹，不保存正文。
pub fn content_digest(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    digest_hex(&Sha256::digest(bytes))
}

pub(crate) fn digest_hex(digest: &[u8]) -> String {
    let mut out = String::with_capacity(digest.len() * 2);
    for byte in digest {
        use std::fmt::Write as _;
        let _ = write!(out, "{byte:02x}");
    }
    out
}

const WHY_LABELS: &[&str] = &["why", "原因", "为什么"];
const HOW_LABELS: &[&str] = &[
    "how to apply",
    "how_to_apply",
    "how-to-apply",
    "如何应用",
    "适用场景",
];

/// 解析普通、列表或强调格式的标签，兼容 `**原因：**` 和 `**原因**：`。
fn split_body_label(line: &str) -> Option<(&str, &str)> {
    let line = line.trim();
    let line = ["- ", "* ", "+ "]
        .into_iter()
        .find_map(|prefix| line.strip_prefix(prefix))
        .unwrap_or(line)
        .trim_start();
    let (label, value) = line.split_once([':', '：'])?;
    let label = label.trim();
    let label = label.strip_prefix("**").unwrap_or(label).trim();
    let label = label.strip_suffix("**").unwrap_or(label).trim();
    let value = value.trim();
    let value = value.strip_prefix("**").unwrap_or(value).trim();
    let value = value.strip_suffix("**").unwrap_or(value).trim();
    Some((label, value))
}

fn label_matches(label: &str, labels: &[&str]) -> bool {
    labels
        .iter()
        .any(|candidate| label.eq_ignore_ascii_case(candidate))
}

fn validate_reasoned_body(entry: &str, body: &str) -> MemoryResult<()> {
    let find_label = |labels| {
        body.lines().position(|line| {
            split_body_label(line)
                .is_some_and(|(label, value)| !value.is_empty() && label_matches(label, labels))
        })
    };
    let Some(why_index) = find_label(WHY_LABELS) else {
        return Err(MemoryError::MissingField {
            entry: entry.to_string(),
            field: "body.why",
        });
    };
    if find_label(HOW_LABELS).is_none() {
        return Err(MemoryError::MissingField {
            entry: entry.to_string(),
            field: "body.how_to_apply",
        });
    };

    // rule/fact 必须在 Why 之前：first non-empty line 不能本身就是 Why/How。
    let first = body
        .lines()
        .enumerate()
        .find(|(_, line)| !line.trim().is_empty());
    if let Some((index, line)) = first {
        let is_label = split_body_label(line).is_some_and(|(label, _)| {
            label_matches(label, WHY_LABELS) || label_matches(label, HOW_LABELS)
        });
        if is_label || index >= why_index {
            return Err(MemoryError::InvalidField {
                entry: entry.to_string(),
                field: "body",
                message: "start with the rule or fact before `Why:` or `原因：`".into(),
            });
        }
    }

    Ok(())
}

fn json_string(value: &str) -> String {
    kiana_json::js_string::js_quote(value)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn json_string_has_stable_escaping_and_round_trips() {
        for (input, expected) in [
            ("plain text", r#""plain text""#),
            ("a\"b\\c\n", r#""a\"b\\c\n""#),
            (
                "\0\u{0008}\t\u{000c}\r\u{001f}",
                r#""\u0000\b\t\f\r\u001f""#,
            ),
            ("记忆 🦀", r#""记忆 🦀""#),
        ] {
            let encoded = json_string(input);
            assert_eq!(encoded, expected);
            assert_eq!(serde_json::from_str::<String>(&encoded).unwrap(), input);
        }
    }

    #[test]
    fn slug_is_stable_and_bounded() {
        assert_eq!(slugify("Short responses!"), "short-responses");
        assert_eq!(slugify("  !!! "), "memory");
        assert!(slugify(&"x".repeat(200)).len() <= 48);
    }

    #[test]
    fn feedback_requires_why_and_how() {
        let draft = MemoryEntryDraft::new("t", "d", MemoryType::Feedback, "rule only");
        assert!(matches!(
            draft.validate(),
            Err(MemoryError::MissingField {
                field: "body.why",
                ..
            })
        ));
        let draft = MemoryEntryDraft::new("t", "d", MemoryType::Feedback, "rule\nWhy: because\n");
        assert!(matches!(
            draft.validate(),
            Err(MemoryError::MissingField {
                field: "body.how_to_apply",
                ..
            })
        ));
        let draft = MemoryEntryDraft::new(
            "t",
            "d",
            MemoryType::Feedback,
            "rule\nWhy: because\nHow to apply: here",
        );
        assert!(draft.validate().is_ok());
    }

    #[test]
    fn markdown_emphasis_labels_are_accepted() {
        let draft = MemoryEntryDraft::new(
            "t",
            "d",
            MemoryType::Project,
            "fact\n**Why:** reason\n**How to apply:** context",
        );
        assert!(draft.validate().is_ok());
    }

    #[test]
    fn file_bytes_round_trip() {
        let mut draft = MemoryEntryDraft::new(
            "Foo: bar",
            "desc \"quoted\"",
            MemoryType::Feedback,
            "rule\nWhy: x\nHow to apply: y",
        );
        draft.derived_from.push("base".into());
        draft.source_key = Some("session-1:0".into());
        let entry = MemoryEntry::from_draft(draft, "foo".into(), 2);
        let bytes = entry.to_file_bytes();
        let parsed = MemoryEntry::from_file_bytes(&bytes).unwrap();
        assert_eq!(parsed, entry);
    }
}
