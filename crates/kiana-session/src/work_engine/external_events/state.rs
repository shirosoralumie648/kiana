use super::*;

pub(super) fn insert_event(
    doc: &mut Document,
    id: &str,
    revision: u64,
    event: ExternalEvent,
) -> Result<bool, WorkEngineError> {
    let subscription = active(doc, id, revision)?;
    if event.source != subscription.spec.source
        || event.kind != subscription.spec.kind
        || event.source_revision != subscription.spec.source_revision
    {
        return Err(invalid("Event does not match the confirmed subscription."));
    }
    if let Some(existing) = doc
        .entries
        .iter()
        .find(|entry| entry.subscription_id == id && entry.event.id == event.id)
    {
        let mut previous = existing.event.clone();
        previous.delivered_at_ms = event.delivered_at_ms;
        return if previous == event {
            Ok(false)
        } else {
            Err(invalid("Event ID was reused with different data."))
        };
    }
    let content_bytes: usize = doc
        .entries
        .iter()
        .map(|entry| entry.event.content.len())
        .sum();
    if doc.entries.len() >= 10_000
        || content_bytes.saturating_add(event.content.len()) > 8 * 1024 * 1024
    {
        return Err(invalid("External event inbox is full."));
    }
    doc.entries.push(Entry {
        subscription_id: id.into(),
        event,
        attempts: 0,
        claim: None,
        receipt: None,
    });
    Ok(true)
}

pub(super) fn claim_event(
    doc: &mut Document,
    id: &str,
    revision: u64,
    event_id: &str,
    source_revision: u64,
    now_ms: i64,
) -> Result<EventClaim, WorkEngineError> {
    if !safe_time(now_ms) {
        return Err(invalid("Invalid claim time."));
    }
    let expires_at_ms = now_ms
        .checked_add(LEASE_MS)
        .filter(|expires| safe_time(*expires))
        .ok_or_else(|| invalid("Invalid claim time."))?;

    let subscription = active(doc, id, revision)?;
    if subscription.spec.source_revision != source_revision {
        return Err(invalid("Source version changed."));
    }
    let entry = entry_mut(doc, id, event_id)?;
    if now_ms < entry.event.delivered_at_ms
        || entry.event.source_revision != source_revision
        || entry.receipt.is_some()
        || entry.attempts >= MAX_ATTEMPTS
        || entry
            .claim
            .as_ref()
            .is_some_and(|claim| now_ms < claim.expires_at_ms)
    {
        return Err(invalid("Event cannot be claimed."));
    }
    entry.attempts += 1;
    let claim = EventClaim {
        subscription_id: id.into(),
        subscription_revision: revision,
        event_id: event_id.into(),
        source_revision,
        token: Uuid::new_v4().to_string(),
        claimed_at_ms: now_ms,
        expires_at_ms,
        event: entry.event.clone(),
    };
    entry.claim = Some(claim.clone());
    Ok(claim)
}
