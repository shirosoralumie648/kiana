//! Project-local history of verified observations. The on-disk data
//! selects host-owned rules and never provides instructional text.
use super::*;
use crate::work_pm_v2::skill_card::{MAX_REPO_SKILL_CARDS, RETIRE_AFTER_CONSECUTIVE_FAILURES};

#[derive(Debug, Clone, Copy, Eq, PartialEq, Serialize, Deserialize)]
pub(super) enum Entry {
    Team,
    Package,
    Flow,
    Change,
}
impl Entry {
    pub(super) fn update(self) -> Revision {
        match self {
            Self::Team => Revision::FreezeInterface,
            Self::Package => Revision::FocusedRegression,
            Self::Flow => Revision::StopOnTimeout,
            Self::Change => Revision::CheckDependencies,
        }
    }
    pub(super) fn tool(self) -> &'static str {
        match self {
            Self::Team | Self::Package => "task",
            Self::Flow => "task_wait",
            Self::Change => "edit_workbench",
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub(super) struct Proof {
    pub work: String,
    pub run: String,
    pub receipt: String,
    pub workspace_revision: String,
    pub criteria_hash: String,
    pub sequence: u64,
    pub status: String,
    pub context: crate::receipt::ReceiptContext,
    pub signed: crate::receipt::ToolReceipt,
    pub entry: Entry,
    pub passed: bool,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, Eq, PartialEq)]
pub(super) enum Status {
    Candidate,
    Approved,
    Review,
    Retired,
}

#[derive(Clone, Debug, Serialize, Deserialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub(super) struct Score {
    pub fixed: usize,
    pub broken: usize,
    pub tasks: usize,
    pub revision: String,
    pub receipts: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pairs: Vec<PairResult>,
}

#[derive(Clone, Debug, Serialize, Deserialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub(super) struct PairResult {
    pub task: String,
    pub baseline: bool,
    pub candidate: bool,
    pub receipt: String,
}
impl Score {
    pub fn net(&self) -> usize {
        self.fixed.saturating_sub(self.broken)
    }
}

fn is_false(value: &bool) -> bool {
    !*value
}

/// The host fixes the case identities and checks before the first request.
#[derive(Clone, Debug, Serialize, Deserialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub(super) struct RetentionPlan {
    pub schema: u8,
    pub cases: Vec<(String, String)>,
    pub rounds: u8,
    pub required: Vec<String>,
    #[serde(default)]
    pub started: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub(super) struct Version {
    pub id: u64,
    pub entry: Entry,
    pub origin: Vec<Proof>,
    pub binding: Binding,
    pub reviewed_binding: Option<Binding>,
    pub status: Status,
    pub score: Option<Score>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub trial_started: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retention: Option<RetentionPlan>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub retention_runs: Vec<Score>,
    pub confirmation: Option<String>,
    pub successful: Vec<Proof>,
    pub failures: u8,
    pub review: Option<String>,
}

impl Version {
    pub fn effective_binding(&self) -> &Binding {
        self.reviewed_binding.as_ref().unwrap_or(&self.binding)
    }
    pub fn rule(&self) -> String {
        self.entry.update().rule(self.binding.detailed)
    }
    pub fn revision(&self) -> String {
        if let Some(plan) = &self.retention {
            digest(&json!([
                self.id,
                self.origin,
                self.binding,
                self.rule(),
                plan.schema,
                plan.cases,
                plan.rounds,
                plan.required
            ]))
        } else {
            digest(&json!([self.id, self.origin, self.binding, self.rule()]))
        }
    }
    pub fn net(&self) -> usize {
        self.score.as_ref().map_or(0, Score::net)
    }
    pub fn evaluated(&self) -> bool {
        self.score.as_ref().is_some_and(|score| {
            score.revision == self.revision()
                && score.tasks == score.receipts.len()
                && score.tasks == 3
                && score.tasks >= score.fixed.saturating_add(score.broken)
                && crate::work_pm_v2::skill_card::beneficial(score.fixed, score.broken)
                && (self.retention.is_some() || self.retention_runs.is_empty())
                && self.retention.as_ref().is_none_or(|plan| {
                    plan.schema == 1
                        && plan.started
                        && (1..=3).contains(&plan.rounds)
                        && !plan.required.is_empty()
                        && self.retention_runs.len() == usize::from(plan.rounds)
                        && self.retention_runs.first() == Some(score)
                        && self.retention_runs.iter().all(|run| {
                            run.revision == self.revision()
                                && run.tasks == 3
                                && run.receipts.len() == 3
                                && crate::work_pm_v2::skill_card::beneficial(run.fixed, run.broken)
                                && run.pairs.len() == plan.cases.len()
                                && run
                                    .pairs
                                    .iter()
                                    .filter(|p| !p.baseline && p.candidate)
                                    .count()
                                    == run.fixed
                                && run
                                    .pairs
                                    .iter()
                                    .filter(|p| p.baseline && !p.candidate)
                                    .count()
                                    == run.broken
                                && run
                                    .pairs
                                    .iter()
                                    .zip(&run.receipts)
                                    .all(|(pair, receipt)| &pair.receipt == receipt)
                                && plan.cases.iter().all(|(id, _)| {
                                    run.pairs.iter().filter(|p| &p.task == id).count() == 1
                                })
                                && plan.required.iter().all(|id| {
                                    run.pairs.iter().filter(|p| &p.task == id).count() == 1
                                        && run.pairs.iter().any(|p| {
                                            &p.task == id && p.candidate && !p.receipt.is_empty()
                                        })
                                })
                        })
                })
        })
    }
    fn approved(&self) -> bool {
        self.status == Status::Approved
            && self.evaluated()
            && self.confirmation.as_deref() == Some(self.revision().as_str())
    }
}

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Board {
    /// Absent means the legacy format. Version 1 adds frozen retention batches.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub schema: Option<u8>,
    pub observations: Vec<Proof>,
    pub versions: Vec<Version>,
    next: u64,
}

impl Board {
    pub fn get(&self, id: u64) -> Result<&Version, String> {
        self.versions
            .iter()
            .find(|v| v.id == id)
            .ok_or_else(|| "没有这条技能修订。".into())
    }
    pub fn edit(&mut self, id: u64) -> Result<&mut Version, String> {
        self.versions
            .iter_mut()
            .find(|v| v.id == id)
            .ok_or_else(|| "没有这条技能修订。".into())
    }
    pub fn best(&self, entry: Entry, binding: &Binding) -> Option<&Version> {
        self.versions
            .iter()
            .filter(|v| v.entry == entry && v.effective_binding() == binding && v.approved())
            .max_by_key(|v| (v.net(), std::cmp::Reverse(v.id)))
    }
    /// 找一条同依赖、仅思考档位不同的已批准版本，作为当前档位独立复测的来源。
    /// 旧记录（未知档位）也可以作为来源，但它本身不会被当作已验证。
    pub fn tier_source(&self, entry: Entry, binding: &Binding) -> Option<&Version> {
        self.versions
            .iter()
            .filter(|v| {
                v.entry == entry
                    && v.approved()
                    && v.origin.len() == 3
                    && v.effective_binding().same_dependencies(binding)
                    && v.effective_binding().thinking != binding.thinking
            })
            .max_by_key(|v| (v.net(), std::cmp::Reverse(v.id)))
    }
    pub fn active(&self, binding: &Binding) -> Vec<(Revision, bool)> {
        [Entry::Team, Entry::Package, Entry::Flow, Entry::Change]
            .into_iter()
            .filter_map(|entry| self.best(entry, binding))
            .map(|v| (v.entry.update(), v.binding.detailed))
            .collect()
    }

    pub fn observe(&mut self, proof: Proof, binding: &Binding) {
        if self
            .observations
            .iter()
            .any(|p| p.work == proof.work && p.run == proof.run)
        {
            return;
        }
        if let Some(id) = self.best(proof.entry, binding).map(|v| v.id)
            && let Ok(version) = self.edit(id)
        {
            if proof.passed {
                version.failures = 0;
                version.successful.push(proof.clone());
                if version.successful.len() > 12 {
                    version.successful.remove(0);
                }
            } else {
                version.failures = version.failures.saturating_add(1);
                if version.failures >= RETIRE_AFTER_CONSECUTIVE_FAILURES {
                    version.status = Status::Retired;
                    version.review = Some("连续两次独立验收失败，已自动退回上一版。".into());
                }
            }
        }
        let entry = proof.entry;
        let passed = proof.passed;
        self.observations.push(proof);
        if self.observations.len() > 200 {
            self.observations.remove(0);
        }
        if passed || self.best(entry, binding).is_some() {
            return;
        }
        let mut distinct = std::collections::BTreeSet::new();
        let origin: Vec<_> = self
            .observations
            .iter()
            .rev()
            .filter(|p| p.entry == entry && !p.passed)
            .filter(|p| {
                !self
                    .versions
                    .iter()
                    .any(|v| v.binding == *binding && v.origin.contains(p))
            })
            .filter(|p| distinct.insert(p.work.clone()))
            .take(3)
            .cloned()
            .collect();
        if origin.len() == 3 {
            self.propose(entry, origin, binding, None);
        }
    }

    pub fn propose(
        &mut self,
        entry: Entry,
        origin: Vec<Proof>,
        binding: &Binding,
        reason: Option<String>,
    ) -> bool {
        if self
            .versions
            .iter()
            .any(|v| v.entry == entry && v.binding == *binding && v.status == Status::Candidate)
        {
            return false;
        }
        if self.versions.len() >= MAX_REPO_SKILL_CARDS {
            let Some(i) = self
                .versions
                .iter()
                .position(|v| v.status == Status::Retired)
            else {
                return false;
            };
            self.versions.remove(i);
        }
        self.next = self.next.saturating_add(1);
        self.versions.push(Version {
            id: self.next,
            entry,
            origin,
            binding: binding.clone(),
            reviewed_binding: None,
            status: Status::Candidate,
            score: None,
            trial_started: false,
            retention: None,
            retention_runs: Vec::new(),
            confirmation: None,
            successful: Vec::new(),
            failures: 0,
            review: reason,
        });
        true
    }

    /// 当前档位还没有生效版本时，从同依赖、仅档位不同的已批准版本（或档位
    /// 未知的旧记录）沿用来源，为当前档位提出一个待独立复测的候选。
    /// 原批准记录保持不变，切回原档位仍可直接使用。
    fn propose_tier_candidates(&mut self, current: &Binding) -> bool {
        let mut changed = false;
        for entry in [Entry::Team, Entry::Package, Entry::Flow, Entry::Change] {
            if self.best(entry, current).is_some() {
                continue;
            }
            let Some((source_id, origin, plan)) = self
                .tier_source(entry, current)
                .map(|source| (source.id, source.origin.clone(), source.retention.clone()))
            else {
                continue;
            };
            let reason = format!(
                "{} 待验证：沿用 v{source_id} 的来源，当前先用内置规则，通过当前档位独立复测后再批准。",
                current.tier_label()
            );
            if self.propose(entry, origin, current, Some(reason)) {
                if let Some(mut plan) = plan {
                    plan.started = false;
                    self.versions
                        .last_mut()
                        .expect("proposal creates a version")
                        .retention = Some(plan);
                }
                changed = true;
            }
        }
        changed
    }

    /// 应用当前依赖：模型、端点、版本或工具表变化仍按原流程转入待复核；
    /// 只换了思考档位时保留原批准记录，并为当前档位准备独立复测的候选。
    pub fn prepare(&mut self, current: &Binding) -> bool {
        let invalidated = self.invalidate(current);
        let proposed = self.propose_tier_candidates(current);
        invalidated || proposed
    }

    pub fn approve(&mut self, id: u64, binding: &Binding) -> Result<(), String> {
        let version = self.edit(id)?;
        if version.status != Status::Candidate
            || &version.binding != binding
            || !version.evaluated()
        {
            return Err(
                "候选必须在当前依赖下通过独立的留出验证，至少修好两项且净改善为正。".into(),
            );
        }
        version.confirmation = Some(version.revision());
        version.status = Status::Approved;
        // 档位待验证的说明在独立通过后不再适用，避免列表继续显示“待验证”。
        if version
            .review
            .as_deref()
            .is_some_and(|note| note.contains("待验证"))
        {
            version.review = None;
        }
        Ok(())
    }

    pub fn rollback(&mut self, id: u64) -> Result<(), String> {
        let version = self.edit(id)?;
        if !matches!(version.status, Status::Approved | Status::Review) {
            return Err("只有已批准的版本可以回滚。".into());
        }
        version.status = Status::Retired;
        version.review = Some("用户回滚".into());
        Ok(())
    }
}
