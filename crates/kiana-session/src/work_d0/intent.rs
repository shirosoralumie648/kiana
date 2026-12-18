//! WP-D0 意图合约、已确认的编辑及只读投影。

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use super::types::{ClauseId, ConfirmationRef, IntentRevision};

/// 已提交的普通条款。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Clause {
    pub id: ClauseId,
    pub text: String,
    pub introduced_at: IntentRevision,
}

/// 已提交的禁止约束，保留确认时的原文。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Constraint {
    pub id: ClauseId,
    #[serde(deserialize_with = "deserialize_clause_text")]
    text: String,
    pub introduced_at: IntentRevision,
}

impl Constraint {
    pub fn text(&self) -> &str {
        &self.text
    }
}

fn deserialize_clause_text<'de, D>(deserializer: D) -> Result<String, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let text = String::deserialize(deserializer)?;
    validate_clause_text(&text).map_err(serde::de::Error::custom)?;
    Ok(text)
}

fn validate_clause_text(text: &str) -> Result<(), IntentError> {
    if text.trim().is_empty() {
        return Err(IntentError::InvalidClauseText);
    }
    Ok(())
}

/// 待提交的条款，由合约分配引入修订号。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum VersionedClause {
    Clause { id: ClauseId, text: String },
    MustNot { id: ClauseId, text: String },
}

impl VersionedClause {
    fn id_and_text(&self) -> (&ClauseId, &str) {
        match self {
            Self::Clause { id, text } | Self::MustNot { id, text } => (id, text),
        }
    }
}

/// 所有已确认的编辑都经过合约的同一写入入口。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum IntentEdit {
    Add {
        clause: VersionedClause,
    },
    Delete {
        target: ClauseId,
    },
    Replace {
        target: ClauseId,
        next: VersionedClause,
    },
}

/// 绑定预期修订号和宿主确认引用的编辑请求。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IntentChange {
    pub expected: IntentRevision,
    pub confirmation: ConfirmationRef,
    pub edit: IntentEdit,
}

/// 永久记录已退役的 ID 以及可选的直接后继。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Tombstone {
    pub retired: ClauseId,
    pub at: IntentRevision,
    pub replaced_by: Option<ClauseId>,
}

/// 按条款 ID 排序的禁止约束原文。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MustNotProjection {
    pub constraints: Vec<Constraint>,
}

/// 摘要输入与恢复夹具共用的合约投影，仅携带修订号。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SummarizerProjection {
    pub revision: IntentRevision,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum IntentError {
    #[error("intent revision mismatch: expected {expected:?}, actual {actual:?}")]
    RevisionMismatch {
        expected: IntentRevision,
        actual: IntentRevision,
    },
    #[error("intent revision overflow")]
    RevisionOverflow,
    #[error("intent edit requires a non-empty confirmation")]
    MissingConfirmation,
    #[error("intent confirmation has already been used")]
    ReplayedConfirmation,
    #[error("clause ID must be non-empty without surrounding whitespace")]
    InvalidClauseId,
    #[error("clause ID `{0}` is already active")]
    DuplicateClauseId(ClauseId),
    #[error("retired clause ID `{0}` cannot be reused")]
    RetiredClauseIdReused(ClauseId),
    #[error("target clause `{0}` is not active")]
    TargetNotFound(ClauseId),
    #[error("clause text must not be blank")]
    InvalidClauseText,
}

/// 当前权威意图合约及防止 ID 和确认引用复用的历史。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GoalContract {
    revision: IntentRevision,
    clauses: BTreeMap<ClauseId, Clause>,
    must_not: BTreeMap<ClauseId, Constraint>,
    tombstones: BTreeMap<ClauseId, Tombstone>,
    retired_ids: BTreeSet<ClauseId>,
    used_confirmations: BTreeSet<ConfirmationRef>,
}

impl GoalContract {
    /// Builds a structured, versioned [`GoalContract`] from standard Work creation inputs.
    pub fn from_work_spec(
        objective: &str,
        acceptance_criteria: &[String],
        constraints: &[String],
        must_not: &[String],
    ) -> Result<Self, IntentError> {
        let objective = objective.trim();
        validate_clause_text(objective)?;
        let mut contract = Self::default();
        let mut add = |id: String, text: String, is_must_not: bool, conf: String| {
            let expected = contract.revision();
            let clause_id = ClauseId::new(id).map_err(|_| IntentError::InvalidClauseId)?;
            let confirmation =
                ConfirmationRef::new(conf).map_err(|_| IntentError::MissingConfirmation)?;
            let clause = if is_must_not {
                VersionedClause::MustNot {
                    id: clause_id,
                    text,
                }
            } else {
                VersionedClause::Clause {
                    id: clause_id,
                    text,
                }
            };
            contract.apply_change(IntentChange {
                expected,
                confirmation,
                edit: IntentEdit::Add { clause },
            })?;
            Ok::<_, IntentError>(())
        };
        add(
            "objective".to_owned(),
            objective.to_owned(),
            false,
            "host:work.create:objective".to_owned(),
        )?;
        for (idx, criterion) in acceptance_criteria
            .iter()
            .map(|c| c.trim())
            .filter(|c| !c.is_empty())
            .enumerate()
        {
            let n = idx + 1;
            add(
                format!("criterion-{n}"),
                criterion.to_owned(),
                false,
                format!("host:work.create:criterion-{n}"),
            )?;
        }
        for (idx, constraint) in constraints
            .iter()
            .map(|c| c.trim())
            .filter(|c| !c.is_empty())
            .enumerate()
        {
            let n = idx + 1;
            add(
                format!("constraint-{n}"),
                constraint.to_owned(),
                false,
                format!("host:work.create:constraint-{n}"),
            )?;
        }
        for (idx, clause) in must_not
            .iter()
            .map(|c| c.trim())
            .filter(|c| !c.is_empty())
            .enumerate()
        {
            let n = idx + 1;
            add(
                format!("must-not-{n}"),
                clause.to_owned(),
                true,
                format!("host:work.create:must-not-{n}"),
            )?;
        }
        Ok(contract)
    }

    pub fn revision(&self) -> IntentRevision {
        self.revision
    }

    pub fn clauses(&self) -> &BTreeMap<ClauseId, Clause> {
        &self.clauses
    }

    pub fn must_not(&self) -> &BTreeMap<ClauseId, Constraint> {
        &self.must_not
    }

    pub fn tombstones(&self) -> &BTreeMap<ClauseId, Tombstone> {
        &self.tombstones
    }

    pub fn retired_ids(&self) -> &BTreeSet<ClauseId> {
        &self.retired_ids
    }

    /// 先校验当前编辑，再一并更新条款、墓碑、确认历史及修订号。
    pub fn apply_change(&mut self, change: IntentChange) -> Result<IntentRevision, IntentError> {
        let IntentChange {
            expected,
            confirmation,
            edit,
        } = change;
        if expected != self.revision {
            return Err(IntentError::RevisionMismatch {
                expected,
                actual: self.revision,
            });
        }
        if confirmation.as_str().trim().is_empty() {
            return Err(IntentError::MissingConfirmation);
        }
        if self.used_confirmations.contains(&confirmation) {
            return Err(IntentError::ReplayedConfirmation);
        }
        let revision = self.revision.next().ok_or(IntentError::RevisionOverflow)?;

        match edit {
            IntentEdit::Add { clause } => {
                self.validate_new(&clause)?;
                self.insert(clause, revision);
            }
            IntentEdit::Delete { target } => {
                self.validate_target(&target)?;
                self.retire(target, revision, None);
            }
            IntentEdit::Replace { target, next } => {
                self.validate_target(&target)?;
                self.validate_new(&next)?;
                self.retire(target, revision, Some(next.id_and_text().0.clone()));
                self.insert(next, revision);
            }
        }
        self.used_confirmations.insert(confirmation);
        self.revision = revision;
        Ok(revision)
    }

    pub fn project_must_not_verbatim(&self) -> MustNotProjection {
        MustNotProjection {
            constraints: self.must_not.values().cloned().collect(),
        }
    }

    pub fn summarizer_input_projection(&self) -> SummarizerProjection {
        SummarizerProjection {
            revision: self.revision,
        }
    }

    fn is_active(&self, id: &ClauseId) -> bool {
        self.clauses.contains_key(id) || self.must_not.contains_key(id)
    }

    fn validate_target(&self, id: &ClauseId) -> Result<(), IntentError> {
        ClauseId::new(id.as_str()).map_err(|_| IntentError::InvalidClauseId)?;
        if !self.is_active(id) {
            return Err(IntentError::TargetNotFound(id.clone()));
        }
        Ok(())
    }

    fn validate_new(&self, clause: &VersionedClause) -> Result<(), IntentError> {
        let (id, text) = clause.id_and_text();
        ClauseId::new(id.as_str()).map_err(|_| IntentError::InvalidClauseId)?;
        if self.retired_ids.contains(id) || self.tombstones.contains_key(id) {
            return Err(IntentError::RetiredClauseIdReused(id.clone()));
        }
        if self.is_active(id) {
            return Err(IntentError::DuplicateClauseId(id.clone()));
        }
        validate_clause_text(text)
    }

    fn insert(&mut self, clause: VersionedClause, introduced_at: IntentRevision) {
        match clause {
            VersionedClause::Clause { id, text } => {
                self.clauses.insert(
                    id.clone(),
                    Clause {
                        id,
                        text,
                        introduced_at,
                    },
                );
            }
            VersionedClause::MustNot { id, text } => {
                self.must_not.insert(
                    id.clone(),
                    Constraint {
                        id,
                        text,
                        introduced_at,
                    },
                );
            }
        }
    }

    fn retire(&mut self, id: ClauseId, at: IntentRevision, replaced_by: Option<ClauseId>) {
        self.clauses.remove(&id);
        self.must_not.remove(&id);
        self.retired_ids.insert(id.clone());
        self.tombstones.insert(
            id.clone(),
            Tombstone {
                retired: id,
                at,
                replaced_by,
            },
        );
    }
}
