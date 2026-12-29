//! Project Work constraints, receipts and verifier findings without changing state.
use super::*;

impl WorkEngine {
    /// Produces a strict 4-layer [`AcceptanceProjection`] directly in-process for a Work UID.
    pub async fn acceptance_projection(
        &self,
        uid: &WorkUid,
        space_id: Option<&str>,
    ) -> Result<AcceptanceProjection, WorkEngineError> {
        let record = self.status_uid(uid).await?;
        let session = self.session();
        let identity = self
            .execution_identity(space_id)
            .with_work_uid(uid.as_str());
        let manager = session.session_manager();
        let cwd = Path::new(manager.get_cwd());
        let current_revision = workspace_fingerprint(cwd);
        let entries = manager.get_branch(None);
        let agent_dir = session.settings_manager().agent_dir();
        let artifact_store = session.artifact_store();

        let lifecycle = record_lifecycle(&record).to_owned();
        let objective = record_objective(&record).unwrap_or_default();
        let control = record
            .current
            .as_ref()
            .map(|w| &w.control)
            .or_else(|| record.legacy.as_ref().map(|w| &w.control));
        let intent_revision = control.map_or(0, |c| c.intent_revision);
        let constraints = record
            .legacy
            .as_ref()
            .map(|w| w.constraints.clone())
            .unwrap_or_default();
        let acceptance_criteria = record
            .legacy
            .as_ref()
            .map(|w| w.acceptance_criteria.clone())
            .unwrap_or_default();
        let must_not = build_must_not(control);
        let run_layer = build_run_layer(&record);
        let (receipt_layer, evidence_rows) = build_receipts(&record, current_revision.as_deref());
        let mut verification_layer = AcceptanceVerificationLayer {
            current_revision: current_revision.clone(),
            ..AcceptanceVerificationLayer::default()
        };
        if let Some(legacy) = &record.legacy
            && legacy
                .tip_run()
                .and_then(|run| run.terminal_result())
                .is_some()
        {
            let check = CheckWorkReport::verify_header_with_artifacts(
                legacy,
                None,
                Some(cwd),
                &agent_dir,
                true,
                artifact_store.as_deref(),
            );
            if let Some(proof) = &check.evidence {
                verification_layer.verified_count = proof
                    .evidence
                    .iter()
                    .filter(|item| item.verdict == EvidenceVerdict::Verified)
                    .count();
                verification_layer.mismatch_count = proof.mismatches;
                verification_layer.unverifiable_count = proof.unverifiable;
            }
            verification_layer.reasons = check
                .failures
                .iter()
                .filter_map(|failure| failure["detail"].as_str().map(str::to_owned))
                .collect();
        }
        if let Some(audit) = latest_verification_audit(&entries, uid.as_str()) {
            verification_layer.verdict = audit["verdict"].as_str().map(str::to_owned);
            verification_layer.tested_revision =
                audit["workspaceRevision"].as_str().map(str::to_owned);
        }
        verification_layer.stale = receipt_layer.stale_receipts > 0
            || match (
                verification_layer.tested_revision.as_deref(),
                current_revision.as_deref(),
            ) {
                // A legacy "+dirty" marker cannot attest today's dirty contents.
                (Some(tested), current) => Some(tested) != current,
                _ => false,
            };

        let settlement_layer = build_settlement_layer(&lifecycle, control);

        Ok(AcceptanceProjection {
            identity,
            work_uid: uid.0.clone(),
            work_id: record.legacy.as_ref().map(|w| w.work_id.0),
            lifecycle,
            objective,
            intent_revision,
            constraints,
            must_not,
            acceptance_criteria,
            run_layer,
            receipt_layer,
            verification_layer,
            settlement_layer,
            evidence_rows,
        })
    }
}

fn build_must_not(
    control: Option<&crate::work_d0::control::WorkControl>,
) -> Vec<GoalMustNotClause> {
    let mut must_not = Vec::new();
    if let Some(goal) = control.and_then(|c| c.goal_contract.as_ref()) {
        for clause in goal.must_not().values() {
            must_not.push(GoalMustNotClause {
                clause_id: clause.id.0.clone(),
                text: Some(clause.text().to_owned()),
                intent_revision: clause.introduced_at.0,
                retired: false,
            });
        }
        for tombstone in goal.tombstones().values() {
            must_not.push(GoalMustNotClause {
                clause_id: tombstone.retired.0.clone(),
                text: None,
                intent_revision: tombstone.at.0,
                retired: true,
            });
        }
        must_not.sort_by_key(|item| (item.intent_revision, item.clause_id.clone()));
    }

    must_not
}

fn build_receipts(
    record: &WorkEngineRecord,
    current_revision: Option<&str>,
) -> (AcceptanceReceiptLayer, Vec<AcceptanceEvidenceRow>) {
    let mut evidence_rows = Vec::new();
    let mut signed_receipts = 0usize;
    let mut artifact_backed_receipts = 0usize;
    let mut stale_receipts = 0usize;
    if let Some(legacy) = &record.legacy
        && let Some(tip) = legacy.tip_run()
        && let Some(result) = tip.terminal_result()
    {
        for item in &result.evidence {
            let signed = item.signed_receipt.is_some();
            if signed {
                signed_receipts += 1;
            }
            let has_artifact = item.args_artifact.is_some() || item.output_artifact.is_some();
            if has_artifact {
                artifact_backed_receipts += 1;
            }
            let scope_rev = result
                .receipt_scopes
                .iter()
                .find(|scope| (scope.first_seq..=scope.last_seq).contains(&item.seq))
                .and_then(|scope| scope.context.workspace_revision.as_deref());
            let stale = match (scope_rev, current_revision) {
                (Some(recorded), Some(current)) => recorded != current,
                _ => false,
            };
            if stale {
                stale_receipts += 1;
            }
            let preview = item
                .output_artifact
                .as_ref()
                .and_then(|art| art.preview.clone())
                .or_else(|| {
                    item.output.as_ref().map(|val| {
                        let text = kiana_json::js_object::stringify(val);
                        truncate_utf8(&text, 256)
                    })
                });
            evidence_rows.push(AcceptanceEvidenceRow {
                seq: item.seq,
                tool: item.tool.clone(),
                tool_call_id: item.tool_call_id.clone(),
                status: item.status.clone(),
                signed,
                args_sha256: item.args_sha256.clone(),
                output_sha256: item.output_sha256.clone(),
                args_artifact: item.args_artifact.clone(),
                output_artifact: item.output_artifact.clone(),
                preview,
                stale,
            });
        }
    }
    let receipt_layer = AcceptanceReceiptLayer {
        total_receipts: evidence_rows.len(),
        signed_receipts,
        artifact_backed_receipts,
        stale_receipts,
    };

    (receipt_layer, evidence_rows)
}

fn build_run_layer(record: &WorkEngineRecord) -> AcceptanceRunLayer {
    if let Some(current) = &record.current {
        let status = match current.lifecycle {
            WorkLifecycleV3::Running => "running",
            WorkLifecycleV3::AwaitingApproval => "awaiting_approval",
            _ if current.run_terminal.is_some() => "terminal",
            _ => "pending",
        };
        let terminal = current.run_terminal.as_ref().map(|t| match t.outcome {
            RunTerminalOutcome::Success => "success".to_owned(),
            RunTerminalOutcome::Failed => "failed".to_owned(),
            RunTerminalOutcome::Suspended => "suspended".to_owned(),
            RunTerminalOutcome::Cancelled => "cancelled".to_owned(),
            RunTerminalOutcome::TimedOut => "timed_out".to_owned(),
            RunTerminalOutcome::Skipped => "skipped".to_owned(),
        });
        return AcceptanceRunLayer {
            run_id: current
                .active_run
                .as_ref()
                .map(|id| id.0.clone())
                .or_else(|| current.run_terminal.as_ref().map(|t| t.run_id.0.clone())),
            status: status.to_owned(),
            terminal,
            started_at_ms: None,
            finished_at_ms: None,
        };
    }
    let Some(legacy) = &record.legacy else {
        return AcceptanceRunLayer {
            status: "pending".to_owned(),
            ..AcceptanceRunLayer::default()
        };
    };
    let Some(tip) = legacy.tip_run() else {
        return AcceptanceRunLayer {
            status: "pending".to_owned(),
            ..AcceptanceRunLayer::default()
        };
    };
    let terminal_result = tip.terminal_result();
    let status = match (legacy.state, terminal_result) {
        (WorkLifecycle::AwaitingApproval, _) => "awaiting_approval",
        (WorkLifecycle::Running, _) => "running",
        (_, Some(_)) => "terminal",
        _ => "pending",
    };
    AcceptanceRunLayer {
        run_id: Some(tip.run_id.0.clone()),
        status: status.to_owned(),
        terminal: terminal_result.map(|res| match res.terminal {
            WorkTerminal::Success { .. } => "success".to_owned(),
            WorkTerminal::Failed { .. } => "failed".to_owned(),
            WorkTerminal::Cancelled { .. } => "cancelled".to_owned(),
            WorkTerminal::TimedOut { .. } => "timed_out".to_owned(),
            _ => "interrupted".to_owned(),
        }),
        started_at_ms: terminal_result.map(|res| res.started_at_ms),
        finished_at_ms: terminal_result.map(|res| res.finished_at_ms),
    }
}

fn build_settlement_layer(
    lifecycle: &str,
    control: Option<&crate::work_d0::control::WorkControl>,
) -> AcceptanceSettlementLayer {
    let settled = matches!(
        lifecycle,
        "accepted" | "user_accepted_unverified" | "closed" | "archived"
    );
    let decider = match lifecycle {
        "accepted" => Some("verifier".to_owned()),
        "user_accepted_unverified" => Some("user_override".to_owned()),
        _ => None,
    };
    let override_reason = control.and_then(|c| c.acceptance.override_reason.clone());
    let allowed_actions = match lifecycle {
        "open" | "rejected" => vec!["acceptance.submit".to_owned()],
        "submitted" => {
            let mut actions = vec![
                "acceptance.verify".to_owned(),
                "acceptance.replan".to_owned(),
                "acceptance.close_or_reconcile".to_owned(),
            ];
            if control
                .and_then(|control| control.manual_review_key())
                .is_some()
            {
                actions.push("acceptance.accept_unverified".to_owned());
            }
            actions
        }
        "needs_manual_reconciliation" => vec!["acceptance.close_or_reconcile".to_owned()],
        "accepted" | "user_accepted_unverified" => vec!["work.close".to_owned()],
        _ => Vec::new(),
    };
    AcceptanceSettlementLayer {
        settled,
        decider,
        override_reason,
        allowed_actions,
    }
}

fn latest_verification_audit<'a>(
    entries: &'a [SessionEntry],
    work_uid: &str,
) -> Option<&'a serde_json::Value> {
    entries.iter().rev().find_map(|entry| {
        let SessionEntry::Custom(custom) = entry else {
            return None;
        };
        (custom.custom_type == "kiana.work.verification")
            .then_some(custom.data.as_ref()?)
            .filter(|data| data["workUid"].as_str() == Some(work_uid))
    })
}
