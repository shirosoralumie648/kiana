//! Local, opt-in handoffs from a Personal PM desk to registered projects.
//!
//! A ticket requests work. It grants no access and is never a substitute for
//! the receiving project's own Work ledger. Only a local user in that project
//! may claim it, and no retry can implicitly repeat an interrupted run.

use super::*;
use crate::subagent::result::sha256_hex;
use std::collections::{BTreeMap, BTreeSet};

pub mod approvals;
mod cards;
mod opinions;
mod receipt_history;
use receipt_history::HistoricalReceipt;
mod origin;
pub(crate) use origin::{Quote, capture, message_time, task_text};
pub(crate) mod plan;
pub(crate) use cards::check_proposal;
pub use cards::{CardEditError, ConfirmedDispatch, DispatchCard};
mod activity;
mod locations;
mod relay;
pub(crate) use activity::acknowledge;
pub use locations::terminal_location;
pub use relay::{DeviceScope, enqueue_relay};
mod teams;
pub(crate) use teams::{
    AssignedTicket, ProjectState, TeamAssignment, cancel_team, enqueue_team, poll_team, team_pin,
    trigger_events,
};
mod charter;
pub use charter::{project_charter, revise_charter};
mod checks;
mod coverage;
mod dependencies;
mod execution;
mod follow_up;
pub use follow_up::{
    FOLLOW_UP_ACK_WAIT, wait_for_follow_up_ack, wait_for_follow_up_ack_async,
    wait_for_follow_up_ack_in,
};
mod tool_progress;
pub use dependencies::{BatchStep, ProjectLink, project_link, review_batch};
mod site;
pub use site::{SiteCheck, SiteReport, report_site};
mod sources;
pub use sources::{UPSTREAM_REVIEW, source_projects};
mod planning;
pub(crate) use planning::planning_context;
mod projection;
mod run_receipt;
pub use run_receipt::{
    AcceptanceRecord, AttemptRecord, Conclusion, DeliveryRecord, EventRecord, EvidenceRef,
    FinalReport, InterruptionRecord, RunReceipt, RunReceiptRecorder, SelectionRecord, TicketChange,
    TicketRecord, Totals, UsageRecord, UsageStatus,
};
mod auto;
pub use auto::{apply_boundary, rework};
mod pr_watch;
mod ticket_watch;
pub(crate) use execution::decision;
pub use execution::{
    HandoffReplyUnavailable, ProjectQuestion, ProjectReply, answer_decision,
    answer_decision_with_sources, project_handoff_reply, project_reply, reconcile, review,
    review_decision, take, take_reviewed, take_reviewed_with_sources,
};
pub use pr_watch::{PrWatchError, PrWatchNotice, PrWatchRefresh};
pub(crate) use pr_watch::{
    command as pr_watch_command, dismiss as dismiss_pr_watch, refresh as refresh_pr_watches,
    review as review_pr_watch,
};
pub(crate) use projection::{
    DeskTopic, DeskView, OfferBook, desk_attachment, desk_root, desk_scope,
};
pub(crate) use projection::{desk_summary, local_brief, overview};
pub use projection::{inspect, inspect_filtered};
pub(crate) use ticket_watch::refresh_ticket_unlocks;
pub use ticket_watch::{
    TicketAcceptedVersion, TicketUnlockGroup, TicketUnlockNotice, poll_ticket_unlocks,
    review_ticket_unlock, ticket_watch_command, watch_ticket,
};

const MAX_BYTES: u64 = 4 * 1024 * 1024;
const MAX_PROJECTS: usize = 64;
const MAX_TICKETS: usize = 256;
const VERSION: u32 = 10;
type Result<T> = std::result::Result<T, String>;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Portfolio {
    version: u32,
    profile: String,
    projects: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    charters: BTreeMap<String, charter::Charter>,
    tickets: Vec<Ticket>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    activity: BTreeMap<String, activity::Activity>,
    // Keep only content-bound IDs when the bounded ticket history rotates.
    // Absence is legal only in a pre-v4 file.
    consumed_offers: Option<BTreeSet<String>>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    ticket_watches: BTreeMap<String, ticket_watch::Watch>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Ticket {
    id: String,
    project: String,
    binding: String,
    created_at_ms: u64,
    updated_at_ms: u64,
    objective: String,
    acceptance_criteria: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    objective_item: Option<opinions::Item>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    check_items: Vec<opinions::Item>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    opinions: Vec<opinions::Opinion>,
    // Verbatim user quotes, redacted and never paraphrased.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    origin: Vec<Quote>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    delivery: Option<plan::Delivery>,
    // References are local, append-only, and always point to older tickets.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    after: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    charter: Option<charter::Stamp>,
    #[serde(skip)]
    outdated: bool,
    state: State,
    // Private correlation only, never a receipt. A planner can still
    // escalate before the reserved Run has been created in the Work store.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    reserved_run_id: Option<String>,
    receipt: Option<Receipt>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    receipt_history: Vec<HistoricalReceipt>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    site_check: Option<SiteCheck>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    assignment: Option<TeamAssignment>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    device: Option<DeviceScope>,
}

use kiana_pm_core::State;

/// The automatic receipt contains only ledger fields. Any display of a
/// Worker answer requires a separate, explicit read from the project.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Receipt {
    work_id: i64,
    work_uid: String,
    run_id: Option<String>,
    lifecycle: String,
    evidence: usize,
    phase: Option<u64>,
    // Version 1 receipts have no detail. Never invent worker activity or
    // infer a pass from an evidence count during migration.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    progress: Option<Progress>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Progress {
    revision: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    workspace_revision: Option<String>,
    milestones: Option<u64>,
    escalated: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    blocker: Option<crate::work_context::ProjectBlocker>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    lead_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    planning_revision: Option<String>,
    worker_status: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    stop_reason: Option<crate::subagent::SubagentStopReason>,
    checks: Option<crate::acceptance::AcceptanceStatus>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    check_results: Vec<checks::CheckResult>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    prohibitions: Vec<crate::work_d0::control::protection::Finding>,
    worker_tokens: Option<u64>,
    tool_calls: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    operations: Option<activity::Operations>,
    // 失败原因只记录固定类别，不记录上游原始报错。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    reason_code: Option<String>,
}

impl Receipt {
    fn valid(&self, criteria_count: usize) -> bool {
        use crate::subagent::work_store::WorkLifecycle;
        self.work_id > 0
            && valid_text(&self.work_uid, 128)
            && self.run_id.as_ref().is_none_or(|id| valid_text(id, 128))
            && WorkLifecycle::parse(&self.lifecycle).is_some_and(|s| s.as_str() == self.lifecycle)
            && self.progress.as_ref().is_none_or(|p| {
                p.operations.as_ref().is_none_or(|o| o.valid(self.evidence))
                    && p.reason_code
                        .as_deref()
                        .is_none_or(kiana_pm_core::reasons::is_known)
                    && p.workspace_revision
                        .as_deref()
                        .is_none_or(crate::receipt::valid_revision)
                    && p.planning_revision
                        .as_deref()
                        .is_none_or(crate::receipt::valid_revision)
                    && (p.escalated || p.blocker.is_none())
                    && (p.stop_reason.is_none()
                        || self.run_id.is_some() && p.worker_status.as_deref() == Some("failed"))
                    && (p.check_results.is_empty()
                        || (self.run_id.is_some()
                            && checks::consistent(&p.check_results, criteria_count, p.checks)))
                    && p.prohibitions.iter().all(|f| {
                        self.run_id.is_some()
                            && f.intent > 0
                            && f.clause_id
                                .as_str()
                                .strip_prefix("must-not-")
                                .is_some_and(|n| n.parse::<u32>().is_ok_and(|n| n > 0))
                    })
                    && p.milestones.is_none_or(|n| n <= 6)
                    && p.worker_status.as_deref().is_none_or(|s| {
                        matches!(
                            s,
                            "running"
                                | "success"
                                | "failed"
                                | "suspended"
                                | "cancelled"
                                | "timed_out"
                                | "skipped"
                        )
                    })
            })
    }
}

fn error(e: impl std::fmt::Display) -> String {
    e.to_string()
}

pub(crate) use kiana_pm_core::{valid_alias, validate_brief};

fn valid_text(value: &str, limit: usize) -> bool {
    !value.trim().is_empty()
        && value.len() <= limit
        && !value
            .chars()
            .any(|c| c.is_control() && c != '\n' && c != '\t')
}

/// An alias identifies a directory on this device. A recycled path must be
/// registered again. No raw filesystem paths are kept in the portfolio.
fn binding(cwd: &Path) -> Result<String> {
    let path = cwd.canonicalize().map_err(error)?;
    let metadata = path.metadata().map_err(error)?;
    if !metadata.is_dir() {
        return Err("Expected a project directory.".into());
    }
    let location = path.to_str().ok_or("Expected a UTF-8 project directory.")?;
    #[cfg(unix)]
    let identity = {
        use std::os::unix::fs::MetadataExt;
        format!("{location}\0{}\0{}", metadata.dev(), metadata.ino())
    };
    #[cfg(not(unix))]
    let identity = format!("{location}\0{:?}", metadata.created().ok());
    Ok(sha256_hex(identity.as_bytes()))
}

fn valid_offer(id: &str) -> bool {
    uuid::Uuid::parse_str(id).is_ok_and(|uuid| !uuid.is_nil() && uuid.to_string() == id)
}

fn read(root: &Path, owner: &str) -> Result<Portfolio> {
    let path = directory(root).join("portfolio.json");
    let data = match private_bytes(&path, MAX_BYTES) {
        Ok(bytes) => bytes,
        Err(err) if err.kind() == io::ErrorKind::NotFound => {
            return Ok(Portfolio {
                version: origin::VERSION,
                profile: owner.into(),
                projects: BTreeMap::new(),
                charters: BTreeMap::new(),
                tickets: vec![],
                activity: BTreeMap::new(),
                consumed_offers: Some(BTreeSet::new()),
                ticket_watches: BTreeMap::new(),
            });
        }
        Err(err) => return Err(error(err)),
    };
    let mut state: Portfolio = serde_json::from_slice(&data).map_err(error)?;
    // Upgrade only in memory during reads. The next successful locked
    // mutation atomically writes the current version (v8 adds origin quotes), leaving legacy receipts without progress.
    if state.version == 1
        && state
            .tickets
            .iter()
            .all(|t| t.after.is_empty() && t.receipt.as_ref().is_none_or(|r| r.progress.is_none()))
    {
        state.version = 2;
    }
    if state.version == 2
        && state.charters.is_empty()
        && state.tickets.iter().all(|t| t.charter.is_none())
    {
        state.version = 3;
    }
    if state.version == 3 && state.consumed_offers.is_none() {
        // Older files did not distinguish local tickets from imported ones.
        state.consumed_offers = Some(state.tickets.iter().map(|t| t.id.clone()).collect());
        state.version = 4;
    }
    if state.version == 4
        && state.tickets.iter().all(|t| {
            t.site_check.is_none()
                && t.receipt
                    .as_ref()
                    .and_then(|r| r.progress.as_ref())
                    .is_none_or(|p| p.check_results.is_empty() && p.stop_reason.is_none())
        })
    {
        state.version = origin::VERSION;
    }
    validate(&state, owner)?;
    charter::classify(&mut state)?;
    site::invalidate(&mut state);
    activity::sync(&mut state, None);
    Ok(state)
}

fn validate(state: &Portfolio, owner: &str) -> Result<()> {
    let mut ids = std::collections::HashSet::new();
    let mut history_ids = std::collections::HashSet::new();
    if state.profile != owner
        || state.version < 5
        || state.version > VERSION
        || !activity::valid(&state)
        || !ticket_watch::valid(&state)
        || state
            .consumed_offers
            .as_ref()
            .is_none_or(|ids| ids.iter().any(|id| !valid_offer(id)))
        || state.projects.len() > MAX_PROJECTS
        || state.tickets.len() > MAX_TICKETS
        || state.projects.keys().any(|alias| !valid_alias(alias))
        || state.tickets.iter().any(|t| {
            !valid_alias(&t.project)
                || t.device
                    .is_some_and(|scope| !scope.valid() || t.assignment.is_some())
                || t.assignment
                    .as_ref()
                    .is_some_and(|a| state.version < teams::VERSION || !a.valid())
                || !dependencies::valid_after(&t.after, |id| ids.contains(id))
                || !ids.insert(t.id.as_str())
                || !receipt_history::valid(t, state.version, &mut history_ids)
                || t.receipt.as_ref().is_some_and(|r| {
                    !r.valid(t.acceptance_criteria.len())
                        || state.version < activity::VERSION
                            && r.progress.as_ref().is_some_and(|p| p.operations.is_some())
                })
                || t.site_check.is_some_and(|check| !check.valid(t))
                || t.reserved_run_id.as_deref().is_some_and(|id| {
                    t.state != State::Running
                        || id
                            .strip_prefix("run-")
                            .and_then(|raw| uuid::Uuid::parse_str(raw).ok())
                            .is_none_or(|uuid| uuid.is_nil())
                        || t.receipt.as_ref().is_some_and(|r| r.run_id.is_some())
                })
                || (t.state.active() && state.projects.get(&t.project) != Some(&t.binding))
                || (t.state == State::Accepted
                    && !t
                        .receipt
                        .as_ref()
                        .is_some_and(|r| r.run_id.is_some() && r.lifecycle == "accepted"))
                || uuid::Uuid::parse_str(&t.id).is_err()
                || validate_brief(&t.objective, &t.acceptance_criteria).is_err()
                || (!t.origin.is_empty() && state.version < origin::VERSION)
                || (t.objective_item.is_some()
                    && (state.version < opinions::VERSION
                        || !opinions::valid(
                            t.objective_item.as_ref(),
                            &t.objective,
                            &t.check_items,
                            &t.opinions,
                            &t.acceptance_criteria,
                        )))
                || (t.objective_item.is_none()
                    && (!t.check_items.is_empty() || !t.opinions.is_empty()))
                || !t.origin.iter().all(Quote::valid)
                || t.delivery.as_ref().is_some_and(|d| !d.valid())
        })
    {
        return Err("Personal PM portfolio is invalid or belongs to another profile.".into());
    }
    Ok(())
}

/// Serialize the entire read-modify-write. The lock is always released before
/// waiting for a model or invoking an Agent.
fn update<T>(root: &Path, f: impl FnOnce(&mut Portfolio) -> Result<T>) -> Result<T> {
    let owner = load(root)
        .map_err(error)?
        .ok_or("Open your Personal PM first.")?;
    let dir = directory(root);
    let _lock = FileLock::acquire_with_timeout(dir.join("portfolio.lock"), Duration::from_secs(5))
        .map_err(error)?;
    let mut state = read(root, &owner.profile_id)?;
    let previous = state
        .tickets
        .iter()
        .map(|t| (t.id.clone(), t.state))
        .collect();
    let result = f(&mut state)?;
    if state.tickets.iter().any(|t| !t.receipt_history.is_empty()) {
        state.version = state.version.max(10);
    }
    activity::sync(&mut state, Some(&previous));
    charter::classify(&mut state)?;
    site::invalidate(&mut state);
    ticket_watch::observe(&mut state);
    validate(&state, &owner.profile_id)?;
    let data = private_json(&state).map_err(error)?;
    if data.len() as u64 > MAX_BYTES {
        return Err("Personal PM portfolio limit reached.".into());
    }
    write_atomic(&dir.join("portfolio.json"), &data, AtomicWriteMode::Private).map_err(error)?;
    Ok(result)
}

/// Explicit local registration permits a project to receive reviewed briefs.
/// It cannot expand permissions, set trust, or grant unattended execution.
pub fn link(root: &Path, cwd: &Path, alias: &str) -> Result<()> {
    if !valid_alias(alias) {
        return Err("Use a short project name with letters, digits, dashes or underscores.".into());
    }
    if root
        .join("personal-workspace")
        .canonicalize()
        .ok()
        .as_deref()
        == Some(cwd.canonicalize().map_err(error)?.as_path())
    {
        return Err("Register an execution project outside the Personal PM desk.".into());
    }
    let id = binding(cwd)?;
    prepare(root).map_err(error)?;
    update(root, |state| {
        if let Some(existing) = state.projects.get(alias) {
            return if existing == &id {
                locations::remember(root, state, alias, Some(cwd))
            } else {
                Err("Project name already registered elsewhere.".into())
            };
        }
        if state.projects.len() >= MAX_PROJECTS || state.projects.values().any(|value| value == &id)
        {
            return Err("Project is already linked or the portfolio is full.".into());
        }
        state.projects.insert(alias.into(), id);
        locations::remember(root, state, alias, Some(cwd))
    })
}

pub fn unlink(root: &Path, cwd: &Path, alias: &str) -> Result<()> {
    let target = binding(cwd)?;
    update(root, |state| {
        if state.projects.get(alias) != Some(&target) {
            return Err("Project is not linked to this directory.".into());
        }
        if state
            .tickets
            .iter()
            .any(|ticket| ticket.project == alias && ticket.state.active())
        {
            return Err("A queued or running handoff still targets this project.".into());
        }
        state.charters.remove(alias);
        state.projects.remove(alias);
        locations::remember(root, state, alias, None)
    })
}

/// Pending duplicates coalesce even when a provider retries with a new tool ID.
pub fn enqueue(root: &Path, alias: &str, objective: &str, checks: Vec<String>) -> Result<String> {
    enqueue_after(root, alias, objective, checks, Vec::new())
}

/// The prerequisites are immutable. A fresh ticket can depend only on
/// earlier tickets in this local profile. It cannot authorize execution.
pub fn enqueue_after(
    root: &Path,
    alias: &str,
    objective: &str,
    checks: Vec<String>,
    after: Vec<String>,
) -> Result<String> {
    queue(root, alias, objective, checks, None, after, None)
}

fn dispatch_target(
    state: &Portfolio,
    alias: &str,
    after: &[String],
    view: Option<&DeskView>,
) -> Result<String> {
    if let Some(view) = view {
        projection::check_dispatch(state, view, alias)?;
    }
    if !dependencies::valid_after(after, |id| {
        state.tickets.iter().any(|t| {
            t.id == id
                && !t.outdated
                && state.projects.get(&t.project) == Some(&t.binding)
                && !matches!(t.state, State::Cancelled | State::Failed)
        })
    }) {
        return Err("Use up to eight distinct previous handoff IDs from linked projects. Cancelled and failed handoffs cannot be prerequisites.".into());
    }
    state
        .projects
        .get(alias)
        .cloned()
        .ok_or_else(|| "Unknown project. Register it locally with kiana work link.".to_owned())
}

pub(crate) fn preview_dispatch(
    root: &Path,
    alias: &str,
    after: &[String],
    view: &DeskView,
) -> Result<()> {
    let state = projection::snapshot(root)?;
    dispatch_target(&state, alias, after, Some(view)).map(|_| ())
}

/// A user-reviewed remote request has a stable, content-bound local ID.
/// Receiving the same message again must not reopen a completed handoff.
pub(crate) fn queue(
    root: &Path,
    alias: &str,
    objective: &str,
    checks: Vec<String>,
    incoming: Option<&str>,
    after: Vec<String>,
    view: Option<&DeskView>,
) -> Result<String> {
    queue_request(
        root,
        Request {
            alias,
            objective,
            checks,
            incoming,
            after,
            view,
            team: None,
            delivery: None,
            device: None,
            origin: Vec::new(),
        },
    )
}

mod queue;
use queue::{Request, queue_request};

pub fn cancel(root: &Path, id: &str) -> Result<()> {
    update(root, |state| {
        let ticket = state
            .tickets
            .iter_mut()
            .find(|t| t.id == id)
            .ok_or("Unknown handoff.")?;
        if ticket.state != State::Queued {
            return Err("Only queued handoffs can be cancelled here. Running work is managed by the project.".into());
        }
        ticket.state = State::Cancelled;
        ticket.updated_at_ms = timestamp();
        Ok(())
    })
}

#[cfg(test)]
pub(crate) mod replay;
