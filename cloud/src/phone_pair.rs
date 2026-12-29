//! Short-lived phone pairing state shared by the Worker and native tests.

use serde::{Deserialize, Serialize};

pub(crate) const PAIR_VERSION: u64 = 2;

#[derive(Serialize, Deserialize, Clone)]
pub(crate) struct Pair {
    pub(crate) account: String,
    pub(crate) device: String,
    pub(crate) token_hash: String,
    pub(crate) desktop_pub: String,
    pub(crate) created_at: u64,
    pub(crate) claim_by: u64,
    pub(crate) expires_at: u64,
    // A pairing created before this version can still be revoked or expire normally.
    #[serde(default)]
    pub(crate) version: u64,
    #[serde(default)]
    pub(crate) claimed: bool,
    #[serde(default)]
    pub(crate) phone_pub: Option<String>,
    #[serde(default)]
    pub(crate) revoked: bool,
    #[serde(default)]
    pub(crate) last_seq: u64,
    #[serde(default)]
    pub(crate) last_event_seq: u64,
}

impl Pair {
    pub(crate) fn is_current(&self) -> bool {
        self.version == PAIR_VERSION
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stored_pairs_need_the_current_version_to_resume() {
        let previous = serde_json::json!({
            "account": "account",
            "device": "device",
            "token_hash": "digest",
            "desktop_pub": "desktop",
            "created_at": 1,
            "claim_by": 2,
            "expires_at": 3,
            "claimed": true,
            "phone_pub": "phone",
            "revoked": false,
            "last_seq": 4,
            "last_event_seq": 5,
        });
        let legacy: Pair = serde_json::from_value(previous.clone()).unwrap();
        assert!(!legacy.is_current());
        assert_eq!(legacy.token_hash, "digest");
        assert_eq!(legacy.last_seq, 4);

        let mut current = previous;
        current["version"] = serde_json::json!(PAIR_VERSION);
        let record: Pair = serde_json::from_value(current).unwrap();
        assert!(record.is_current());
    }
}
