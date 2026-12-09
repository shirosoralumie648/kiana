//! Merges adjacent foreground activity entries while preserving event ordering and lane boundaries.

use super::{DeltaEvent, EntryAppended, ForegroundDelta};
use crate::work_protocol::envelope::decode;
use crate::work_protocol::errors::ErrorCode;

/// Time window in milliseconds for coalescing compatible foreground activity entries.
pub const COALESCE_WINDOW_MS: u64 = 30_000;
/// Maximum number of entries retained in one coalesced foreground group.
pub const COALESCE_MAX_ENTRIES: usize = 20;

/// Merge adjacent streaming entries from the same lane. Facts and unknown events
/// form barriers so the resulting stream preserves their relative order.
pub fn coalesce_entries(delta: &mut ForegroundDelta) -> Result<(), ErrorCode> {
    let mut output = Vec::<DeltaEvent>::new();
    let mut group_start = None;
    let mut group_len = 0;
    for mut event in delta.events.iter().cloned() {
        let can_merge = output.last().is_some_and(|previous| {
            previous.event_type == "entry_appended"
                && event.event_type == "entry_appended"
                && previous.work_uid == event.work_uid
                && previous.contract_hash == event.contract_hash
                && previous.seq < event.seq
                && group_len < COALESCE_MAX_ENTRIES
                && group_start
                    .zip(previous.at_ms)
                    .zip(event.at_ms)
                    .is_some_and(|((start, last), next)| {
                        last <= next && next - start <= COALESCE_WINDOW_MS
                    })
        });
        if can_merge {
            let previous = output.last_mut().expect("merge candidate");
            let mut first: EntryAppended = decode(previous.payload.clone())?;
            let last: EntryAppended = decode(event.payload)?;
            union(&mut first.entry_ids, last.entry_ids);
            first.timeline_cursor = last.timeline_cursor;
            if last.work_view.is_some() {
                first.work_view = last.work_view;
            }
            union(&mut previous.ids, std::mem::take(&mut event.ids));
            union(
                &mut previous.invalidates,
                std::mem::take(&mut event.invalidates),
            );
            union(
                &mut previous.evidence_refs,
                std::mem::take(&mut event.evidence_refs),
            );
            previous.seq = event.seq;
            previous.at_ms = event.at_ms;
            previous.payload = serde_json::to_value(first).map_err(|_| ErrorCode::InvalidParams)?;
            group_len += 1;
        } else {
            group_start = event.at_ms;
            group_len = 1;
            output.push(event);
        }
    }
    delta.events = output;
    Ok(())
}

fn union(first: &mut Vec<String>, last: Vec<String>) {
    for id in last {
        if !first.contains(&id) {
            first.push(id);
        }
    }
}
