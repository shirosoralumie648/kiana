//! Projects live approvals and validates decisions against the recorded request.

use super::*;
use kiana_session::approval_broker::{
    APPROVAL_EXECUTION_CUSTOM_TYPE, ApprovalDecisionKind, ApprovalView, fold_executions,
};
use kiana_session_core::work_protocol::commands::{
    ApprovalBinding, ApprovalCas, ApprovalDecide, ApprovalDecided, ApprovalDecision,
    ApprovalPayload, ApprovalRequest, ApprovalState, GrantPreview, Reversibility,
};

fn approval_binding(view: &ApprovalView, session: &str) -> ApprovalBinding {
    use kiana_session::approval_broker::{args_digest, request_data};
    let record = &view.record;
    // Legacy records predate attempt and owner-epoch bindings. Only report recorded facts.
    ApprovalBinding {
        approval_id: record.approval_id.clone(),
        work_uid: record.work_uid.clone().unwrap_or_default(),
        run_id: record.run_id.clone(),
        tool_call_id: record.tool_call_id.clone(),
        attempt: 0,
        owner_epoch: 0,
        tool_fingerprint: args_digest(&json!([record.tool, record.profile_hash])),
        args_digest: record.args_digest.clone(),
        resource_scope_digest: args_digest(&record.resource_scope),
        policy_hash: args_digest(&json!([record.policy_version, record.permission_mode])),
        policy_seq: u64::from(record.policy_version),
        grant_id: view
            .decision
            .as_ref()
            .filter(|decision| decision.decision == ApprovalDecisionKind::ApprovedAlways)
            .map(|_| record.approval_id.clone()),
        principal_id: session.into(),
        agent_chain: vec![],
        binding_version: 1,
        request_digest: args_digest(&request_data(record)),
    }
}

pub(super) fn approval_summary(view: &ApprovalView, cas: &ApprovalCas, session: &str) -> Value {
    json!({"binding": approval_binding(view, session), "status": cas.status,
        "decision_seq": cas.decision_seq, "deadline_at_ms": view.record.expires_at_ms})
}

impl LiveAdapter {
    pub(super) fn approval_partition(
        &self,
        session: &AgentSession,
        entries: &[SessionEntry],
        id: &str,
    ) -> ProtocolResult<(Value, String)> {
        let view = find_approval(entries, id, self.clock.now_ms())?;
        let cas = approval_cas(&view, entries);
        let broker = session.approval_broker();
        let detail = approval_detail(
            &view,
            &cas,
            &session.session_id(),
            broker.review_arguments(id),
            broker.can_offer_standing_grant(id),
        )?;
        Ok((detail, cas.decision_seq.to_string()))
    }
}

fn approval_detail(
    view: &ApprovalView,
    cas: &ApprovalCas,
    session: &str,
    args: Option<Value>,
    grant_eligible: bool,
) -> ProtocolResult<Value> {
    let mut scope = view.record.resource_scope.clone();
    kiana_session_core::work_protocol::sanitize::sanitize_display(&mut scope, &[]);
    let args = args.filter(|args| arguments_match(view, args));
    let size = args.as_ref().map_or_else(
        || {
            view.argument_summary
                .as_ref()
                .map_or(0, |summary| summary.size)
        },
        |args| kiana_json::js_object::stringify(args).len(),
    );
    let escaped = view.record.resource_scope["edit_preview_json"] == true
        && view.record.resource_scope["safe_review"] == true;
    let args = args.and_then(|args| {
        if escaped {
            return crate::v3_control::edit_preview::encode(
                &view.record.tool,
                view.record.resource_scope["builtin"] == true,
                &args,
            )
            .map(|encoded| json!({"arguments_json":encoded}));
        }
        display_without_redaction(&args, size).then_some(args)
    });
    let complete = args.is_some();
    let can_grant = !escaped && grant_eligible && complete && cas.status == ApprovalState::Pending;
    let mut actions = Vec::new();
    if cas.status == ApprovalState::Pending {
        if complete {
            actions.push(ApprovalDecision::AllowOnce);
        }
        if can_grant {
            actions.push(ApprovalDecision::AllowAlways);
        }
        actions.push(ApprovalDecision::Deny);
    }
    let mut data = value(ApprovalRequest {
        binding: approval_binding(view, session),
        status: cas.status.into(),
        decision_seq: cas.decision_seq,
        deadline_at_ms: view.record.expires_at_ms,
        risk: kiana_session_core::work_protocol::WireState::UnsupportedState("Unknown".into()),
        reversibility: Reversibility::Unknown.into(),
        message_key: message_key("ApprovalState", cas.status.as_str()).into(),
        message_args: vec![],
        affected_resources: vec![kiana_json::js_object::stringify(&scope)],
        payload: ApprovalPayload {
            size: size as u64,
            truncated: !complete,
            full_ref: None,
            pages: 1,
        },
        secret_uses: vec![],
        grant_preview: can_grant.then(|| approval_scope(view)),
        actions,
        legacy_user_rule: None,
        recovery: vec![],
    })?;
    data["approval_id"] = json!(view.record.approval_id);
    if let Some(summary) = &view.argument_summary {
        data["argument_summary"] = value(summary)?;
    }
    if let Some(args) = args {
        data["args"] = args;
        data["decision_scope"] = value(approval_scope(view))?;
    }
    Ok(data)
}

fn arguments_match(view: &ApprovalView, original: &Value) -> bool {
    kiana_session::approval_broker::args_digest(original) == view.record.args_digest
}

fn display_without_redaction(original: &Value, size: usize) -> bool {
    if size > 65536 {
        return false;
    }
    let mut display = original.clone();
    kiana_session_core::work_protocol::sanitize::sanitize_display(&mut display, &[]);
    display == *original
}

fn approval_scope(view: &ApprovalView) -> GrantPreview {
    GrantPreview {
        resource_scope: vec![kiana_session::approval_broker::args_digest(
            &view.record.resource_scope,
        )],
        expires_at_ms: view.record.expires_at_ms,
    }
}

pub(super) fn find_approval(
    entries: &[SessionEntry],
    id: &str,
    now: u64,
) -> ProtocolResult<ApprovalView> {
    fold_approvals(entries, now)
        .into_iter()
        .find(|view| view.record.approval_id == id)
        .ok_or_else(|| wire_error(ErrorCode::NotFound))
}

pub(super) fn approval_cas(view: &ApprovalView, entries: &[SessionEntry]) -> ApprovalCas {
    let id = &view.record.approval_id;
    let facts = fold_executions(entries);
    let status = match view.status {
        ApprovalStatus::Pending => ApprovalState::Pending,
        ApprovalStatus::Denied => ApprovalState::Denied,
        ApprovalStatus::Expired => ApprovalState::Expired,
        ApprovalStatus::ApprovedPendingExecution => match facts.get(id) {
            Some(facts) if facts.outcome_unknown => ApprovalState::OutcomeUnknown,
            Some(facts) if facts.result_recorded => {
                let failed = entries
                    .iter()
                    .find_map(|entry| {
                        let SessionEntry::Custom(entry) = entry else {
                            return None;
                        };
                        let data = entry.data.as_ref()?;
                        (entry.custom_type == APPROVAL_EXECUTION_CUSTOM_TYPE
                            && data["approvalId"] == *id
                            && data["phase"] == "result")
                            .then(|| {
                                data["result"]["is_error"] == true
                                    || data["status"] == "failed"
                                    || data["data"]["status"] == "failed"
                            })
                    })
                    .unwrap_or(false);
                if failed {
                    ApprovalState::Failed
                } else {
                    ApprovalState::Executed
                }
            }
            Some(facts) if facts.dispatched => ApprovalState::Executing,
            _ => ApprovalState::ApprovedPendingExecution,
        },
    };
    ApprovalCas {
        approval_id: id.clone(),
        status,
        decision_seq: u64::from(view.decision.is_some() || status == ApprovalState::Expired),
    }
}

#[async_trait(?Send)]
impl ApprovalSink for LiveAdapter {
    async fn revoke_grant(
        &self,
        request: &kiana_session_core::work_protocol::commands::ApprovalRevokeGrant,
        context: &RequestContext<'_>,
    ) -> ProtocolResult<Mutation<kiana_session_core::work_protocol::commands::GrantRevoked>> {
        use kiana_session::approval_broker::GrantRevokeError;
        use kiana_session_core::work_protocol::commands::{ApprovalGrantRevoked, GrantRevoked};

        if request.grant_id.is_empty() {
            return Err(wire_error(ErrorCode::InvalidParams));
        }
        let session = self.session()?;
        let view = find_approval(
            &session.session_manager().get_entries(),
            &request.grant_id,
            context.now_ms,
        )?;
        let work = if let Some(uid) = &view.record.work_uid {
            Some(
                self.work(&session, uid, context.cancellation)
                    .await?
                    .header(),
            )
        } else {
            None
        };
        check_cancelled(context.cancellation)?;
        let revoked = session
            .approval_broker()
            .revoke_grant(&request.grant_id, context.client_id)
            .map_err(|error| {
                wire_error(match error {
                    GrantRevokeError::NotFound => ErrorCode::NotFound,
                    GrantRevokeError::Storage => ErrorCode::SessionBusy,
                })
            })?;
        let result = GrantRevoked {
            effective_at_ms: revoked.effective_at_ms,
        };
        if !revoked.modified {
            return Ok(Mutation::unchanged(result));
        }
        Ok(Mutation {
            result,
            fact: Some(Fact {
                event_type: "approval.grant_revoked",
                work,
                payload: value(ApprovalGrantRevoked {
                    grant_id: request.grant_id.clone(),
                    effective_at_ms: revoked.effective_at_ms,
                })?,
            }),
        })
    }

    async fn decide(
        &self,
        request: &ApprovalDecide,
        context: &RequestContext<'_>,
    ) -> ProtocolResult<Mutation<ApprovalCas>> {
        let session = self.session()?;
        let entries = session.session_manager().get_branch(None);
        let view = find_approval(&entries, &request.approval_id, context.now_ms)?;
        let current = approval_cas(&view, &entries);
        if request
            .scope
            .as_ref()
            .is_some_and(|scope| scope != &approval_scope(&view))
        {
            return Err(wire_error(ErrorCode::Conflict));
        }
        let decision = match request.decision {
            ApprovalDecision::AllowOnce => ApprovalDecisionKind::Approved,
            ApprovalDecision::Deny => ApprovalDecisionKind::Denied,
            ApprovalDecision::AllowAlways => ApprovalDecisionKind::ApprovedAlways,
        };
        if request.decision_seq == 0
            && view
                .decision
                .as_ref()
                .is_some_and(|record| record.decision == decision)
        {
            return Ok(Mutation::unchanged(current));
        }
        if current.status != ApprovalState::Pending || current.decision_seq != request.decision_seq
        {
            return Err(ProtocolError::with_data(
                ErrorCode::Conflict,
                json!({"current": current}),
            ));
        }
        if decision == ApprovalDecisionKind::ApprovedAlways {
            if request.scope.is_none() {
                return Err(wire_error(ErrorCode::InvalidParams));
            }
            let broker = session.approval_broker();
            if !broker.can_offer_standing_grant(&request.approval_id)
                || !broker
                    .review_arguments(&request.approval_id)
                    .is_some_and(|args| {
                        arguments_match(&view, &args)
                            && display_without_redaction(
                                &args,
                                kiana_json::js_object::stringify(&args).len(),
                            )
                    })
            {
                return Err(wire_error(ErrorCode::CapabilityDenied));
            }
        }
        let work = if let Some(uid) = &view.record.work_uid {
            Some(
                self.work(&session, uid, context.cancellation)
                    .await?
                    .header(),
            )
        } else {
            None
        };
        check_cancelled(context.cancellation)?;
        let result = match decision {
            ApprovalDecisionKind::Approved => session.approve_work(&request.approval_id).await,
            ApprovalDecisionKind::ApprovedAlways => {
                session.approve_work_standing(&request.approval_id).await
            }
            ApprovalDecisionKind::Denied => {
                session
                    .deny_work(&request.approval_id, request.reason.clone())
                    .await
            }
            ApprovalDecisionKind::Expired => unreachable!(),
        }
        .map_err(|_| wire_error(ErrorCode::Conflict))?;
        let current = approval_cas(&result, &session.session_manager().get_branch(None));
        if !result
            .decision
            .as_ref()
            .is_some_and(|record| record.decision == decision)
        {
            return Err(ProtocolError::with_data(
                ErrorCode::Conflict,
                json!({"current": current}),
            ));
        }
        let payload = value(ApprovalDecided {
            approval_id: request.approval_id.clone(),
            decision: request.decision,
            decision_seq: current.decision_seq,
            decided_by: context.client_id.into(),
            decided_at_ms: context.now_ms,
        })?;
        Ok(Mutation {
            result: current,
            fact: Some(Fact {
                event_type: "approval.decided",
                work,
                payload,
            }),
        })
    }

    async fn expire(&self, context: &RequestContext<'_>) -> ProtocolResult<Vec<Fact>> {
        let Some(session) = (self.session)() else {
            return Ok(Vec::new());
        };
        let entries = session.session_manager().get_branch(None);
        let mut facts = Vec::new();
        for view in fold_approvals(&entries, context.now_ms) {
            if view.status != ApprovalStatus::Expired {
                continue;
            }
            let key = (session.session_id(), view.record.approval_id.clone());
            if crate::lock_unpoisoned(&self.expired).contains(&key) {
                continue;
            }
            let work = if let Some(uid) = &view.record.work_uid {
                let Ok(work) = self.work(&session, uid, context.cancellation).await else {
                    continue;
                };
                Some(work.header())
            } else {
                None
            };
            check_cancelled(context.cancellation)?;
            facts.push((
                key,
                Fact {
                    event_type: "approval.expired",
                    work,
                    payload: value(ApprovalCas {
                        approval_id: view.record.approval_id,
                        status: ApprovalState::Expired,
                        decision_seq: 1,
                    })?,
                },
            ));
        }
        check_cancelled(context.cancellation)?;
        let mut expired = crate::lock_unpoisoned(&self.expired);
        Ok(facts
            .into_iter()
            .filter_map(|(key, fact)| expired.insert(key).then_some(fact))
            .collect())
    }
}
