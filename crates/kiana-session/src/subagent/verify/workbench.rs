//! Open only the payload indicated by a verified receipt in this exact Run.
//! Caller-controlled paths, artifact URLs and arbitrary store lookups are not accepted.

use super::*;

pub(crate) fn workbench_output(
    result: &WorkResult,
    seq: u64,
    expected: &WorkReceiptExpectation<'_>,
    agent_dir: &Path,
    store: Option<&ArtifactStore>,
) -> Option<String> {
    let key = crate::receipt::load_receipt_verifying_key(agent_dir).ok()?;
    let evidence = result.evidence.iter().find(|item| item.seq == seq)?;
    let (context, _, args, output) =
        authenticate_evidence(evidence, result, Some(&key), Some(expected), store).ok()?;
    if context.workspace_revision.is_none()
        || context.workspace_revision != expected.workspace_revision
        || verify_complete_evidence(evidence, args.as_ref(), output.as_ref()).verdict
            != EvidenceVerdict::Verified
    {
        return None;
    }
    // Expose display text only. Never project tool arguments, binary content,
    // extension metadata or the storage location of a detached artifact.
    let output = output?;
    let text = if let Some(blocks) = output.get("content").and_then(JsonValue::as_array) {
        blocks
            .iter()
            .filter_map(|block| block.get("text")?.as_str())
            .collect::<Vec<_>>()
            .join("\n")
    } else {
        output
            .as_str()
            .or_else(|| output.get("text")?.as_str())?
            .to_owned()
    };
    (!text.is_empty()).then_some(text)
}
