//! Bounded terminal report fields and verified location projection.
use serde::Deserialize;
use serde_json::Value;

use super::super::{ExecCell, FleetContext, FleetError, FleetRead, FleetReceipt, localization};
use crate::subagent::SubagentRunOutcome;

pub(super) fn initial_prompt(context: &FleetContext, resuming: bool) -> Result<String, FleetError> {
    let mut task = context.task();
    let incoming_localization = context
        .handoff()
        .is_some_and(|handoff| !handoff.context.localization.is_empty());
    if localization::enabled(&task) || incoming_localization {
        task.push_str(localization::GUIDANCE);
    }
    if resuming {
        task.push_str("\n\nResume from the existing transcript and confirm the current state of interrupted work.");
    } else if let Some(handoff) = context.handoff() {
        let handoff = serde_json::to_value(handoff).map_err(super::executor_error)?;
        task.push_str("\n\nHandoff evidence from the preceding agent:\n");
        task.push_str(&kiana_json::stringify_native(&handoff));
    }
    Ok(task)
}

pub(super) fn retry_prompt(context: &FleetContext) -> Result<String, FleetError> {
    let mut prompt = initial_prompt(context, false)?;
    prompt.push_str(
        "\n\nThe previous answer did not match the workflow output schema. Return a JSON value that matches it.",
    );
    Ok(prompt)
}

pub(super) async fn read_outcome(
    outcome: &SubagentRunOutcome,
    latest_exec: Option<ExecCell>,
    context: &FleetContext,
) -> FleetRead {
    let text = outcome
        .terminal
        .result
        .as_ref()
        .or(outcome.terminal.error.as_ref());
    let encoded = outcome
        .output
        .clone()
        .or_else(|| text.and_then(|text| kiana_json::parse_native(text).ok()));
    let prior = context
        .handoff()
        .map(|handoff| handoff.context.localization)
        .filter(|notes| !notes.is_empty());
    let task = context.task();
    let localization_enabled = prior.is_some() || localization::enabled(&task);
    let mut receipt = encoded
        .clone()
        .and_then(|value| FleetReceipt::deserialize(value).ok())
        .unwrap_or_else(|| FleetReceipt {
            conclusion: if localization_enabled
                && encoded
                    .as_ref()
                    .and_then(|value| value.get("localization"))
                    .is_some()
            {
                encoded
                    .as_ref()
                    .and_then(|value| value.get("conclusion"))
                    .and_then(Value::as_str)
            } else {
                text.map(String::as_str)
            }
            .map(|text| text.chars().take(2048).collect())
            .unwrap_or_else(|| outcome.terminal.terminal.as_str().into()),
            ..Default::default()
        });
    receipt.evidence_refs.extend(
        outcome
            .receipts
            .iter()
            .map(|receipt| format!("tool:{}:{}", receipt.tool, receipt.tool_call_id)),
    );
    let thinking_card = encoded
        .as_ref()
        .and_then(|value| value.get("thinking_card"))
        .and_then(Value::as_str)
        .map(|text| text.chars().take(512).collect());
    let localization = localization::collect(
        prior,
        &task,
        encoded.as_ref(),
        &outcome.receipts,
        &context.cwd(),
        localization::permitted_scope(&context.configuration()),
    );
    let mut output = outcome
        .output
        .clone()
        .or(encoded)
        .or_else(|| outcome.terminal.result.clone().map(Value::String));
    if localization_enabled && let Some(value) = output.as_mut().and_then(Value::as_object_mut) {
        value.remove("localization");
    }
    FleetRead {
        receipt: Some(receipt),
        latest_exec,
        thinking_card,
        diff_summary: worktree_summary(context).await,
        localization,
        output,
    }
}

#[expect(
    clippy::disallowed_methods,
    reason = "git worktree 子进程需保留参数与输出解析语义"
)]
async fn worktree_summary(context: &FleetContext) -> Option<String> {
    let mut git = tokio::process::Command::new("git");
    git.args([
        "--no-optional-locks",
        "status",
        "--porcelain=v1",
        "--untracked-files=normal",
    ])
    .current_dir(context.worktree()?)
    .kill_on_drop(true);
    let output = tokio::time::timeout(std::time::Duration::from_secs(1), git.output())
        .await
        .ok()?
        .ok()?;
    output.status.success().then(|| {
        String::from_utf8_lossy(&output.stdout)
            .chars()
            .take(4096)
            .collect()
    })
}
