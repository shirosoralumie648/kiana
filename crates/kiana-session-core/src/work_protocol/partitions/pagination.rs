//! Shared cursors, validation tags, and conditional response envelopes for partition reads.

use serde::{Deserialize, Serialize};
use serde_json::json;

use super::{FactState, MemoryCandidateState};
use crate::work_protocol::errors::{ErrorCode, ProtocolError};
use crate::work_protocol::foreground::ReceiptStatus;

/// Largest page size that a partition request may use.
pub const MAX_PAGE_LIMIT: u32 = 200;

/// Shared pagination cursor, validation tag, and optional sequence bound.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReadParams {
    pub limit: Option<u32>,
    pub cursor: Option<String>,
    pub etag: Option<String>,
    pub as_of_seq: Option<u64>,
}

impl ReadParams {
    /// Chooses the requested or default page size and clamps it to the supported interval.
    pub fn effective_limit(&self, default: u32) -> u32 {
        self.limit.unwrap_or(default).clamp(1, MAX_PAGE_LIMIT)
    }

    /// Checks that the requested sequence is still available and reports the earliest retained value on expiry.
    pub fn check_retention(&self, earliest_seq: u64) -> Result<(), ProtocolError> {
        if self.as_of_seq.is_some_and(|seq| seq < earliest_seq) {
            return Err(ProtocolError::with_data(
                ErrorCode::RetentionExpired,
                json!({"earliest_seq": earliest_seq}),
            ));
        }
        Ok(())
    }
}

/// Partition read targeting one Work with the shared read options.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkReadParams {
    pub work_uid: String,
    #[serde(flatten)]
    pub page: ReadParams,
}

/// Request for one receipt belonging to a Work.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReceiptReadParams {
    pub work_uid: String,
    pub receipt_id: String,
    #[serde(flatten)]
    pub page: ReadParams,
}

/// Paginated Work receipt request with an optional status filter.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReceiptsListParams {
    pub work_uid: String,
    pub status: Option<ReceiptStatus>,
    #[serde(flatten)]
    pub page: ReadParams,
}

/// Paginated Work facts request with an optional lifecycle filter.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FactsListParams {
    pub work_uid: String,
    pub state: Option<FactState>,
    #[serde(flatten)]
    pub page: ReadParams,
}

/// Paginated memory candidate request with an optional state filter.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemoryCandidatesParams {
    pub work_uid: String,
    pub state: Option<MemoryCandidateState>,
    #[serde(flatten)]
    pub page: ReadParams,
}

/// Request for the context compilation report associated with a Work run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CompileReadParams {
    pub work_uid: String,
    pub run_id: String,
    #[serde(flatten)]
    pub page: ReadParams,
}

/// Sequence watermark, validation tag, and next cursor for a partition page.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PageMeta {
    pub as_of_seq: u64,
    pub etag: String,
    pub next_cursor: Option<String>,
}

/// Typed collection of partition items accompanied by pagination metadata.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReadPage<T> {
    pub items: Vec<T>,
    #[serde(flatten)]
    pub meta: PageMeta,
}

/// Individual partition projection with its sequence and validation tag.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReadView<T> {
    pub view: T,
    pub as_of_seq: u64,
    pub etag: String,
}

/// Read result confirming that a client's validation tag still matches.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NotModified {
    pub not_modified: bool,
    pub as_of_seq: u64,
    pub etag: String,
}

/// A typed partition view or confirmation that the cached view is unchanged.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum ReadResult<T> {
    View(ReadView<T>),
    NotModified(NotModified),
}

/// A typed partition page or confirmation that the cached page is unchanged.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum ReadPageResult<T> {
    Page(ReadPage<T>),
    NotModified(NotModified),
}
