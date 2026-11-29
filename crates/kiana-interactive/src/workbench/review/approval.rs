use std::collections::HashSet;

use kiana_ext_api::ui::{PermissionCardRequest, PermissionScopeKind};
use kiana_json::js_object::stringify_pretty;
use kiana_session_core::work_protocol::{
    MAX_SAFE_SEQ, WireState,
    commands::{
        ApprovalBatchItem, ApprovalBinding, ApprovalCas, ApprovalDecide, ApprovalDecideBatch,
        ApprovalDecision, ApprovalRequest, ApprovalState, Reversibility, RiskLevel,
    },
    envelope::Request,
    errors::{ErrorCode, MessageArg, ProtocolError, UiError, UiState},
    hello::APPROVAL_TTL_MS,
    partitions::MAX_PAGE_LIMIT,
    sanitize::{sanitize_display, sanitize_text},
};
use kiana_tui::keys::matches_key;
use serde_json::{Value, json};

use super::{Confirmation, ReviewAction, conflict_current, line, list, request, text};

pub const OPEN_KEY: &str = "f5";
pub const DEFAULT_TTL_MS: u64 = APPROVAL_TTL_MS.default;
pub const APPROVAL_BANNER: &str =
    "Approval decides execution permission only. Acceptance is decided separately.";
const STANDING_SCOPES: [PermissionScopeKind; 3] = [
    PermissionScopeKind::Session,
    PermissionScopeKind::Local,
    PermissionScopeKind::Project,
];

#[derive(Clone, Copy, PartialEq, Eq)]
enum Panel {
    Closed,
    Overlay,
    InspectBinding,
    InspectArguments,
}

/// The shared approval binding plus an optional in-process permission card.
/// Arguments stay outside the shared request and are available to the detail renderer.
pub struct ApprovalCard<'a> {
    request: ApprovalRequest,
    permission_card: Option<&'a PermissionCardRequest>,
}

impl<'a> ApprovalCard<'a> {
    pub fn from_request(request: ApprovalRequest) -> Result<Self, ErrorCode> {
        if !valid_request(&request) {
            return Err(ErrorCode::InvalidParams);
        }
        Ok(Self {
            request,
            permission_card: None,
        })
    }

    pub fn decode(input: Value) -> Result<Self, ErrorCode> {
        if input.get("args").is_some() || input.get("permission_card").is_some() {
            return Err(ErrorCode::InvalidParams);
        }
        let request = serde_json::from_value(input).map_err(|_| ErrorCode::InvalidParams)?;
        Self::from_request(request)
    }

    pub fn with_permission_card(
        mut self,
        permission_card: &'a PermissionCardRequest,
    ) -> Result<Self, ErrorCode> {
        if line(&permission_card.tool_name).trim().is_empty()
            || !permission_card.args.is_object()
            || kiana_session::approval_broker::args_digest(&permission_card.args)
                != self.request.binding.args_digest
        {
            return Err(ErrorCode::InvalidParams);
        }
        self.permission_card = Some(permission_card);
        Ok(self)
    }

    pub fn status(&self, now_ms: u64) -> WireState<ApprovalState> {
        if self.request.status == ApprovalState::Pending.into()
            && now_ms >= self.request.deadline_at_ms
        {
            return ApprovalState::Expired.into();
        }
        self.request.status.clone()
    }

    pub fn render_summary(&self, now_ms: u64) -> String {
        let status = self.status(now_ms);
        let mut summary = format!(
            "{} · decision_seq: {}",
            super::state(&status, status_label),
            self.request.decision_seq,
        );
        if status == ApprovalState::Pending.into() {
            let remaining = self.request.deadline_at_ms - now_ms;
            summary.push_str(&format!(" · {remaining} ms remaining"));
        }
        if status == ApprovalState::OutcomeUnknown.into() {
            summary.push_str(" · Review the execution record to reconcile the outcome");
        }
        summary
    }

    fn render_detail(&self, now_ms: u64, arguments: bool) -> String {
        let request = &self.request;
        let binding = &request.binding;
        let grant = binding
            .grant_id
            .as_deref()
            .map(line)
            .unwrap_or_else(|| "—".into());
        let mut detail = format!(
            "{APPROVAL_BANNER}\n{}\n\
             approval_id: {}\nwork_uid: {}\nrun_id: {}\ntool_call_id: {}\nattempt: {}\nowner_epoch: {}\n\
             tool_fingerprint: {}\nargs_digest: {}\nresource_scope_digest: {}\npolicy_hash: {}\n\
             policy_seq: {}\ngrant_id: {grant}\nprincipal_id: {}\nagent_chain: {}\n\
             binding_version: {}\nrequest_digest: {}\n\
             risk: {}\nreversibility: {}\nreason: {}\n\
             deadline_at_ms: {}\naffected_resources: {}\nactions: {}\n\
             Payload: {} bytes · {} pages · truncated: {}",
            self.render_summary(now_ms),
            line(&binding.approval_id),
            line(&binding.work_uid),
            line(&binding.run_id),
            line(&binding.tool_call_id),
            binding.attempt,
            binding.owner_epoch,
            line(&binding.tool_fingerprint),
            line(&binding.args_digest),
            line(&binding.resource_scope_digest),
            line(&binding.policy_hash),
            binding.policy_seq,
            line(&binding.principal_id),
            list(&binding.agent_chain),
            binding.binding_version,
            line(&binding.request_digest),
            super::state(&request.risk, RiskLevel::as_str),
            super::state(&request.reversibility, Reversibility::as_str),
            line(&sanitize_text(&request.message_key, &[])),
            request.deadline_at_ms,
            list(&request.affected_resources),
            request
                .actions
                .iter()
                .map(|action| action.as_str())
                .collect::<Vec<_>>()
                .join(", "),
            request.payload.size,
            request.payload.pages,
            request.payload.truncated,
        );
        if let Some(reference) = &request.payload.full_ref {
            detail.push_str(&format!("\nFull payload reference: {}", line(reference)));
        }
        if !request.secret_uses.is_empty() {
            let uses = request
                .secret_uses
                .iter()
                .map(|secret_use| {
                    format!(
                        "{} ({})",
                        line(&secret_use.purpose),
                        line(&secret_use.scope)
                    )
                })
                .collect::<Vec<_>>()
                .join(", ");
            detail.push_str(&format!("\nSecret uses: {uses}"));
        }
        if let Some(grant) = &request.grant_preview {
            detail.push_str(&format!(
                "\nStanding grant preview: {} · expires_at_ms: {}",
                list(&grant.resource_scope),
                grant.expires_at_ms,
            ));
        }
        if arguments {
            detail.push_str("\nArguments");
            if let Some(card) = self.permission_card {
                detail.push_str(&format!(
                    " · {}\n{}",
                    line(&card.tool_name),
                    render_args(&card.args)
                ));
            } else {
                detail.push_str("\nOpen the full payload to inspect arguments.");
            }
            detail.push_str("\nArgument changes require a new approval binding.");
        }
        detail
    }

    fn can_decide(&self, decision: ApprovalDecision, now_ms: u64) -> bool {
        self.status(now_ms) == ApprovalState::Pending.into()
            && self.request.actions.contains(&decision)
            && (decision == ApprovalDecision::Deny
                || !self.request.risk.is_unsupported()
                    && matches!(
                        self.request.reversibility,
                        WireState::Known(
                            Reversibility::ReadOnly
                                | Reversibility::Reversible
                                | Reversibility::Irreversible
                        )
                    ))
    }

    fn is_irreversible(&self) -> bool {
        self.request.reversibility == Reversibility::Irreversible.into()
            || self.permission_card.is_some_and(|card| card.dangerous)
    }
}

/// Current page of the F5 approval overlay. Only server observations update decision state.
pub struct ApprovalCenterView<'a> {
    cards: Vec<ApprovalCard<'a>>,
    selected: usize,
    panel: Panel,
}

/// The client-side scope choice accompanies the shared decision.
/// WP21's grant preview carries the server's exact resource scope and expiry.
pub struct PreparedApproval {
    decision: ApprovalDecide,
    standing_scope: Option<PermissionScopeKind>,
}

impl PreparedApproval {
    pub fn decision(&self) -> &ApprovalDecide {
        &self.decision
    }

    pub fn standing_scope(&self) -> Option<PermissionScopeKind> {
        self.standing_scope
    }
}

impl<'a> ApprovalCenterView<'a> {
    pub fn new(cards: Vec<ApprovalCard<'a>>) -> Self {
        Self {
            cards,
            selected: 0,
            panel: Panel::Closed,
        }
    }

    pub fn handle_key(&mut self, key: &str) -> bool {
        if matches_key(key, OPEN_KEY) {
            self.panel = if self.panel == Panel::Closed {
                Panel::Overlay
            } else {
                Panel::Closed
            };
        } else if self.panel != Panel::Closed && matches_key(key, "escape") {
            self.panel = if self.panel == Panel::Overlay {
                Panel::Closed
            } else {
                Panel::Overlay
            };
        } else if self.panel == Panel::Overlay
            && self.selected < self.cards.len()
            && (matches_key(key, "v") || matches_key(key, "e"))
        {
            self.panel = if matches_key(key, "v") {
                Panel::InspectBinding
            } else {
                Panel::InspectArguments
            };
        } else {
            return false;
        }
        true
    }

    pub fn select(&mut self, index: usize) -> bool {
        if self.panel == Panel::Overlay && index < self.cards.len() {
            self.selected = index;
            true
        } else {
            false
        }
    }

    pub fn default_focus(&self) -> ApprovalDecision {
        ApprovalDecision::Deny
    }

    pub fn actions(&self, now_ms: u64) -> Vec<ApprovalDecision> {
        if self.panel != Panel::Overlay {
            return Vec::new();
        }
        let Some(card) = self.cards.get(self.selected) else {
            return Vec::new();
        };
        card.request
            .actions
            .iter()
            .copied()
            .filter(|decision| card.can_decide(*decision, now_ms))
            .filter(|decision| {
                *decision != ApprovalDecision::AllowAlways
                    || card
                        .request
                        .grant_preview
                        .as_ref()
                        .is_some_and(|grant| grant.expires_at_ms > now_ms)
                        && card
                            .permission_card
                            .is_none_or(|permission| !permission.always_scopes.is_empty())
            })
            .collect()
    }

    pub fn scope_options(&self, now_ms: u64) -> &[PermissionScopeKind] {
        if !self
            .actions(now_ms)
            .contains(&ApprovalDecision::AllowAlways)
        {
            return &[];
        }
        self.cards[self.selected]
            .permission_card
            .map_or(&STANDING_SCOPES, |card| card.always_scopes.as_slice())
    }

    pub fn render(&self, now_ms: u64) -> Option<String> {
        match self.panel {
            Panel::Closed => None,
            Panel::Overlay => {
                let mut rows = vec![format!("Approval center · F5\n{APPROVAL_BANNER}")];
                rows.extend(self.cards.iter().enumerate().map(|(index, card)| {
                    let selected = if index == self.selected { ">" } else { " " };
                    format!("{selected} {}. {}", index + 1, card.render_summary(now_ms))
                }));
                if self.cards.is_empty() {
                    rows.push("No approval requests".into());
                } else {
                    rows.push("v View full binding · e Inspect arguments".into());
                }
                let actions = self.actions(now_ms);
                if actions.contains(&ApprovalDecision::Deny) {
                    rows.push("Focus: Deny".into());
                }
                if !actions.is_empty() {
                    let labels = actions
                        .iter()
                        .map(|action| action.as_str())
                        .collect::<Vec<_>>();
                    rows.push(format!("Decisions: {}", labels.join(", ")));
                }
                if actions.contains(&ApprovalDecision::AllowAlways) {
                    let scopes = self
                        .scope_options(now_ms)
                        .iter()
                        .copied()
                        .map(scope_label)
                        .collect::<Vec<_>>()
                        .join(" / ");
                    rows.push(format!("Allow always · Choose scope: {scopes}"));
                }
                Some(rows.join("\n"))
            }
            Panel::InspectBinding | Panel::InspectArguments => self
                .cards
                .get(self.selected)
                .map(|card| card.render_detail(now_ms, self.panel == Panel::InspectArguments)),
        }
    }

    pub fn begin_decision(
        &self,
        decision: ApprovalDecision,
        scope: Option<PermissionScopeKind>,
        idempotency_key: &str,
        now_ms: u64,
    ) -> Result<ReviewAction<PreparedApproval>, ErrorCode> {
        if !self.actions(now_ms).contains(&decision) || idempotency_key.trim().is_empty() {
            return Err(ErrorCode::InvalidParams);
        }
        let card = &self.cards[self.selected];
        let grant = match (decision, scope) {
            (ApprovalDecision::AllowAlways, Some(choice)) => {
                if card
                    .permission_card
                    .is_some_and(|card| !card.always_scopes.contains(&choice))
                {
                    return Err(ErrorCode::InvalidParams);
                }
                let preview = card
                    .request
                    .grant_preview
                    .as_ref()
                    .ok_or(ErrorCode::InvalidParams)?;
                Some(preview.clone())
            }
            (ApprovalDecision::AllowAlways, None) | (_, Some(_)) => {
                return Err(ErrorCode::InvalidParams);
            }
            (_, None) => None,
        };
        let request = PreparedApproval {
            decision: ApprovalDecide {
                approval_id: card.request.binding.approval_id.clone(),
                decision_seq: card.request.decision_seq,
                decision,
                scope: grant,
                reason: None,
                idempotency_key: Some(idempotency_key.into()),
            },
            standing_scope: scope,
        };
        if card.is_irreversible() && decision != ApprovalDecision::Deny {
            return Ok(ReviewAction::Confirm(Confirmation::new(
                request,
                format!(
                    "{} · Irreversible execution · decision_seq {}",
                    decision.as_str(),
                    card.request.decision_seq,
                ),
            )));
        }
        Ok(ReviewAction::Ready(request))
    }

    pub fn confirm_decision(
        &self,
        confirmation: &mut Confirmation<PreparedApproval>,
        now_ms: u64,
    ) -> Result<Option<PreparedApproval>, ErrorCode> {
        let Some(prepared) = &confirmation.command else {
            return Ok(None);
        };
        let request = &prepared.decision;
        let Some(card) = self.cards.get(self.selected) else {
            confirmation.cancel();
            return Err(ErrorCode::Conflict);
        };
        if !self.actions(now_ms).contains(&request.decision)
            || request.approval_id != card.request.binding.approval_id
            || request.decision_seq != card.request.decision_seq
            || request
                .scope
                .as_ref()
                .is_some_and(|scope| scope.expires_at_ms <= now_ms)
            || prepared.standing_scope.is_some_and(|scope| {
                !self.scope_options(now_ms).contains(&scope)
                    || request.scope != card.request.grant_preview
            })
        {
            confirmation.cancel();
            return Err(ErrorCode::Conflict);
        }
        Ok(confirmation.confirm())
    }

    pub fn batch_actions(&self, selection: &[usize], now_ms: u64) -> &[ApprovalDecision] {
        if self.batch_items(selection, now_ms).is_ok() {
            &[ApprovalDecision::Deny]
        } else {
            &[]
        }
    }

    pub fn build_batch(
        &self,
        selection: &[usize],
        decision: ApprovalDecision,
        idempotency_key: &str,
        now_ms: u64,
    ) -> Result<ApprovalDecideBatch, ProtocolError> {
        if decision != ApprovalDecision::Deny {
            return Err(ProtocolError::with_data(
                ErrorCode::InvalidParams,
                json!({"reason": "batch_approve_forbidden"}),
            ));
        }
        if idempotency_key.trim().is_empty() {
            return Err(ProtocolError::new(ErrorCode::InvalidParams));
        }
        Ok(ApprovalDecideBatch {
            items: self
                .batch_items(selection, now_ms)
                .map_err(ProtocolError::new)?,
            reason: "Denied in the approval center".into(),
            idempotency_key: Some(idempotency_key.into()),
        })
    }

    fn batch_items(
        &self,
        selection: &[usize],
        now_ms: u64,
    ) -> Result<Vec<ApprovalBatchItem>, ErrorCode> {
        if self.panel != Panel::Overlay
            || selection.is_empty()
            || selection.len() > MAX_PAGE_LIMIT as usize
        {
            return Err(ErrorCode::InvalidParams);
        }
        let mut seen = HashSet::new();
        let mut items = Vec::with_capacity(selection.len());
        for &index in selection {
            let card = self.cards.get(index).ok_or(ErrorCode::InvalidParams)?;
            let approval_id = &card.request.binding.approval_id;
            if !seen.insert(approval_id) || !card.can_decide(ApprovalDecision::Deny, now_ms) {
                return Err(ErrorCode::InvalidParams);
            }
            items.push(ApprovalBatchItem {
                approval_id: approval_id.clone(),
                decision_seq: card.request.decision_seq,
            });
        }
        Ok(items)
    }

    /// Reconcile a server response without replaying the losing action.
    pub fn apply_current(&mut self, current: &ApprovalCas) {
        if let Some(card) = self
            .cards
            .iter_mut()
            .find(|card| card.request.binding.approval_id == current.approval_id)
            && current.decision_seq >= card.request.decision_seq
            && current.decision_seq <= MAX_SAFE_SEQ
            && advances(&card.request.status, current.status)
        {
            card.request.status = current.status.into();
            card.request.decision_seq = current.decision_seq;
        }
    }

    pub fn apply_conflict(
        &mut self,
        attempted: &ApprovalDecide,
        error: &ProtocolError,
        trace_id: &str,
    ) -> Option<UiError> {
        let current = conflict_current(error)?;
        if current
            .get("approval_id")
            .is_some_and(|id| id.as_str() != Some(&attempted.approval_id))
        {
            return None;
        }
        let status: ApprovalState = serde_json::from_value(current.get("status")?.clone()).ok()?;
        let decision_seq = current
            .get("decision_seq")?
            .as_u64()
            .filter(|seq| *seq <= MAX_SAFE_SEQ)?;
        self.apply_current(&ApprovalCas {
            approval_id: attempted.approval_id.clone(),
            status,
            decision_seq,
        });
        Some(UiError {
            state: UiState::Conflict,
            reason: "stale_decision".into(),
            message_key: "approval.stale_decision".into(),
            message_args: vec![
                MessageArg::Text(status_label(status).into()),
                MessageArg::Number(decision_seq.into()),
            ],
            doc_url: None,
            trace_id: line(&sanitize_text(trace_id, &[])),
            retry_after_ms: None,
            suggested_action: None,
        })
    }
}

pub fn decision_request(id: &str, command: &PreparedApproval) -> Result<Request, ErrorCode> {
    request(id, "approval.decide", command.decision())
}

pub fn batch_request(id: &str, command: &ApprovalDecideBatch) -> Result<Request, ErrorCode> {
    request(id, "approval.decide_batch", command)
}

fn scope_label(choice: PermissionScopeKind) -> &'static str {
    match choice {
        PermissionScopeKind::Session => "session",
        PermissionScopeKind::Local => "local",
        PermissionScopeKind::Project => "project",
    }
}

fn status_label(status: ApprovalState) -> &'static str {
    match status {
        ApprovalState::ApprovedPendingExecution => "Approved · Pending execution",
        ApprovalState::OutcomeUnknown => "Outcome unknown",
        _ => status.as_str(),
    }
}

fn advances(observed: &WireState<ApprovalState>, current: ApprovalState) -> bool {
    use ApprovalState::*;
    if observed == &WireState::Known(current) {
        return true;
    }
    match observed {
        WireState::Known(Pending) => true,
        WireState::Known(ApprovedPendingExecution) => {
            matches!(
                current,
                Executing | Executed | Failed | OutcomeUnknown | Invalidated
            )
        }
        WireState::Known(Executing) => matches!(current, Executed | Failed | OutcomeUnknown),
        _ => false,
    }
}

fn valid_request(request: &ApprovalRequest) -> bool {
    let ApprovalBinding {
        approval_id,
        work_uid,
        run_id,
        tool_call_id,
        tool_fingerprint,
        args_digest,
        resource_scope_digest,
        policy_hash,
        principal_id,
        request_digest,
        ..
    } = &request.binding;
    [
        approval_id,
        work_uid,
        run_id,
        tool_call_id,
        tool_fingerprint,
        args_digest,
        resource_scope_digest,
        policy_hash,
        principal_id,
        request_digest,
    ]
    .iter()
    .all(|field| !field.trim().is_empty() && line(field) == **field)
        && !request.status.is_unsupported()
        && request.decision_seq <= MAX_SAFE_SEQ
        && request.deadline_at_ms > 0
        && (!request.payload.truncated
            || request
                .payload
                .full_ref
                .as_ref()
                .is_some_and(|r| !r.trim().is_empty()))
        && request.actions.iter().collect::<HashSet<_>>().len() == request.actions.len()
}

fn render_args(args: &Value) -> String {
    let mut sanitized = args.clone();
    sanitize_display(&mut sanitized, &[]);
    text(&stringify_pretty(&sanitized, 2))
}
