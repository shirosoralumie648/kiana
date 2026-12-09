//! AI client identity follows the Kiana workspace release version.
//!
//! Detailed HTTP user agents and the extension compatibility module expose
//! this version. Callers can supply their own version through the client
//! identity API.

/// Kiana release version used by the AI client.
pub const KIANA_AI_VERSION: &str = env!("CARGO_PKG_VERSION");
