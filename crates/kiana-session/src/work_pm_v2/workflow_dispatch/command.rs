//! Only a session-backed command can produce a Work receipt. The checkpoint
//! stores the signed claim separately from command stdout and workflow inputs.

use kiana_core::shell::shell_quote;
use serde_json::json;

use super::*;
use crate::receipt::{ReceiptContext, ReceiptSigner, workspace_head};
use crate::subagent::result::spill_evidence_value;
use crate::subagent::work::WorkEvidence;
use crate::workflow::{CommandProof, CommandStep};

impl WorkWorkflowHost {
    pub(super) async fn governed_command(
        &self,
        run_id: &str,
        node_id: &str,
        seq: u64,
        invocation: CommandInvocation,
        cancel: &CancellationToken,
    ) -> Result<CommandStep, String> {
        // Pure WorkProject embedders have no Work ledger. They continue
        // through the normal permission gate, without a fabricated Run.
        let Some((_, owner, revision)) = self.owner.as_ref() else {
            return Ok(CommandStep {
                output: self.command_with_cancel(invocation, cancel).await?,
                proof: None,
            });
        };
        let host = self
            .command_host
            .as_ref()
            .ok_or("no Work command executor was authorized")?;
        let (session, root) = host.command_session()?;
        let uid = self.work.work_uid();
        let engine = session.work_engine();
        let revision = *revision;
        engine.workflow_contract(uid, revision, owner).await?;
        let record = engine.status_uid(uid).await?;
        // The adopted ledger owns its own terminal events. Never insert a
        // synthetic terminal into a read-only pre-adoption mirror.
        if record.current.is_some() {
            return Ok(CommandStep {
                output: self.command_with_cancel(invocation, cancel).await?,
                proof: None,
            });
        }
        let header = record.legacy.ok_or("Work has no command ledger")?;
        let signer = ReceiptSigner::load_or_create(&session.settings_manager().agent_dir())
            .map_err(|error| error.to_string())?;
        let mut context = ReceiptContext::for_session(owner, &format!("workflow:{run_id}"), root);
        context.bind_work(&uid.0, header.work_id.0, run_id);
        context.workspace_revision_before = context.workspace_revision.take();
        let command = literal_command(&invocation.argv);
        let literal = session.can_attest_workflow_shell();
        let output = self.command_with_cancel(invocation, cancel).await?;
        if literal
            && session.can_attest_workflow_shell()
            && context.workspace_revision_before.is_some()
        {
            context.workspace_revision = workspace_head(root);
        }
        engine.workflow_contract(uid, revision, owner).await?;
        let call_id = format!("workflow:{revision}:{run_id}:{seq}:{node_id}");
        let store = session.artifact_store();
        let capture = |kind, value: &Value| {
            spill_evidence_value(
                store.as_deref(),
                "bash",
                kind,
                &call_id,
                value,
                Some(true),
                context.workspace_revision.as_deref(),
            )
        };
        // The checkpoint store canonicalizes object keys. Sign the same
        // lexical order so restoring a gate cannot reorder a signed payload.
        let (arguments, args_artifact, args_sha256) = capture(
            "arguments",
            &json!({"command": command, "node_id": node_id}),
        );
        let truncated = output.receipt["truncated"].as_bool() != Some(false);
        let (value, output_artifact, output_sha256) = capture(
            "output",
            &json!({
                "exit_code": output.exit_code,
                // Truncated summaries must not masquerade as a complete test run.
                "text": (!truncated).then_some(&output.stdout),
                "truncated": truncated,
            }),
        );
        let mut evidence = WorkEvidence {
            seq,
            tool: "bash".into(),
            tool_call_id: Some(call_id),
            args_sha256,
            output_sha256,
            arguments,
            args_artifact,
            output: value,
            output_artifact,
            status: if output.exit_code == Some(0) {
                "succeeded"
            } else {
                "failed"
            }
            .into(),
            failure_stage: None,
            host_builtin: Some(true),
            signed_receipt: None,
        };
        evidence.signed_receipt = Some(signer.sign(&evidence.binding(&context)));
        Ok(CommandStep {
            output,
            proof: Some(CommandProof {
                work_revision: revision,
                evidence,
                context,
            }),
        })
    }
}

/// Preserve argument boundaries for the shared shell acceptance parser.
fn literal_command(argv: &[String]) -> String {
    argv.iter()
        .map(|arg| {
            if !arg.is_empty()
                && arg
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-_./:".contains(&b))
            {
                arg.clone()
            } else {
                shell_quote(arg)
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}
