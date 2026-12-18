//! Use the existing finding and evidence handles to expose the last Work
//! workflow. These are recorded exits, not an independent verification verdict.

use super::*;
use kiana_session_core::work_protocol::partitions::{AcceptanceFinding, FindingSeverity};

impl LiveWork {
    pub(super) fn add_workflow_findings(&self, snapshot: &mut AcceptanceSnapshot) {
        let Some(key) = &snapshot.acceptance_key else {
            return;
        };
        let Some(tip) = self
            .legacy
            .as_ref()
            .and_then(StoredHeader::tip_run)
            .filter(|run| run.run_id.0 == key.run_id)
        else {
            return;
        };
        let checks = tip.workflow_checks();
        for check in checks.into_iter().rev().take(32).rev() {
            let exit = check
                .exit_code
                .map_or_else(|| "—".to_string(), |code| code.to_string());
            let (severity, key) = if check.succeeded {
                (FindingSeverity::P3, "work.workflow.command_completed")
            } else {
                (FindingSeverity::P1, "work.workflow.command_failed")
            };
            snapshot.findings.push(AcceptanceFinding {
                severity: severity.into(),
                message_key: key.into(),
                message_args: vec![check.title, exit, tip.run_id.0.clone()],
                evidence_refs: vec![evidence_id(&tip.run_id.0, check.seq)],
            });
        }
    }
}
