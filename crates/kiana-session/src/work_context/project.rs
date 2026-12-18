//! Project PM decisions describe intent. Only a matching Work run can establish progress.

use super::*;
use crate::subagent::work_store::WorkLifecycle;

/// Planner classification only. Never treat it as approval or as proof that
/// an external dependency has actually failed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ProjectBlocker {
    Authority,
    Scope,
    Dependency,
    Budget,
    Evidence,
    #[default]
    Other,
}

impl ProjectBlocker {
    pub fn label(self) -> &'static str {
        match self {
            Self::Authority => "需确认权限",
            Self::Scope => "需确认范围",
            Self::Dependency => "需协调依赖",
            Self::Budget => "需确认预算",
            Self::Evidence => "需补验收依据",
            Self::Other => "需用户决策",
        }
    }
}

/// A data-only handoff. Neither Worker output nor tool arguments enter Home.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ProjectReport {
    pub phase: u64,
    pub blocker: Option<ProjectBlocker>,
    pub lead_tokens: Option<u64>,
    pub planning_revision: Option<String>,
    pub milestones: u64,
    pub action: &'static str,
    pub worker_status: &'static str,
    pub checks: &'static str,
    pub verification: &'static str,
    pub evidence: usize,
    pub next_phase: u64,
}

impl ProjectReport {
    pub(crate) fn render(&self) -> String {
        let mut text = format!(
            "project_pm phase={} action={} milestones={} worker={} checks={} verification={} evidence={} next_phase={}",
            self.phase,
            self.action,
            self.milestones,
            self.worker_status,
            self.checks,
            self.verification,
            self.evidence,
            self.next_phase
        );
        if let Some(blocker) = self.blocker {
            text.push_str(&format!(" blocker={}", blocker.label()));
        }
        if let Some(tokens) = self.lead_tokens {
            text.push_str(&format!(" lead_tokens={tokens}"));
        }
        text
    }
}

/// Read each project's newest *decision*. Delayed terminal notifications from
/// older runs must never replace a more recent dispatch or escalation.
pub(crate) fn project_report(
    manager: &SessionManager,
    header: &WorkHeader,
) -> Option<ProjectReport> {
    let (_, lead) = latest_decision(manager, header)?;
    Some(from_decision(lead, header))
}

fn latest_decision<'a>(
    manager: &'a SessionManager,
    header: &WorkHeader,
) -> Option<(&'a str, &'a JsonValue)> {
    let owner = manager.get_session_id();
    if !header.is_writable_by(owner) {
        return None;
    }
    let pm_id = format!("project-pm:{}", header.work_uid);
    work_branch_rev(manager).find_map(|entry| {
        let SessionEntry::Custom(custom) = entry else {
            return None;
        };
        if custom.custom_type != crate::subagent::task_tool::PROJECT_ENTRY {
            return None;
        }
        let data = custom.data.as_ref()?;
        (data["role"] == "project_pm"
            && data["owner"] == owner
            && data["workUid"] == header.work_uid
            && data["workId"] == header.work_id.0
            && data["projectPmId"] == pm_id
            && matches!(data["action"].as_str(), Some("dispatch" | "escalate"))
            && data["revision"]
                .as_u64()
                .is_some_and(|r| r <= header.revision))
        .then_some((entry.id(), data))
    })
}

pub(crate) const ANSWER_ENTRY: &str = "kiana.work.project-clarification.v1";

/// Only the originating project can read the question or answer. The entry
/// identity changes even if the planner asks the same question twice.
pub(crate) fn open_question(
    manager: &SessionManager,
    header: &WorkHeader,
) -> Option<(String, String)> {
    let (entry_id, lead) = latest_decision(manager, header)?;
    if lead["action"] != "escalate" || lead["revision"] != header.revision {
        return None;
    }
    let basis = serde_json::json!(["project-clarification:1", entry_id, lead]);
    let digest =
        crate::subagent::result::sha256_hex(kiana_json::stringify_native(&basis).as_bytes());
    let key = &digest[..24];
    let answered = work_branch_rev(manager)
        .take_while(|e| e.id() != entry_id)
        .any(|entry| {
            let SessionEntry::Custom(custom) = entry else {
                return false;
            };
            custom.custom_type == ANSWER_ENTRY
                && custom.data.as_ref().is_some_and(|v| {
                    v["owner"] == manager.get_session_id()
                        && v["workUid"] == header.work_uid
                        && v["question"] == key
                })
        });
    let reason = lead["reason"].as_str()?.trim();
    (!answered && !reason.is_empty() && reason.chars().count() <= 600)
        .then(|| (key.to_owned(), reason.to_owned()))
}

fn from_decision(lead: &JsonValue, header: &WorkHeader) -> ProjectReport {
    let phase = lead["phase"].as_u64().unwrap_or(1).max(1);
    let requested = lead["verificationRequested"].as_bool().unwrap_or(false);
    let mut report = ProjectReport {
        phase,
        blocker: None,
        lead_tokens: lead["leadTokens"].as_u64(),
        planning_revision: lead["planningRevision"]
            .as_str()
            .filter(|v| crate::receipt::valid_revision(v))
            .map(str::to_owned),
        milestones: lead["milestones"].as_u64().unwrap_or(0),
        action: "dispatch",
        worker_status: "pending",
        checks: "missing",
        verification: if requested {
            "unverified"
        } else {
            "not_requested"
        },
        evidence: 0,
        next_phase: phase,
    };
    if lead["action"] == "escalate" {
        report.action = "escalate";
        report.blocker = Some(serde_json::from_value(lead["category"].clone()).unwrap_or_default());
        report.worker_status = "not_started";
        return report;
    }
    let Some(run) = bound_run(lead, header) else {
        return report;
    };
    let Some(result) = run.terminal_result() else {
        report.worker_status = "running";
        return report;
    };
    if result.work_id != header.work_id || result.run_id.as_ref() != Some(&run.run_id) {
        return report;
    }
    report.action = "worker_result";
    report.worker_status = result.terminal.status();
    report.evidence = result.evidence.len();
    let checks = result.acceptance.as_ref().map(|a| &a.report);
    report.checks = checks.map_or("missing", |a| a.status.as_str());
    // Lifecycle verdicts apply only to the current tip. User overrides and
    // inconclusive checks are visible but never count as independent proof.
    let tip = header.tip_run().is_some_and(|tip| tip.run_id == run.run_id);
    if tip {
        report.verification = match header.state {
            WorkLifecycle::Accepted => "accepted",
            WorkLifecycle::Rejected => "rejected",
            WorkLifecycle::UserAcceptedUnverified => "user_accepted_unverified",
            WorkLifecycle::NeedsManualReconciliation => "reconcile",
            _ => report.verification,
        };
    }
    if tip
        && report.worker_status == "success"
        && checks.is_some_and(|a| a.all_hold())
        && (report.verification == "accepted"
            || (!requested && report.verification == "not_requested"))
    {
        report.next_phase = phase.saturating_add(1);
    }
    report
}

fn bound_run<'a>(lead: &JsonValue, header: &'a WorkHeader) -> Option<&'a WorkRecord> {
    let run_id = lead["runId"].as_str()?;
    let worker = lead["workerSessionId"].as_str()?;
    let run = header.runs.get(run_id)?;
    (run.work_id == header.work_id
        && run.run_id.0 == run_id
        && run.parent_session_id == header.owner_conversation_id
        && run.worker_session_ids.iter().any(|id| id == worker)
        && lead["taskId"]
            .as_str()
            .is_none_or(|id| Some(id) == run.background_task_id.as_deref()))
    .then_some(run)
}
