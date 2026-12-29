use kiana_agent_core::agent_loop::ToolHookLease;
use sha2::{Digest, Sha256};

/// Hashes of the exact input and output bytes used by an executed file tool.
/// The lease belongs to the current tool call and never enters its result.
pub struct WriteEvidence {
    pub before_sha: Option<String>,
    pub after_sha: String,
}

pub(crate) fn digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

pub(crate) fn record(before_sha: Option<String>, after: &[u8]) {
    if let Some(lease) = ToolHookLease::current() {
        lease.record_effect(WriteEvidence {
            before_sha,
            after_sha: digest(after),
        });
    }
}

pub(crate) fn record_edit(
    read_state: &crate::read::ReadScope,
    path: &std::path::Path,
    before: &[u8],
    after: &[u8],
    full_read: bool,
) {
    read_state.record_write(path, after, full_read);
    record(Some(digest(before)), after);
}
