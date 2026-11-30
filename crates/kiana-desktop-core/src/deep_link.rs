//! 深链只提供视图预选所需的信息。

pub use kiana_session_core::work_protocol::sanitize::{
    DeepLink as PreselectTarget, LinkResolution, resolve_link,
};

pub fn parse_link(raw: &str) -> Option<PreselectTarget> {
    resolve_link(raw, |_| LinkResolution::Valid).1
}
