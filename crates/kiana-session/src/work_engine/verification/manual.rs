use kiana_session_core::work_protocol::commands::AcceptanceKey;

use crate::acceptance::{AcceptanceStatus, terminal_answer};
use crate::subagent::WorkAcceptancePolicy;
use crate::work_d0::control::manual_acceptance::{ManualReviewProof, has_manual_review_contract};

use super::*;

pub(super) fn manual_review_proof(
    record: &WorkEngineRecord,
    report: &CheckWorkReport,
) -> Option<ManualReviewProof> {
    let header = record.legacy.as_ref()?;
    let projected = record.projected_header()?;
    let control = &projected.control;
    let run = header.tip_run()?;
    let result = run.terminal_result()?;
    let worker_check = result.acceptance.as_ref()?;
    let workspace = report.workspace_revision.as_ref()?;
    let workdir = report.workdir.as_ref()?.canonicalize().ok()?;
    let answer = terminal_answer(&result.terminal)?.as_str()?;
    if !has_manual_review_contract(&projected)
        || control.acceptance.key.is_some()
        || control.acceptance.superseded
        || control.budget.accepted_partial
        || control.plan == crate::work_d0::control::PlanDisposition::Rejected
        || control
            .acceptance
            .proof
            .as_ref()
            .is_some_and(|proof| proof.verdict == WorkVerdict::Rejected)
        || run.request.acceptance_policy != WorkAcceptancePolicy::RequirePassed
        || worker_check.policy != WorkAcceptancePolicy::RequirePassed
        || worker_check.report.status != AcceptanceStatus::Passed
        || result.review_gate.is_some()
        || !displayable_reply(answer)
        || !result.evidence.is_empty()
        || report.status != CheckWorkOutcome::Unverifiable
        || report
            .failures
            .iter()
            .any(|failure| failure["code"] != "manual_review")
        || report
            .evidence
            .as_ref()
            .is_none_or(|evidence| evidence.mismatches != 0 || evidence.unverifiable != 0)
    {
        return None;
    }

    let unchecked: Vec<_> = report
        .criteria
        .iter()
        .filter(|item| item.code == "manual_review")
        .map(|item| item.criterion.clone())
        .collect();
    let deterministic = report
        .criteria
        .iter()
        .filter(|item| item.status == "holds")
        .map(|item| item.criterion.trim())
        .collect::<std::collections::BTreeSet<_>>();
    let checked_by_worker: std::collections::BTreeSet<_> = run
        .request
        .acceptance_criteria
        .iter()
        .map(|criterion| criterion.trim())
        .collect();
    if unchecked.is_empty()
        || deterministic != checked_by_worker
        || !deterministic.contains(&kiana_protocol::mesh_sync::relay::work::RUN_ANSWERED_CRITERION)
    {
        return None;
    }

    let key = AcceptanceKey {
        work_uid: record.uid.0.clone(),
        run_id: run.run_id.0.clone(),
        submission_seq: run.run_seq,
        epoch: header.owner_epoch,
        criteria_version: control.intent_revision,
        criteria_hash: sha256_json(&serde_json::json!(header.acceptance_criteria)),
        base: workspace.clone(),
        head: workspace.clone(),
        artifact_digest: sha256_json(&serde_json::json!([workspace, answer])),
        test_source_hash: sha256_json(&serde_json::json!(deterministic)),
        env: "local".into(),
        runner_id: "local".into(),
        verifier_id: Some("local-host".into()),
        policy_version: 1,
        hash_scheme: "sha256-kiana-json".into(),
    };
    Some(ManualReviewProof {
        schema_version: 1,
        key,
        intent_revision: control.intent_revision,
        graph_revision: control.graph_revision,
        workdir: workdir.to_str()?.into(),
        unchecked,
    })
}

fn displayable_reply(answer: &str) -> bool {
    !answer.trim().is_empty()
        && answer.len() <= 8192
        && !answer.chars().any(|ch| {
            (ch.is_control() && !matches!(ch, '\n' | '\t'))
                || matches!(ch, '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_reviewed_reply_cannot_reorder_the_preview() {
        assert!(displayable_reply("第一行\n  第二行"));
        assert!(!displayable_reply("Reordered \u{202e} reply"));
        assert!(!displayable_reply("Isolated \u{2066} command"));
        assert!(!displayable_reply("Terminal \x1b[2J"));
    }
}
