//! Stable, opaque identities for local approval instances.
use super::{ApprovalView, args_digest, parse_request};
use kiana_session_core::session_manager::SessionEntry;

/// Derive an opaque identity from a versioned secret and the full recorded facts.
pub fn approval_instance_id(entries: &[SessionEntry], view: &ApprovalView) -> Option<String> {
    let id = &view.record.approval_id;
    if entries
        .iter()
        .filter_map(parse_request)
        .filter(|r| &r.approval_id == id)
        .count()
        != 1
    {
        return None;
    }
    let mut nonces = entries.iter().filter_map(|entry| {
        let SessionEntry::Custom(entry) = entry else {
            return None;
        };
        if entry.custom_type != "kiana.approval.instance.v1" {
            return None;
        }
        let data = entry.data.as_ref()?;
        (data.get("approvalId")?.as_str()? == id)
            .then(|| data.get("nonce")?.as_str())
            .flatten()
    });
    let nonce = nonces.next()?;
    if nonces.next().is_some() || uuid::Uuid::parse_str(nonce).is_err() {
        return None;
    }
    Some(args_digest(
        &serde_json::json!({"nonce":nonce,"record":view.record,"summary":view.argument_summary}),
    ))
}
