use super::*;

pub(super) const MAX_SAFE_INTEGER: i64 = 9_007_199_254_740_991;

pub(super) fn safe_time(value: i64) -> bool {
    (0..=MAX_SAFE_INTEGER).contains(&value)
}

pub(super) fn invalid(message: &str) -> WorkEngineError {
    WorkEngineError::Invalid(message.into())
}
pub(super) fn validate_spec(spec: &SubscriptionSpec) -> Result<(), WorkEngineError> {
    if spec.source_revision > MAX_SAFE_INTEGER as u64
        || [&spec.source, &spec.kind, &spec.action]
            .iter()
            .any(|s| s.trim().is_empty() || s.len() > 512)
    {
        return Err(invalid("Invalid subscription."));
    }
    Ok(())
}
pub(super) fn validate_event(event: &ExternalEvent) -> Result<(), WorkEngineError> {
    if event.version != VERSION
        || event.source_revision > MAX_SAFE_INTEGER as u64
        || !safe_time(event.occurred_at_ms)
        || !safe_time(event.delivered_at_ms)
        || event.id.len() > 256
        || !event.id.bytes().all(|byte| byte.is_ascii_graphic())
        || [&event.id, &event.source, &event.kind]
            .iter()
            .any(|s| s.trim().is_empty() || s.len() > 512)
        || event.content.len() > 65_536
    {
        return Err(invalid("Invalid external event envelope."));
    }
    Ok(())
}
pub(super) fn subscription_mut<'a>(
    doc: &'a mut Document,
    id: &str,
) -> Result<&'a mut EventSubscription, WorkEngineError> {
    doc.subscriptions
        .iter_mut()
        .find(|s| s.id == id)
        .ok_or_else(|| invalid("Unknown subscription."))
}
pub(super) fn active<'a>(
    doc: &'a Document,
    id: &str,
    revision: u64,
) -> Result<&'a EventSubscription, WorkEngineError> {
    let subscription = doc
        .subscriptions
        .iter()
        .find(|s| s.id == id)
        .ok_or_else(|| invalid("Unknown subscription."))?;
    if subscription.status != SubscriptionStatus::Active || subscription.revision != revision {
        return Err(invalid("Subscription is inactive or changed."));
    }
    Ok(subscription)
}
pub(super) fn entry_mut<'a>(
    doc: &'a mut Document,
    id: &str,
    event_id: &str,
) -> Result<&'a mut Entry, WorkEngineError> {
    doc.entries
        .iter_mut()
        .find(|e| e.subscription_id == id && e.event.id == event_id)
        .ok_or_else(|| invalid("Unknown event."))
}
pub(super) fn validate_claim(
    doc: &Document,
    claim: &EventClaim,
    now_ms: i64,
) -> Result<(), WorkEngineError> {
    let subscription = active(doc, &claim.subscription_id, claim.subscription_revision)?;
    if subscription.spec.source_revision != claim.source_revision
        || now_ms < claim.claimed_at_ms
        || now_ms >= claim.expires_at_ms
    {
        return Err(invalid("Claim expired or source changed."));
    }
    let entry = doc
        .entries
        .iter()
        .find(|e| e.subscription_id == claim.subscription_id && e.event.id == claim.event_id)
        .ok_or_else(|| invalid("Unknown event."))?;
    if entry.receipt.is_some() || entry.claim.as_ref() != Some(claim) || entry.event != claim.event
    {
        return Err(invalid("Claim is no longer current."));
    }
    Ok(())
}

pub(super) fn validate_document(doc: &Document) -> Result<(), WorkEngineError> {
    use std::collections::BTreeSet;

    if doc.subscriptions.len() > 1_000 || doc.entries.len() > 10_000 {
        return Err(invalid("Corrupt external event inbox capacity."));
    }
    let mut subscriptions = BTreeSet::new();
    for sub in &doc.subscriptions {
        validate_spec(&sub.spec)?;
        if sub.id.is_empty()
            || !subscriptions.insert(&sub.id)
            || sub.revision == 0
            || sub.revision > MAX_SAFE_INTEGER as u64
        {
            return Err(invalid("Corrupt subscription identity or revision."));
        }
    }
    let mut identities = BTreeSet::new();
    let mut bytes = 0usize;
    for entry in &doc.entries {
        validate_event(&entry.event)?;
        let sub = doc
            .subscriptions
            .iter()
            .find(|sub| sub.id == entry.subscription_id)
            .ok_or_else(|| invalid("Event subscription missing."))?;
        if !identities.insert((&entry.subscription_id, &entry.event.id))
            || entry.event.source != sub.spec.source
            || entry.event.kind != sub.spec.kind
            || entry.attempts > MAX_ATTEMPTS
        {
            return Err(invalid("Corrupt event identity or attempts."));
        }
        bytes = bytes.saturating_add(entry.event.content.len());
        if bytes > 8 * 1024 * 1024 {
            return Err(invalid("Corrupt event content capacity."));
        }
        if let Some(claim) = &entry.claim {
            if claim.subscription_id != entry.subscription_id
                || claim.event_id != entry.event.id
                || claim.source_revision != entry.event.source_revision
                || claim.event != entry.event
                || claim.token.is_empty()
                || claim.subscription_revision == 0
                || claim.subscription_revision > sub.revision
                || !safe_time(claim.claimed_at_ms)
                || !safe_time(claim.expires_at_ms)
                || claim.claimed_at_ms < entry.event.delivered_at_ms
                || claim.expires_at_ms <= claim.claimed_at_ms
                || entry.attempts == 0
            {
                return Err(invalid("Corrupt event claim."));
            }
        }
        if let Some(receipt) = &entry.receipt {
            if entry.claim.is_none()
                || receipt.subscription_id != entry.subscription_id
                || receipt.event_id != entry.event.id
                || receipt.source_revision != entry.event.source_revision
                || !safe_time(receipt.processed_at_ms)
                || receipt.processed_at_ms < entry.event.delivered_at_ms
            {
                return Err(invalid("Corrupt event receipt."));
            }
            match &receipt.result {
                ExternalEventResult::Processed { affected_work_uids }
                    if affected_work_uids.len() > 1
                        || affected_work_uids.iter().any(|uid| uid != &doc.work_uid) =>
                {
                    return Err(invalid("Corrupt receipt Work identity."));
                }
                ExternalEventResult::Ignored { reason }
                    if reason.trim().is_empty() || reason.len() > 4096 =>
                {
                    return Err(invalid("Corrupt receipt reason."));
                }
                _ => {}
            }
        }
    }
    Ok(())
}
