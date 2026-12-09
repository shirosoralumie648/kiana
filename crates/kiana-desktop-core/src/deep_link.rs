//! 深链只提供视图预选所需的信息。
//!
//! 协议解析器只接受 `kiana://w/{work_uid}/r/{run_id}` 与协议声明的查询参数。
//! 调用方必须提供访问权限与时效性的查询，只有查询结果为 `Valid` 才会得到预选目标。

pub use kiana_session_core::work_protocol::sanitize::{
    DeepLink as PreselectTarget, LinkResolution, resolve_link,
};
