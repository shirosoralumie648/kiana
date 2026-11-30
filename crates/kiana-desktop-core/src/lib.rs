//! Kiana 桌面端核心库（`Send`，不依赖 `tauri`）。
//!
//! 承载 WP22/WP23 的跨进程 `HostLink`、sidecar 监管、`desktop.json` 持久化、
//! 协议快照/增量回放、结构化 `UiError`、幂等键、深链 5 态校验以及 R8/R9 更新验签与回滚。

pub mod deep_link;
pub mod desktop_state;
pub mod host_link;
pub mod protocol;
pub mod redact;
pub mod sidecar;
pub mod update_policy;

pub use deep_link::{LinkResolution, PreselectTarget, parse_link, resolve_link};
pub use desktop_state::{DesktopStateError, DesktopStateV1, LayoutMode, WindowBounds};
pub use host_link::{
    HostLink, HostLinkError, MAX_LINE_BYTES, generate_host_token, idempotency_key,
};
pub use protocol::{
    ForegroundDelta, ForegroundSnapshot, ForegroundStateEngine, OperationMap, SyncStatus, UiError,
    protocol_ui_error,
};
pub use redact::redact;
pub use sidecar::{SidecarConfig, SidecarFailure, SidecarState, SidecarStatus, SidecarSupervisor};
pub use update_policy::{
    SignatureVerifier, StagedUpdate, UpdateError, UpdateManifest, UpdatePolicy,
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn public_types_are_send() {
        fn assert_send<T: Send>() {}
        assert_send::<HostLink>();
        assert_send::<HostLinkError>();
        assert_send::<SidecarConfig>();
        assert_send::<SidecarFailure>();
        assert_send::<SidecarState>();
        assert_send::<SidecarStatus>();
        assert_send::<SidecarSupervisor>();
        assert_send::<ForegroundDelta>();
        assert_send::<ForegroundSnapshot>();
        assert_send::<ForegroundStateEngine>();
        assert_send::<OperationMap>();
        assert_send::<SyncStatus>();
        assert_send::<UiError>();
        assert_send::<DesktopStateV1>();
        assert_send::<DesktopStateError>();
        assert_send::<WindowBounds>();
        assert_send::<LayoutMode>();
        assert_send::<LinkResolution>();
        assert_send::<PreselectTarget>();
        assert_send::<UpdateManifest>();
        assert_send::<UpdatePolicy>();
        assert_send::<Box<dyn SignatureVerifier>>();
        assert_send::<StagedUpdate>();
        assert_send::<UpdateError>();
    }
}
