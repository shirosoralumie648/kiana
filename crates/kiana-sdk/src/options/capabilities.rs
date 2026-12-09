//! Presets and overrides for workspace, execution, and network capabilities.

use super::{PermissionMode, SandboxMode};

/// 显式声明 Kiana 会话的能力集。
///
/// 默认严格只读（`read_workspace = true`，写入、执行和联网均关闭），
/// 避免应用在未声明意图的情况下意外滑向危险全放开权限。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CapabilitiesConfig {
    /// 允许读取工作区文件。
    pub read_workspace: bool,
    /// 允许编辑和创建工作区文件。
    pub write_workspace: bool,
    /// 允许执行本地命令/工具。
    pub execute: bool,
    /// 允许使用网络抓取工具。
    pub network: bool,
}

impl Default for CapabilitiesConfig {
    fn default() -> Self {
        Self::read_only()
    }
}

impl CapabilitiesConfig {
    /// 安全只读基线：仅允许读取工作区，禁止写入、执行与联网。
    pub const fn read_only() -> Self {
        Self {
            read_workspace: true,
            write_workspace: false,
            execute: false,
            network: false,
        }
    }

    /// 允许在工作区范围内读写文件，仍不自动放开任意命令执行。
    pub const fn workspace_write() -> Self {
        Self {
            read_workspace: true,
            write_workspace: true,
            execute: false,
            network: false,
        }
    }

    /// 允许工作区读写与命令执行（仍保留审批/拒绝规则，不开启 `BypassPermissions`）。
    pub const fn workspace_execute() -> Self {
        Self {
            read_workspace: true,
            write_workspace: true,
            execute: true,
            network: false,
        }
    }

    /// Sets whether the session may write workspace files.
    pub const fn with_write_workspace(mut self, enabled: bool) -> Self {
        self.write_workspace = enabled;
        self
    }

    /// Sets whether the session may execute local commands.
    pub const fn with_execute(mut self, enabled: bool) -> Self {
        self.execute = enabled;
        self
    }

    /// Sets whether the session may use network tools.
    pub const fn with_network(mut self, enabled: bool) -> Self {
        self.network = enabled;
        self
    }

    /// 将声明的能力集映射到安全的最小权限模式。永不隐式启用 `BypassPermissions`。
    pub(crate) const fn resolved_permission_mode(self) -> PermissionMode {
        if self.execute {
            PermissionMode::Workspace
        } else if self.write_workspace {
            PermissionMode::AcceptEdits
        } else {
            PermissionMode::ReadOnly
        }
    }

    /// 将声明的能力集映射到对应的最小沙箱模式。
    pub(crate) const fn resolved_sandbox_mode(self) -> SandboxMode {
        if self.write_workspace || self.execute {
            SandboxMode::WorkspaceWrite
        } else {
            SandboxMode::ReadOnly
        }
    }
}
