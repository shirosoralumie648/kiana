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
}
impl Score {
    pub fn net(&self) -> usize {
        self.fixed.saturating_sub(self.broken)
    }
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
        digest(&json!([self.id, self.origin, self.binding, self.rule()]))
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
    ) {
        if self
            .versions
            .iter()
            .any(|v| v.entry == entry && v.binding == *binding && v.status == Status::Candidate)
        {
            return;
        }
        if self.versions.len() >= MAX_REPO_SKILL_CARDS {
            let Some(i) = self
                .versions
                .iter()
                .position(|v| v.status == Status::Retired)
            else {
                return;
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
            confirmation: None,
            successful: Vec::new(),
            failures: 0,
            review: reason,
        });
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
