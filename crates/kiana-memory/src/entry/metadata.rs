use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

use serde::{Deserialize, Serialize};

use super::references::is_hex;
use super::{
    MAX_REFERENCES, MemoryEntry, MemoryEntryDraft, ReferenceRequest, is_valid_id, json_string,
};
use crate::error::{MemoryError, MemoryResult};

/// A memory without renewed evidence leaves active recall after 28 days.
pub const MEMORY_TTL_MS: u64 = 28 * 24 * 60 * 60 * 1_000;

/// 单条记忆最多保留的旧名数量。
pub(crate) const MAX_ALIASES: usize = 16;

/// 合并重复条目后保留的旧名称及来源版本。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MemoryAlias {
    /// 被归档条目合并前的名称。
    pub name: String,
    /// 被归档条目的 id。
    pub source_id: String,
    /// 被归档条目合并后的 revision。
    pub source_revision: u64,
}

/// Lifecycle state used by recall, maintenance and diagnostics.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MemoryStatus {
    Fresh,
    Inactive,
    /// Explicit reversible suspension by the user.
    Withheld,
    /// A recorded source changed after this summary was created.
    NeedsReview,
    Expired,
    AnchorDrift,
}

/// Optional v2 fields for a governed write. Code references are observed locally during commit.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MemoryWriteMetadata {
    pub valid_from_ms: Option<u64>,
    pub valid_until_ms: Option<u64>,
    pub volatility: Option<MemoryVolatility>,
    pub references: Vec<ReferenceRequest>,
    pub superseded_by: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum EntryMetadataChange {
    Write(MemoryWriteMetadata),
    Restore(Box<MemoryEntry>),
    Refresh { now_ms: u64 },
    RecallHold(Option<u64>),
    PreferenceScope(Option<super::PreferenceScope>),
    Aliases(Vec<MemoryAlias>),
}

/// How likely the fact is to depend on changing external state.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MemoryVolatility {
    /// Stable preferences or facts. Default for legacy entries.
    #[default]
    Static,
    /// A point-in-time observation of external state.
    Volatile,
}

/// Evidence for checking a point-in-time observation against the workspace.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MemoryStateAnchors {
    /// Expected resolved Git HEAD.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub git_head: Option<String>,
    /// Expected SHA-256 hex digests, keyed by workspace file path.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub file_sha256s: BTreeMap<String, String>,
    /// Tool suggested to the caller when live verification is required.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verify_tool: Option<String>,
}

pub(super) fn is_metadata_field(key: &str) -> bool {
    matches!(
        key,
        "created_at_ms"
            | "updated_at_ms"
            | "valid_from_ms"
            | "valid_until_ms"
            | "superseded_by"
            | "volatility"
            | "state_anchors"
            | "last_verified_at_ms"
            | "ttl_started_at_ms"
            | "requires_reverification"
            | "withheld_until_ms"
            | "preference_scope"
            | "repo_fingerprint"
            | "references"
            | "aliases"
    )
}

impl MemoryEntry {
    pub(super) fn read_metadata(
        &mut self,
        fields: &BTreeMap<String, String>,
    ) -> Result<(), String> {
        self.created_at_ms = timestamp(fields, "created_at_ms")?;
        self.updated_at_ms = timestamp(fields, "updated_at_ms")?;
        self.valid_from_ms = timestamp(fields, "valid_from_ms")?;
        self.valid_until_ms = timestamp(fields, "valid_until_ms")?;
        self.last_verified_at_ms = timestamp(fields, "last_verified_at_ms")?;
        self.ttl_started_at_ms = timestamp(fields, "ttl_started_at_ms")?;
        self.requires_reverification = boolean(fields, "requires_reverification")?;
        self.withheld_until_ms = timestamp(fields, "withheld_until_ms")?;
        self.superseded_by = fields.get("superseded_by").cloned();
        self.volatility = match fields.get("volatility").map(String::as_str) {
            None | Some("static") => MemoryVolatility::Static,
            Some("volatile") => MemoryVolatility::Volatile,
            Some(value) => return Err(format!("unknown volatility `{value}`")),
        };
        self.state_anchors = fields
            .get("state_anchors")
            .map(|value| {
                serde_json::from_str(value)
                    .map_err(|error| format!("invalid state_anchors object: {error}"))
            })
            .transpose()?;
        self.repo_fingerprint = fields.get("repo_fingerprint").cloned();
        self.references = fields
            .get("references")
            .map(|value| {
                serde_json::from_str(value).map_err(|error| format!("invalid references: {error}"))
            })
            .transpose()?
            .unwrap_or_default();
        self.preference_scope = fields
            .get("preference_scope")
            .map(|value| {
                serde_json::from_str(value)
                    .map_err(|error| format!("invalid preference scope: {error}"))
            })
            .transpose()?;
        self.aliases = fields
            .get("aliases")
            .map(|value| {
                serde_json::from_str(value).map_err(|error| format!("invalid aliases: {error}"))
            })
            .transpose()?
            .unwrap_or_default();
        Ok(())
    }

    pub(super) fn write_metadata(&self, out: &mut String) {
        // 别名放在最前，保证落在 manifest 扫描的前 N 行前缀内；旧条目为空时不写，
        // 磁盘字节保持不变。
        if !self.aliases.is_empty() {
            let value = serde_json::to_value(&self.aliases).expect("aliases contain plain data");
            let encoded = kiana_json::canonical::stringify_canonical_lexical(&value);
            let _ = writeln!(out, "aliases: {encoded}");
        }
        for (key, value) in [
            ("created_at_ms", self.created_at_ms),
            ("updated_at_ms", self.updated_at_ms),
            ("valid_from_ms", self.valid_from_ms),
            ("valid_until_ms", self.valid_until_ms),
            ("withheld_until_ms", self.withheld_until_ms),
            ("last_verified_at_ms", self.last_verified_at_ms),
            ("ttl_started_at_ms", self.ttl_started_at_ms),
        ] {
            if let Some(value) = value {
                let _ = writeln!(out, "{key}: {value}");
            }
        }
        if let Some(scope) = &self.preference_scope {
            let value = serde_json::to_value(scope).expect("scope contains plain strings");
            let _ = writeln!(
                out,
                "preference_scope: {}",
                kiana_json::canonical::stringify_canonical_lexical(&value)
            );
        }
        if self.requires_reverification {
            out.push_str("requires_reverification: true\n");
        }
        if let Some(id) = &self.superseded_by {
            let _ = writeln!(out, "superseded_by: {}", json_string(id));
        }
        if self.volatility == MemoryVolatility::Volatile {
            out.push_str("volatility: volatile\n");
        }
        if let Some(anchors) = &self.state_anchors {
            let value = serde_json::to_value(anchors).expect("state anchors contain only strings");
            let encoded = kiana_json::canonical::stringify_canonical_lexical(&value);
            let _ = writeln!(out, "state_anchors: {encoded}");
        }
        if let Some(fingerprint) = &self.repo_fingerprint {
            let _ = writeln!(out, "repo_fingerprint: {}", json_string(fingerprint));
        }
        if !self.references.is_empty() {
            let value =
                serde_json::to_value(&self.references).expect("references contain plain data");
            let encoded = kiana_json::canonical::stringify_canonical_lexical(&value);
            let _ = writeln!(out, "references: {encoded}");
        }
    }

    pub(super) fn validate_metadata(&self) -> MemoryResult<()> {
        if self.preference_scope.as_ref().is_some_and(|scope| {
            !matches!(
                self.mtype,
                super::MemoryType::User | super::MemoryType::Feedback
            ) || !scope.validate()
        }) {
            return Err(MemoryError::InvalidField {
                entry: self.id.clone(), field: "preference_scope",
                message: "requires a user or feedback entry, original wording and at least one valid label".into(),
            });
        }
        if self
            .superseded_by
            .as_deref()
            .is_some_and(|id| !is_valid_id(id) || id == self.id)
        {
            return Err(MemoryError::InvalidField {
                entry: self.id.clone(),
                field: "superseded_by",
                message: "must be the id of another entry".into(),
            });
        }
        let mut alias_names = BTreeSet::new();
        let mut alias_sources = BTreeSet::new();
        if self.aliases.len() > MAX_ALIASES
            || self.aliases.iter().any(|alias| {
                !is_valid_id(&alias.source_id)
                    || alias.source_id == self.id
                    || alias.source_revision == 0
                    || alias.name.trim().is_empty()
                    || alias.name.chars().count() > 120
                    || alias.name.contains(['\n', '\r'])
                    || !alias_names.insert(alias.name.to_lowercase())
                    || !alias_sources.insert(alias.source_id.clone())
            })
        {
            return Err(MemoryError::InvalidField {
                entry: self.id.clone(),
                field: "aliases",
                message: format!(
                    "expected at most {MAX_ALIASES} unique single-line alias names with valid source ids and revisions"
                ),
            });
        }
        if let (Some(start), Some(end)) = (self.valid_from_ms, self.valid_until_ms)
            && start > end
        {
            return Err(MemoryError::InvalidField {
                entry: self.id.clone(),
                field: "valid_until_ms",
                message: "must be at or after valid_from_ms".into(),
            });
        }
        if self.repo_fingerprint.as_deref().is_some_and(|id| {
            id.strip_prefix("sha256:")
                .or_else(|| id.strip_prefix("local:"))
                .is_none_or(|hash| !is_hex(hash, 64))
        }) || self.references.len() > MAX_REFERENCES
            || (!self.references.is_empty() && self.repo_fingerprint.is_none())
            || self
                .references
                .iter()
                .any(|reference| !reference.is_valid())
        {
            return Err(MemoryError::InvalidField {
                entry: self.id.clone(),
                field: "references",
                message: "expected versioned repository-relative references with a commit and source locator".into(),
            });
        }
        Ok(())
    }

    /// Holds do not erase data, advance the evidence clock or renew an expired entry.
    pub fn is_withheld_at(&self, now_ms: u64) -> bool {
        self.withheld_until_ms
            .is_some_and(|end| end == 0 || now_ms < end)
    }

    /// Whether this entry applies at the given Unix time in milliseconds.
    pub fn is_active_at(&self, now_ms: u64) -> bool {
        !self.is_withheld_at(now_ms)
            && self.superseded_by.is_none()
            && self.valid_from_ms.is_none_or(|start| start <= now_ms)
            && self.valid_until_ms.is_none_or(|end| now_ms < end)
    }

    /// Check whether an unverified topic has left active recall.
    pub fn is_stale_at(&self, now_ms: u64, fallback_ms: u64) -> bool {
        now_ms
            >= expiration_at(
                self.last_verified_at_ms,
                self.ttl_started_at_ms,
                fallback_ms,
            )
    }

    pub(crate) fn with_replacement(&self, draft: MemoryEntryDraft) -> Self {
        let mut next = Self::from_draft(draft, self.id.clone(), self.revision.saturating_add(1));
        next.created_at_ms = self.created_at_ms;
        next.updated_at_ms = self.updated_at_ms.or(self.created_at_ms).map(|previous| {
            previous
                .max(self.created_at_ms.unwrap_or(0))
                .max(crate::service::now_millis())
        });
        next.valid_from_ms = self.valid_from_ms;
        next.valid_until_ms = self.valid_until_ms;
        next.superseded_by.clone_from(&self.superseded_by);
        next.volatility = self.volatility;
        next.state_anchors.clone_from(&self.state_anchors);
        next.last_verified_at_ms = self.last_verified_at_ms;
        next.requires_reverification = self.requires_reverification;
        next.withheld_until_ms = self.withheld_until_ms;
        next.ttl_started_at_ms = self.ttl_started_at_ms;
        next.repo_fingerprint.clone_from(&self.repo_fingerprint);
        next.references.clone_from(&self.references);
        next.preference_scope.clone_from(&self.preference_scope);
        next.aliases.clone_from(&self.aliases);
        next
    }
}

pub(crate) fn expiration_at(
    last_verified: Option<u64>,
    started: Option<u64>,
    fallback: u64,
) -> u64 {
    last_verified
        .or(started)
        .unwrap_or(fallback)
        .saturating_add(MEMORY_TTL_MS)
}

pub(super) fn timestamp(
    fields: &BTreeMap<String, String>,
    key: &str,
) -> Result<Option<u64>, String> {
    fields
        .get(key)
        .map(|value| {
            value
                .parse()
                .map_err(|_| format!("{key} is not an unsigned integer"))
        })
        .transpose()
}

pub(super) fn boolean(fields: &BTreeMap<String, String>, key: &str) -> Result<bool, String> {
    match fields.get(key).map(String::as_str) {
        None | Some("false") => Ok(false),
        Some("true") => Ok(true),
        Some(value) => Err(format!("invalid boolean `{value}` for `{key}`")),
    }
}
