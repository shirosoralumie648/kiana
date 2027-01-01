//! A confirmed `protect-file:` clause describes a final-state invariant.
//! Only the host captures the initial file state. Never recreate a missing
//! baseline during verification or use a rejected candidate as a new baseline.
use super::WorkControl;
use crate::subagent::work_store::{WorkHeader, WorkRecord};
use crate::work_d0::intent::{GoalContract, IntentChange, IntentEdit};
use crate::work_d0::types::{ClauseId, CommitError, ConfirmationRef, Digest};
use crate::work_ops::{CheckCriterion, CheckWorkReport};
use crate::work_pm_v2::peek::{PeekError, WorkspaceRoot};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    io::{ErrorKind, Read},
    path::Path,
};

mod tests_scope;
pub(crate) const TEST_FILES: &str = "protect-tests:v1";
const PREFIX: &str = "protect-file:";
const LIMIT: u64 = 1024 * 1024;
const MAX_PROTECTED: usize = 16;

#[derive(Debug, PartialEq, Eq, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
enum FileState {
    Absent,
    Present(Digest),
    // Older snapshots have no test tree. Never reconstruct it after admission.
    TestsV1(BTreeMap<String, Digest>),
    Unknown,
}

#[derive(Debug, PartialEq, Eq, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Baseline {
    path: String,
    introduced_at: u64,
    state: FileState,
}

#[derive(Debug, PartialEq, Eq, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Protection {
    project: Digest,
    intent: u64,
    files: BTreeMap<ClauseId, Baseline>,
}

/// Validate the portable path before it enters a contract or an OS call.
/// Use the same handle-based opener as source peeks for both observations.
pub fn clause(path: &str) -> Result<String, String> {
    if path.len() > 360
        || path.contains(['\\', ':'])
        || path.chars().any(char::is_control)
        || path.split('/').any(|s| {
            matches!(s, "" | "." | "..")
                || s.trim() != s
                || s.ends_with('.')
                || s.eq_ignore_ascii_case(".git")
        })
    {
        return Err("请用项目相对文件路径，例如 --protect config.toml。".to_owned());
    }
    Ok(format!("{PREFIX}{path}"))
}

fn project(path: &Path) -> Digest {
    Digest::from_bytes(crate::receipt::canonical_workdir(path).as_bytes())
}

fn observe(root: Option<&WorkspaceRoot>, path: &str) -> FileState {
    use FileState::*;
    let Some(root) = root else { return Unknown };
    if clause(path).is_err() {
        return Unknown;
    }
    let file = match root.open_file(Path::new(path)) {
        Ok((_, file)) => file,
        Err(PeekError::Io(e)) if e.kind() == ErrorKind::NotFound => return Absent,
        Err(_) => return Unknown,
    };
    let mut bytes = Vec::new();
    match file.take(LIMIT + 1).read_to_end(&mut bytes) {
        Ok(len) if (len as u64) <= LIMIT => Present(Digest::from_bytes(&bytes)),
        _ => Unknown,
    }
}

pub(crate) fn prepare(goal: &GoalContract, cwd: &Path) -> Result<Option<Protection>, String> {
    let mut files = BTreeMap::new();
    for (id, item) in goal.must_not() {
        let target = item.text().strip_prefix(PREFIX);
        if let Some(path) = target {
            clause(path)?;
        }
        if let Some(path) = target.or_else(|| (item.text() == TEST_FILES).then_some(TEST_FILES)) {
            files.insert(
                id.clone(),
                Baseline {
                    path: path.into(),
                    introduced_at: item.introduced_at.0,
                    state: FileState::Unknown,
                },
            );
        }
    }
    if files.is_empty() {
        return Ok(None);
    }
    if files.len() > MAX_PROTECTED {
        return Err(format!("单项 Work 最多保护 {MAX_PROTECTED} 个文件。"));
    }
    let mut protection = Protection {
        project: project(cwd),
        intent: goal.revision().0,
        files,
    };
    // Some workflows only append a completed run. Capture before dispatch
    // even for these paths, never after the workflow has already returned.
    protection.capture(cwd);
    Ok(Some(protection))
}

impl Protection {
    fn capture(&mut self, cwd: &Path) {
        let root = (project(cwd) == self.project)
            .then(|| WorkspaceRoot::open(cwd).ok())
            .flatten();
        let mut remaining = MAX_PROTECTED - self.files.len().min(MAX_PROTECTED);
        for file in self.files.values_mut() {
            file.state = if file.path == TEST_FILES {
                let state = tests_scope::observe(cwd, root.as_ref(), remaining + 1);
                if let FileState::TestsV1(files) = &state {
                    remaining = remaining.saturating_sub(files.len().saturating_sub(1));
                }
                state
            } else {
                observe(root.as_ref(), &file.path)
            };
        }
    }
}

pub(crate) fn start(header: &mut WorkHeader, run: &WorkRecord) {
    if header.runs.is_empty()
        && !run.is_terminal()
        && let Some(p) = &mut header.control.protection
        && let Some(dir) = run.request.workdir.as_deref()
    {
        // Include edits already present when the first worker is admitted.
        p.capture(Path::new(dir));
    }
}

fn check<'a>(
    control: &'a WorkControl,
    id: &ClauseId,
    path: &str,
    introduced: u64,
) -> Option<&'a FileState> {
    let protection = control.protection.as_ref()?;
    let file = protection.files.get(id)?;
    (protection.intent == control.intent_revision
        && path == file.path
        && file.introduced_at == introduced)
        .then_some(&file.state)
}

/// Cross-project receipts carry only host-authored codes and clause IDs. They
/// never include a local digest, directory, raw file text or worker response.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Finding {
    pub clause_id: ClauseId,
    pub intent: u64,
    pub outcome: Outcome,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Outcome {
    Created,
    Deleted,
    Changed,
    Unchanged,
    MissingBaseline,
    Unavailable,
    Stale,
    Manual,
}

impl Outcome {
    pub(crate) fn result(self) -> (&'static str, &'static str, &'static str) {
        match self {
            Self::Created => ("failed", "protected_file_created", "受保护文件被新建"),
            Self::Deleted => ("failed", "protected_file_deleted", "受保护文件被删除"),
            Self::Changed => ("failed", "protected_file_changed", "受保护文件内容发生变化"),
            Self::Unchanged => (
                "holds",
                "protected_file_unchanged",
                "最终状态与开工基线一致，仅核对最终差异。",
            ),
            Self::MissingBaseline => (
                "unchecked",
                "protected_baseline_missing",
                "缺少可核实的开工基线",
            ),
            Self::Unavailable => (
                "unchecked",
                "protected_file_unavailable",
                "无法核实候选版本中的文件",
            ),
            Self::Stale => (
                "unchecked",
                "protected_intent_changed",
                "当前意图版本与约定不符",
            ),
            Self::Manual => (
                "unchecked",
                "must_not_requires_review",
                "此项禁止约定需要独立复核",
            ),
        }
    }
}

fn compare(before: Option<&FileState>, after: FileState) -> Outcome {
    use FileState::*;
    match (before, after) {
        (None | Some(Unknown), _) => Outcome::MissingBaseline,
        (_, Unknown) => Outcome::Unavailable,
        (Some(Absent), Present(_)) => Outcome::Created,
        (Some(Present(_)), Absent) => Outcome::Deleted,
        (Some(Present(a)), Present(b)) if a != &b => Outcome::Changed,
        (Some(TestsV1(_)), _) | (_, TestsV1(_)) => Outcome::Unavailable,
        _ => Outcome::Unchanged,
    }
}

/// Add separate rows to the verifier report. The ordered positive checks and
/// the worker's frozen criteria hash remain untouched.
pub(crate) fn verify(control: &WorkControl, report: &mut CheckWorkReport, current: bool) {
    let Some(goal) = control.goal_contract.as_ref() else {
        return;
    };
    if goal.must_not().is_empty() {
        return;
    }
    let root = report
        .workdir
        .as_deref()
        .filter(|dir| {
            current
                && report.workspace_revision.is_some()
                && control
                    .protection
                    .as_ref()
                    .is_some_and(|p| p.project == project(dir))
        })
        .and_then(|dir| WorkspaceRoot::open(dir).ok());
    for (id, item) in goal.must_not() {
        let mut violation = None;
        let outcome = if goal.revision().0 != control.intent_revision {
            Outcome::Stale
        } else if item.text() == TEST_FILES {
            let before = check(control, id, TEST_FILES, item.introduced_at.0);
            let (result, detail) =
                tests_scope::compare(before, report.workdir.as_deref(), root.as_ref());
            violation = detail;
            result
        } else if let Some(path) = item.text().strip_prefix(PREFIX) {
            let before = check(control, id, path, item.introduced_at.0);
            let after = if before.is_some() {
                observe(root.as_ref(), path)
            } else {
                FileState::Unknown
            };
            compare(before, after)
        } else {
            Outcome::Manual
        };
        report.prohibitions.push(Finding {
            clause_id: id.clone(),
            intent: control.intent_revision,
            outcome,
        });
        let (status, code, why) = outcome.result();
        let criterion = format!(
            "{} · 意图 v{} · {}",
            id.0,
            control.intent_revision,
            item.text()
        );
        let detail = match violation {
            Some(summary) => format!("{summary} · {criterion}"),
            None => format!("{criterion} · {why}"),
        };
        if status != "holds" {
            report
                .failures
                .push(serde_json::json!({"code":code, "detail":detail}));
        }
        report.criteria.push(CheckCriterion {
            criterion,
            status,
            code,
            detail,
        });
    }
}

/// The owner must name an active clause and the revision they actually
/// reviewed. Surviving clauses keep their original baseline, including absence.
pub(crate) fn relax(
    control: &mut WorkControl,
    lifecycle: &mut crate::work_d0::ledger::WorkLifecycleV3,
    active: bool,
    id: &str,
    revision: u64,
) -> Result<(), CommitError> {
    use crate::work_d0::ledger::WorkLifecycleV3::{Open, Rejected, Submitted};
    if active || !matches!(*lifecycle, Open | Submitted | Rejected) {
        return Err(CommitError::InvalidTransition(
            "请先等待当前运行结束。已结案的 Work 无法调整约定。".into(),
        ));
    }
    let invalid = || CommitError::InvalidTransition("请核对当前禁止条款 ID 和意图版本。".into());
    let goal = control.goal_contract.as_mut().ok_or_else(invalid)?;
    let target = ClauseId::new(id).map_err(|_| invalid())?;
    if revision != control.intent_revision
        || revision != goal.revision().0
        || !goal.must_not().contains_key(&target)
    {
        return Err(invalid());
    }
    let next = goal
        .apply_change(IntentChange {
            expected: goal.revision(),
            confirmation: ConfirmationRef::new(format!("owner:unprotect:{revision}:{id}"))
                .map_err(|_| invalid())?,
            edit: IntentEdit::Delete {
                target: target.clone(),
            },
        })
        .map_err(|_| invalid())?;
    control.intent_revision = next.0;
    if let Some(p) = &mut control.protection {
        p.files.remove(&target);
        p.intent = next.0;
    }
    control.acceptance = Default::default();
    control.acceptance.superseded = true;
    if *lifecycle == Rejected {
        *lifecycle = Submitted;
    }
    Ok(())
}

/// Allow re-checking a retained terminal run only when the intervening edits
/// were confirmed deletions of prohibitions. A different goal needs a new run.
pub(crate) fn compatible(before: &WorkControl, now: &WorkControl) -> bool {
    if before.intent_revision == now.intent_revision {
        let original = before
            .goal_contract
            .as_ref()
            .map(GoalContract::must_not)
            .filter(|m| !m.is_empty());
        let current = now
            .goal_contract
            .as_ref()
            .map(GoalContract::must_not)
            .filter(|m| !m.is_empty());
        return original == current;
    }
    let (Some(old), Some(new)) = (&before.goal_contract, &now.goal_contract) else {
        return false;
    };
    let removed = old
        .must_not()
        .keys()
        .filter(|id| !new.must_not().contains_key(*id))
        .count();
    old.revision().0 == before.intent_revision
        && new.revision().0 == now.intent_revision
        && old.clauses() == new.clauses()
        && before.objective == now.objective
        && new
            .must_not()
            .iter()
            .all(|(k, v)| old.must_not().get(k) == Some(v))
        && now.intent_revision.checked_sub(before.intent_revision) == Some(removed as u64)
}
