//! Durable approval facts and the session-side plan exit transition.

use std::sync::Weak;
use std::time::Duration;

use indexmap::IndexMap;
use kiana_agent_core::types::AgentToolError;
use kiana_config::settings::PlanMode;
use kiana_ext_api::ui::{
    ExtensionUIDialogOptions, PLAN_APPROVAL_REQUIRES_UI, PlanApprovalChoice, PlanApprovalRequest,
};
use kiana_policy::PermissionMode;
use kiana_session_core::session_manager::{SessionEntry, SessionManagerError};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use super::super::plan_state::MAX_PLAN_REVISION;
use super::super::session_thread::session_local_set;
use super::super::{
    AgentSession, AgentSessionEvent, Core, PlanStep, SessionPlanState, dispatch_local_abortable,
    lock, now_ms,
};
use super::{plan_file, tool_error};

const REQUESTED: &str = "kiana.plan.approval.requested";
const RESOLVED: &str = "kiana.plan.approval.resolved";
const REJECTED: &str = "Plan rejected; still in plan mode";
const EXITED: &str = "Exited plan mode";
const EXITED_WITH_WARNING: &str = "Exited plan mode\nWarning: plan file was not written";
const NOT_IN_PLAN: &str = "Not in plan mode.";
const PLAN_CHANGED: &str = "Plan changed while approval was pending";

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct PlanApprovalRequestFact {
    pub approval_id: String,
    pub plan_revision: u64,
    pub steps_digest: String,
    pub at_ms: i64,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct PlanApprovalResolution {
    pub approval_id: String,
    pub plan_revision: u64,
    pub decision: PlanApprovalChoice,
    pub at_ms: i64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlanApprovalStatus {
    Pending,
    Accepted(PlanApprovalChoice),
    Rejected,
    TimedOut,
}

impl PlanApprovalStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Accepted(_) => "accepted",
            Self::Rejected => "rejected",
            Self::TimedOut => "timed_out",
        }
    }

    pub fn decision(self) -> Option<PlanApprovalChoice> {
        match self {
            Self::Pending => None,
            Self::Accepted(choice) => Some(choice),
            Self::Rejected | Self::TimedOut => Some(PlanApprovalChoice::KeepPlanning),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlanApprovalFact {
    pub request: PlanApprovalRequestFact,
    pub resolution: Option<PlanApprovalResolution>,
    expires_at_ms: i64,
}

impl PlanApprovalFact {
    pub fn status_at(&self, at_ms: i64) -> PlanApprovalStatus {
        match &self.resolution {
            Some(resolution) if resolution.decision == PlanApprovalChoice::KeepPlanning => {
                PlanApprovalStatus::Rejected
            }
            Some(resolution) => PlanApprovalStatus::Accepted(resolution.decision),
            None if at_ms >= self.expires_at_ms => PlanApprovalStatus::TimedOut,
            None => PlanApprovalStatus::Pending,
        }
    }
}

/// An incremental fold of plan approvals in branch order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlanApprovalFold {
    pub approvals: IndexMap<String, PlanApprovalFact>,
    pub warnings: Vec<String>,
    ttl_ms: i64,
}

impl PlanApprovalFold {
    pub fn observe_entry(&mut self, entry: &SessionEntry) {
        let SessionEntry::Custom(custom) = entry else {
            return;
        };
        let result = match custom.custom_type.as_str() {
            REQUESTED => self.observe_request(custom.data.as_ref()),
            RESOLVED => self.observe_resolution(custom.data.as_ref()),
            _ => return,
        };
        if let Err(reason) = result {
            self.warnings
                .push(format!("{} ({}): {reason}", custom.custom_type, custom.id));
        }
    }

    fn observe_request(&mut self, data: Option<&Value>) -> Result<(), String> {
        let request: PlanApprovalRequestFact = decode_fact(data)?;
        validate_fields(&request.approval_id, request.plan_revision, request.at_ms)?;
        if request.steps_digest.trim().is_empty() {
            return Err("invalid stepsDigest".into());
        }
        self.approvals
            .entry(request.approval_id.clone())
            .or_insert_with(|| PlanApprovalFact {
                expires_at_ms: request.at_ms + self.ttl_ms,
                request,
                resolution: None,
            });
        Ok(())
    }

    fn observe_resolution(&mut self, data: Option<&Value>) -> Result<(), String> {
        let resolution: PlanApprovalResolution = decode_fact(data)?;
        validate_fields(
            &resolution.approval_id,
            resolution.plan_revision,
            resolution.at_ms,
        )?;
        let Some(approval) = self.approvals.get_mut(&resolution.approval_id) else {
            return Ok(());
        };
        if approval.resolution.is_none()
            && resolution.plan_revision == approval.request.plan_revision
            && (approval.request.at_ms..approval.expires_at_ms).contains(&resolution.at_ms)
        {
            approval.resolution = Some(resolution);
        }
        Ok(())
    }
}

fn decode_fact<'a, T: Deserialize<'a>>(data: Option<&'a Value>) -> Result<T, String> {
    let data = data
        .filter(|value| value.is_object())
        .ok_or_else(|| "expected an object in data".to_string())?;
    T::deserialize(data).map_err(|error| error.to_string())
}

fn validate_fields(id: &str, revision: u64, at_ms: i64) -> Result<(), String> {
    if id.trim().is_empty() {
        return Err("invalid approvalId".into());
    }
    if revision > MAX_PLAN_REVISION {
        return Err("invalid planRevision".into());
    }
    if !(0..=MAX_PLAN_REVISION as i64).contains(&at_ms) {
        return Err("invalid atMs".into());
    }
    Ok(())
}

fn fold_plan_approvals(entries: &[SessionEntry], ttl_seconds: u32) -> PlanApprovalFold {
    let mut fold = PlanApprovalFold {
        approvals: IndexMap::new(),
        warnings: Vec::new(),
        ttl_ms: i64::from(ttl_seconds) * 1000,
    };
    for entry in entries {
        fold.observe_entry(entry);
    }
    fold
}

fn steps_digest(steps: &[PlanStep]) -> String {
    crate::approval_broker::args_digest(&json!(steps))
}

impl AgentSession {
    /// Fold plan approval facts in order. Inspect time-dependent status with `status_at`.
    pub fn fold_plan_approvals(entries: &[SessionEntry], ttl_seconds: u32) -> PlanApprovalFold {
        fold_plan_approvals(entries, ttl_seconds)
    }

    /// Read approval facts for this session's active branch.
    pub fn plan_approvals(&self) -> PlanApprovalFold {
        let ttl = self
            .core
            .settings_manager
            .get_planning_settings()
            .approval
            .ttl_seconds;
        self.core
            .with_session(|manager| fold_plan_approvals(&manager.get_branch(None), ttl))
    }

    /// Request approval for the current plan and apply the first valid decision.
    pub async fn exit_plan_mode(
        &self,
        signal: Option<CancellationToken>,
    ) -> Result<&'static str, AgentToolError> {
        exit_on_session_thread(
            std::sync::Arc::downgrade(&self.core),
            signal.unwrap_or_default(),
        )
        .await
    }

    /// Leave plan mode without approval when the configured level allows it.
    pub fn leave_plan_mode_off(&self) -> Result<(), AgentToolError> {
        self.core.leave_plan_mode_off()
    }
}

pub(super) async fn exit_on_session_thread(
    core: Weak<Core>,
    signal: CancellationToken,
) -> Result<&'static str, AgentToolError> {
    // The bridge's synchronous fallback can run an advisory exit, but it cannot
    // wait for input or drive a timer on the session thread.
    let can_wait_for_ui = session_local_set().is_some();
    dispatch_local_abortable(async move {
        let core = core
            .upgrade()
            .ok_or_else(|| tool_error("The session has been dropped"))?;
        core.exit_plan_mode(signal, can_wait_for_ui).await
    })
    .await
    .map_err(|error| tool_error(format!("The session thread is unavailable: {error}")))?
}

impl Core {
    async fn exit_plan_mode(
        &self,
        signal: CancellationToken,
        can_wait_for_ui: bool,
    ) -> Result<&'static str, AgentToolError> {
        let settings = self.settings_manager.get_planning_settings();
        let mode = settings.plan_mode;
        let current = lock(&self.plan_state).clone();
        let plan = self.plan_state_snapshot();
        if plan.is_empty_plan() {
            return Err(tool_error("Cannot exit plan mode with an empty plan"));
        }
        if mode == PlanMode::Off {
            return Err(tool_error("Plan mode is disabled"));
        }
        if !current.plan_mode {
            return Err(tool_error(NOT_IN_PLAN));
        }
        let ui = if mode == PlanMode::Advisory {
            None
        } else {
            Some(
                lock(&self.extension_ui_context)
                    .clone()
                    .filter(|ui| {
                        can_wait_for_ui
                            && !kiana_extensions::runner::noop_ui::is_no_op_ui_context(ui)
                    })
                    .ok_or_else(|| tool_error(PLAN_APPROVAL_REQUIRES_UI))?,
            )
        };

        let ttl = settings.approval.ttl_seconds;
        let (session_id, fact) = self.request_plan_approval(&current, ttl)?;
        let remaining_ms = fact.expires_at_ms.saturating_sub(now_ms()).max(0);
        let mut ui_error = None;
        let mut choice = match fact.status_at(now_ms()).decision() {
            Some(decision) => decision,
            None if signal.is_cancelled() || remaining_ms == 0 => PlanApprovalChoice::KeepPlanning,
            None => match ui {
                None => PlanApprovalChoice::AcceptManual,
                Some(ui) => {
                    let request = PlanApprovalRequest {
                        strict: mode == PlanMode::Strict,
                        default_choice: if mode == PlanMode::Strict {
                            PlanApprovalChoice::KeepPlanning
                        } else {
                            settings.approval.default_choice
                        },
                    };
                    let opts = ExtensionUIDialogOptions {
                        signal: Some(signal.clone()),
                        timeout: Some(remaining_ms as f64),
                    };
                    let timeout = Duration::from_millis(remaining_ms as u64);
                    let response = tokio::select! {
                        biased;
                        () = signal.cancelled() => Ok(PlanApprovalChoice::KeepPlanning),
                        () = tokio::time::sleep(timeout) => Ok(PlanApprovalChoice::KeepPlanning),
                        response = ui.plan_approval(request, Some(opts)) => response,
                    };
                    response.unwrap_or_else(|error| {
                        ui_error = Some(error);
                        PlanApprovalChoice::KeepPlanning
                    })
                }
            },
        };
        let active_mode = self.settings_manager.get_planning_settings().plan_mode;
        if active_mode != mode
            || (mode == PlanMode::Strict && choice == PlanApprovalChoice::AcceptAuto)
        {
            choice = PlanApprovalChoice::KeepPlanning;
        }
        if self.plan_state_snapshot() != plan {
            return Err(tool_error(PLAN_CHANGED));
        }

        let mut state = lock(&self.plan_state);
        if *state != current {
            return Err(tool_error(PLAN_CHANGED));
        }
        let (decision, resolved_entry) =
            self.resolve_plan_approval(&session_id, &fact.request, choice, ttl)?;
        let approved = active_mode == mode
            && (decision == PlanApprovalChoice::AcceptManual
                || (decision == PlanApprovalChoice::AcceptAuto && mode != PlanMode::Strict));
        let pre_plan_mode = state.pre_plan_mode.unwrap_or(PermissionMode::Default);
        let permission_mode = if approved
            && decision == PlanApprovalChoice::AcceptAuto
            && pre_plan_mode != PermissionMode::ReadOnly
            && mode == PlanMode::Approval
        {
            PermissionMode::AcceptEdits
        } else {
            pre_plan_mode
        };
        let mut exit_result = EXITED;
        let state_entry = if approved {
            (|| {
                let mut next = plan_transition(&state, true, PlanMode::Off)?;
                if next.content.is_none() {
                    // Preserve external Markdown when replacing a legacy plan file.
                    next.content = plan
                        .content
                        .filter(|content| plan_file::markdown_body(content) == content);
                }
                next.path = match self.write_plan_file(&next) {
                    Ok(path) => Some(path.to_string_lossy().into_owned()),
                    Err(_) => {
                        exit_result = EXITED_WITH_WARNING;
                        None
                    }
                };
                let entry = self.persist_plan_state(&mut state, &next, PlanMode::Off);
                if entry.is_ok()
                    && let Some(path) = next.path
                {
                    // The request overlay drains this queue after context preparation, including
                    // tool follow-ups in the current run. It does not persist an extra message.
                    lock(&self.pending_hook_contexts).push(format!(
                        "Read the approved plan at {path} and implement it."
                    ));
                }
                entry
            })()
        } else if state.approved {
            self.record_plan_transition(&mut state, false, mode)
        } else {
            Ok(None)
        };
        drop(state);
        if approved && state_entry.is_ok() {
            self.set_permission_mode(permission_mode);
        }
        if let Some(entry) = resolved_entry {
            self.emit(AgentSessionEvent::EntryAppended { entry });
        }
        if let Some(entry) = state_entry? {
            self.emit(AgentSessionEvent::EntryAppended { entry });
        }
        if let Some(error) = ui_error {
            return Err(tool_error(error));
        }
        Ok(if approved { exit_result } else { REJECTED })
    }

    pub(in crate::agent_session) fn leave_plan_mode_off(&self) -> Result<(), AgentToolError> {
        let mut state = lock(&self.plan_state);
        if !state.plan_mode {
            return Err(tool_error(NOT_IN_PLAN));
        }
        if self.settings_manager.get_planning_settings().plan_mode == PlanMode::Strict {
            return Err(tool_error("Plan mode is strict; approve or keep planning"));
        }
        let permission_mode = state.pre_plan_mode.unwrap_or(PermissionMode::Default);
        let entry = self.record_plan_transition(&mut state, false, PlanMode::Off)?;
        drop(state);
        self.set_permission_mode(permission_mode);
        if let Some(entry) = entry {
            self.emit(AgentSessionEvent::EntryAppended { entry });
        }
        Ok(())
    }

    fn record_plan_transition(
        &self,
        state: &mut SessionPlanState,
        approved: bool,
        mode: PlanMode,
    ) -> Result<Option<SessionEntry>, AgentToolError> {
        let next = plan_transition(state, approved, mode)?;
        self.persist_plan_state(state, &next, mode)
    }

    fn request_plan_approval(
        &self,
        state: &SessionPlanState,
        ttl: u32,
    ) -> Result<(String, PlanApprovalFact), AgentToolError> {
        let digest = steps_digest(&state.steps);
        let at_ms = now_ms();
        let (session_id, fact, entry) = self
            .with_session_mut(|manager| {
                let session_id = manager.get_session_id().to_string();
                let fold = fold_plan_approvals(&manager.get_branch(None), ttl);
                if let Some(fact) = fold.approvals.values().rev().find(|fact| {
                    fact.request.plan_revision == state.revision
                        && fact.request.steps_digest == digest
                }) && fact.status_at(at_ms).decision() != Some(PlanApprovalChoice::KeepPlanning)
                {
                    return Ok((session_id, fact.clone(), None));
                }

                let request = PlanApprovalRequestFact {
                    approval_id: uuid::Uuid::new_v4().to_string(),
                    plan_revision: state.revision,
                    steps_digest: digest,
                    at_ms,
                };
                let data = kiana_json::sort_js_keys(&json!({
                    "approvalId": request.approval_id,
                    "planRevision": request.plan_revision,
                    "stepsDigest": request.steps_digest,
                    "atMs": request.at_ms,
                }));
                let id = manager.append_custom_entry(REQUESTED, Some(data))?;
                let fact = PlanApprovalFact {
                    request,
                    resolution: None,
                    expires_at_ms: at_ms + fold.ttl_ms,
                };
                Ok((session_id, fact, manager.get_entry(&id).cloned()))
            })
            .map_err(|error| self.plan_approval_persistence_error(&error))?;
        if let Some(entry) = entry {
            self.emit(AgentSessionEvent::EntryAppended { entry });
        }
        Ok((session_id, fact))
    }

    fn resolve_plan_approval(
        &self,
        session_id: &str,
        request: &PlanApprovalRequestFact,
        choice: PlanApprovalChoice,
        ttl: u32,
    ) -> Result<(PlanApprovalChoice, Option<SessionEntry>), AgentToolError> {
        self.with_session_mut(|manager| {
            if manager.get_session_id() != session_id {
                return Ok(None);
            }
            let fold = fold_plan_approvals(&manager.get_branch(None), ttl);
            let Some(fact) = fold
                .approvals
                .get(&request.approval_id)
                .filter(|fact| fact.request == *request)
            else {
                return Ok(None);
            };
            let at_ms = now_ms().max(request.at_ms);
            if let Some(decision) = fact.status_at(at_ms).decision() {
                return Ok(Some((decision, None)));
            }
            let data = kiana_json::sort_js_keys(&json!({
                "approvalId": request.approval_id,
                "planRevision": request.plan_revision,
                "decision": choice,
                "atMs": at_ms,
            }));
            let id = manager.append_custom_entry(RESOLVED, Some(data))?;
            Ok(Some((choice, manager.get_entry(&id).cloned())))
        })
        .map_err(|error| self.plan_approval_persistence_error(&error))?
        .ok_or_else(|| tool_error(PLAN_CHANGED))
    }

    fn plan_approval_persistence_error(&self, error: &SessionManagerError) -> AgentToolError {
        self.record_persistence_error(error);
        tool_error(format!("Failed to persist plan approval: {error}"))
    }
}

fn plan_transition(
    state: &SessionPlanState,
    approved: bool,
    mode: PlanMode,
) -> Result<SessionPlanState, AgentToolError> {
    let mut next = state.clone();
    next.advance_revision(now_ms())
        .ok_or_else(|| tool_error("Plan revision limit reached"))?;
    next.approved = approved;
    next.plan_mode = mode != PlanMode::Off;
    Ok(next)
}
