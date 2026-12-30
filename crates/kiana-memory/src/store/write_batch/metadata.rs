use super::*;

pub(super) fn replacement(
    store: &MemoryStore,
    current: &MemoryEntry,
    draft: MemoryEntryDraft,
    metadata: Option<&EntryMetadataChange>,
    now_ms: u64,
) -> MemoryResult<MemoryEntry> {
    // A recall hold is metadata-only, including for legacy entries whose body
    // would be altered by today's redaction rules on an ordinary replacement.
    let mut next = if matches!(
        metadata,
        Some(
            EntryMetadataChange::RecallHold(_)
                | EntryMetadataChange::PreferenceScope(_)
                | EntryMetadataChange::Aliases(_)
        )
    ) {
        current.with_replacement(current.to_draft())
    } else {
        current.with_replacement(draft)
    };
    next.ttl_started_at_ms
        .get_or_insert_with(|| store.entry_mtime_ms(&current.id));
    apply_entry_metadata(store, &mut next, metadata, now_ms)?;
    Ok(next)
}

pub(super) fn apply_entry_metadata(
    store: &MemoryStore,
    entry: &mut MemoryEntry,
    metadata: Option<&EntryMetadataChange>,
    now_ms: u64,
) -> MemoryResult<()> {
    match metadata {
        Some(EntryMetadataChange::Write(options)) => {
            if let Some(value) = options.valid_from_ms {
                entry.valid_from_ms = Some(value);
            }
            if let Some(value) = options.valid_until_ms {
                entry.valid_until_ms = Some(value);
            }
            if let Some(volatility) = options.volatility {
                entry.volatility = volatility;
            }
            if let Some(id) = &options.superseded_by {
                entry.superseded_by = Some(id.clone());
            }
            if !options.references.is_empty() {
                let paths = store.paths();
                let (Some(workspace), Some(fingerprint)) =
                    (paths.workspace(), paths.reference_fingerprint())
                else {
                    return Err(MemoryError::InvalidArgument(
                        "code references require a repository-bound store".into(),
                    ));
                };
                entry.references = capture_references(workspace, &options.references)?;
                entry.repo_fingerprint = Some(fingerprint);
                entry.state_anchors = None;
                entry.volatility = MemoryVolatility::Volatile;
                entry.last_verified_at_ms = Some(now_ms);
            }
        }
        Some(EntryMetadataChange::PreferenceScope(scope)) => {
            entry.preference_scope.clone_from(scope)
        }
        Some(EntryMetadataChange::Aliases(aliases)) => entry.aliases.clone_from(aliases),
        Some(EntryMetadataChange::RecallHold(until)) => entry.withheld_until_ms = *until,
        Some(EntryMetadataChange::Refresh { now_ms }) => {
            let paths = store.paths();
            if !verify_entry_anchors(
                entry,
                paths.workspace(),
                paths.reference_fingerprint().as_deref(),
            ) {
                return Err(MemoryError::InvalidArgument(
                    "memory evidence changed. Update its fact or references before revalidation"
                        .into(),
                ));
            }
            if let Some(workspace) = paths.workspace().filter(|_| !entry.references.is_empty()) {
                refresh_references(entry, workspace)?;
            }
            entry.last_verified_at_ms = Some(entry.last_verified_at_ms.unwrap_or(0).max(*now_ms));
            entry.requires_reverification = false;
        }
        Some(EntryMetadataChange::Restore(previous)) => {
            entry.valid_from_ms = previous.valid_from_ms;
            entry.valid_until_ms = previous.valid_until_ms;
            entry.superseded_by.clone_from(&previous.superseded_by);
            entry.volatility = previous.volatility;
            entry.state_anchors.clone_from(&previous.state_anchors);
            entry.ttl_started_at_ms = previous.ttl_started_at_ms.or(entry.ttl_started_at_ms);
            entry.last_verified_at_ms = previous.last_verified_at_ms;
            entry.requires_reverification = previous.requires_reverification;
            entry.withheld_until_ms = previous.withheld_until_ms;
            entry
                .preference_scope
                .clone_from(&previous.preference_scope);
            entry.aliases.clone_from(&previous.aliases);
            entry
                .repo_fingerprint
                .clone_from(&previous.repo_fingerprint);
            entry.references.clone_from(&previous.references);
        }
        None => {}
    }
    if entry.revision == 1
        && entry.volatility == MemoryVolatility::Static
        && entry.last_verified_at_ms.is_none()
    {
        entry.last_verified_at_ms = Some(now_ms);
    }
    entry.validate()
}
