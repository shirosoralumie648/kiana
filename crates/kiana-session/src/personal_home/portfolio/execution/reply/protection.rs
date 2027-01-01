//! Resolve the reason only inside the original project. A cross-project
//! receipt has codes and clause IDs, never file paths or assistant text.
use super::*;

const AUDIT: &str = "kiana.work.verification";

// record_work_verification_audit writes a decimal string, never a JSON number.
fn matches_work_id(value: &serde_json::Value, work_id: WorkId) -> bool {
    let canonical = work_id.0.to_string();
    value.as_str() == Some(canonical.as_str())
}

#[test]
fn audit_requires_the_exact_decimal_work_id_string() {
    let id = WorkId(42);
    assert!(matches_work_id(&serde_json::json!("42"), id));
    assert!(!matches_work_id(&serde_json::json!(42), id));
    assert!(!matches_work_id(&serde_json::Value::Null, id));
    for text in ["43", "042", "+42", "42 "] {
        assert!(!matches_work_id(&serde_json::json!(text), id), "{text}");
    }
}

pub(super) fn failure(
    manager: &SessionManager,
    work: &WorkHeader,
    ticket: &Ticket,
) -> Option<String> {
    let receipt = ticket.receipt.as_ref()?;
    let run = receipt.run_id.as_deref()?;
    let progress = receipt.progress.as_ref()?;
    let revision = progress.workspace_revision.as_deref()?;
    if work.state != WorkLifecycle::Rejected
        || work.control.acceptance.superseded
        || !progress
            .prohibitions
            .iter()
            .any(|p| p.outcome.result().0 == "failed")
    {
        return None;
    }
    if let Some(proof) = &work.control.acceptance.proof {
        if proof.run_id.as_deref() != Some(run)
            || proof.verdict.as_str() != "rejected"
            || proof.workspace_revision.as_deref() != Some(revision)
            || proof.prohibitions != progress.prohibitions
        {
            return None;
        }
        return proof.reasons.iter().find_map(|line| reason(line));
    }
    // PM verification can settle a submission without a control proof.
    // Use only the latest audit for this Work on the visible branch. Never
    // skip a newer mismatching Run to find an older plausible explanation.
    let data = latest_audit(manager, work)?;
    if data["source"] != AUDIT
        || data["decidedBy"] != "verifier"
        || !matches_work_id(&data["workId"], work.work_id)
        || data["runId"] != run
        || data["verdict"] != "rejected"
        || data["workspaceRevision"] != revision
        || data["criteria"] != serde_json::json!(work.acceptance_criteria)
        || data["prohibitions"] != serde_json::json!(progress.prohibitions)
    {
        return None;
    }
    data["reasons"]
        .as_array()?
        .iter()
        .filter_map(|v| v.as_str())
        .find_map(reason)
}

fn reason(line: &str) -> Option<String> {
    (line.starts_with("不通过：")
        && line.len() <= 512
        && !line.chars().any(char::is_control)
        && display_text(line).0 == line)
        .then(|| line.to_owned())
}

pub(super) fn latest_audit<'a>(
    manager: &'a SessionManager,
    work: &WorkHeader,
) -> Option<&'a serde_json::Value> {
    work_branch_rev(manager).find_map(|entry| {
        let SessionEntry::Custom(tag) = entry else {
            return None;
        };
        if tag.custom_type != AUDIT {
            return None;
        }
        let data = tag.data.as_ref()?;
        (data["workUid"] == work.work_uid).then_some(data)
    })
}
