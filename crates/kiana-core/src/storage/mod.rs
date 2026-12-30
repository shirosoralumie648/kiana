//! Document transactions and storage shared by the session host.

mod document;
mod memory;
pub mod session;

#[cfg(not(target_arch = "wasm32"))]
pub(crate) mod file_durability;
#[cfg(not(target_arch = "wasm32"))]
pub mod jsonl;
#[cfg(not(target_arch = "wasm32"))]
pub mod record_store;
#[cfg(not(target_arch = "wasm32"))]
pub mod workflow_checkpoint;

pub use document::{
    DocDefinition, DocDraft, DocFamilyToken, DocTarget, DocToken, DocumentSemantics, define_doc,
    define_doc_family,
};
pub use memory::MemoryStorage;
pub use session::{CommitOptions, DocumentReader, Session, SessionChange, Tx};

pub type JsonValue = serde_json::Value;
pub type JsonObject = indexmap::IndexMap<String, JsonValue>;
pub type BoxError = Box<dyn std::error::Error + Send + Sync>;

const MAX_SAFE_INTEGER: i64 = 9_007_199_254_740_991;
