//! Kiana 桌面端核心库（`Send`，不依赖 `tauri`）。
//!
//! 承载 HTTP sidecar 监管、`desktop.json` 持久化、
//! 协议快照/增量回放、结构化 `UiError`、深链 5 态校验以及 R8/R9 更新验签与回滚。

pub mod deep_link;
pub mod desktop_state;
pub mod mesh_bridge;
pub mod protocol;
pub mod redact {
    //! Redaction helpers used when desktop clients display diagnostic or protocol text.

    pub use kiana_core::redact::{
        RedactionSummary, redact, redact_with_homes, redact_with_summary,
    };
}
pub mod sidecar;
pub mod sync_status;
pub mod update_policy;

pub use deep_link::{LinkResolution, PreselectTarget, resolve_link};
pub use desktop_state::{DesktopStateError, DesktopStateV1, LayoutMode, WindowBounds};
pub use protocol::{
    ForegroundDelta, ForegroundSnapshot, ForegroundStateEngine, OperationMap, SyncStatus, UiError,
    protocol_ui_error,
};
pub use redact::{RedactionSummary, redact, redact_with_summary};
pub use sidecar::{
    DaemonEndpoint, HttpSidecarSupervisor, SidecarConfig, SidecarFailure, SidecarState,
    SidecarStatus, generate_host_token,
};
pub use update_policy::{
    Ed25519SignatureVerifier, SignatureVerifier, StagedUpdate, UpdateError, UpdateManifest,
    UpdatePolicy, UpdateStageStatus,
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn public_types_are_send() {
        fn assert_send<T: Send>() {}
        assert_send::<SidecarConfig>();
        assert_send::<SidecarFailure>();
        assert_send::<SidecarState>();
        assert_send::<SidecarStatus>();
        assert_send::<HttpSidecarSupervisor>();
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
        assert_send::<Ed25519SignatureVerifier>();
        assert_send::<Box<dyn SignatureVerifier>>();
        assert_send::<StagedUpdate>();
        assert_send::<UpdateError>();
    }
}
pub use kiana_core::tracing_init::init_stderr_tracing;
