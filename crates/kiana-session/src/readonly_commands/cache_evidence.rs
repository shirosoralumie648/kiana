//! Do not turn unknown historical cache readings into a cost claim.

use kiana_agent_core::AgentMessage;
use kiana_ai::types::Message;
use kiana_session_core::cache_stats::{ModelPriceSource, RecentCacheMiss};
use kiana_session_core::session_manager::SessionEntry;

pub(super) fn recent_cache_miss(
    entries: &[SessionEntry],
    prices: &dyn ModelPriceSource,
    ttl: f64,
) -> Option<RecentCacheMiss> {
    // The legacy detector derives its baseline and miss from adjacent usage
    // records. A missing read in either can fabricate a miss and a dollar value.
    // Be conservative for mixed and legacy histories until the detector itself
    // can carry per-record evidence through its complete scan.
    for entry in entries {
        let SessionEntry::Message(message) = entry else {
            continue;
        };
        match &message.message {
            AgentMessage::Standard(Message::Assistant(assistant)) => {
                let evidence = assistant.usage.cache_read_evidence?.checked();
                if evidence.reported_requests == 0
                    || evidence.unreported_requests > 0
                    || evidence.legacy_unknown
                {
                    return None;
                }
            }
            AgentMessage::Custom(_) if message.message.role() == "assistant" => return None,
            _ => {}
        }
    }
    kiana_session_core::cache_stats::recent_cache_miss(entries, prices, ttl)
}
