#![deny(missing_docs)]

//! 提供桌面客户端共用的主机管理、状态同步和本地配置。
//!
//! # 这个 crate 解决什么问题
//! 桌面界面需要跟踪本地主机、重放服务端事件及恢复窗口偏好。这里实现可脱离窗口系统
//! 使用的服务，使进程生命周期和状态投影可独立检查。
//!
//! # 在系统中的位置
//! 桌面外壳负责 Tauri 窗口和命令注册。这里启动 `kiana-host`，并使用 Work 控制面的
//! 协议类型解释快照和增量。共享服务无需 Tauri 依赖。
//!
//! # 核心概念与类型
//! [`HttpSidecarSupervisor`] 管理本地主机子进程，[`ForegroundStateEngine`] 把主机事件
//! 投影为界面状态，[`DesktopStateV1`] 保存窗口和布局偏好。
//!
//! # 一次典型调用
//! 桌面用 [`SidecarConfig`] 配置主机，等待可连接的端点，再把读取到的快照与事件交给
//! [`ForegroundStateEngine`]。保存窗口偏好时，外壳把路径提供给 `DesktopStateV1::save`。
//!
//! # 边界与失败模式
//! 主机启动和就绪失败用 [`SidecarFailure`] 报告。事件序号或投影契约不匹配时，同步层
//! 可要求重新获取快照或让相关 Work 进入只读状态。窗口偏好的读写错误由 [`DesktopStateError`] 表示。
//!
//! # 阅读顺序
//! 先看 [`sidecar`]、[`protocol`] 与 [`sync_status`]，再按需查看 [`mesh_bridge`]、
//! [`desktop_state`]、[`deep_link`]、[`update_policy`] 和 [`mod@redact`]。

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
pub use kiana_core::tracing_init::init_stderr_tracing;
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
