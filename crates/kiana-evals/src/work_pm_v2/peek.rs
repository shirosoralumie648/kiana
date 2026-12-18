//! Exercise the same bounded source and artifact readers used by the personal PM.

pub use kiana_session::work_pm_v2::peek::{
    ArtifactPeek, MAX_PEEK_BYTES, MAX_PEEK_SOURCE_LINES, MAX_PEEK_SOURCE_SCAN_BYTES,
    MAX_PEEKS_PER_TURN, PeekError, PeekReceipt, PeekTurn, SourcePeek,
};

/// Recompute the digest of an artifact segment in an offline evaluation.
pub trait VerifyPeekReceipt {
    fn verify(&self, bytes: &[u8]) -> bool;
}

impl VerifyPeekReceipt for PeekReceipt {
    fn verify(&self, bytes: &[u8]) -> bool {
        self.length == bytes.len()
            && bytes.len() <= MAX_PEEK_BYTES
            && self.sha256 == self.digest(bytes)
    }
}
