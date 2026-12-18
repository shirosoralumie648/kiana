//! Presets and overrides for workspace, execution, and network capabilities.

use super::{KianaOptions, PermissionMode, SandboxMode};

/// 显式声明 Kiana 会话的能力集。
///
/// 这是 CLI 权限与沙箱预设。只读策略仍允许部分内建只读命令，
/// network 控制内建网页获取和搜索工具的拒绝规则，不隔离进程网络。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CapabilitiesConfig {
    /// 必须为 true。CLI 无法表达禁止读取工作区的预设。
    pub read_workspace: bool,
    /// 允许编辑和创建工作区文件。
    pub write_workspace: bool,
    /// 选择 Workspace 模式，要求同时开启工作区写入。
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
    /// 选择 CLI 只读权限和只读沙箱，并拒绝网页获取和搜索工具。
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

impl KianaOptions {
    /// 按声明式能力集配置权限与沙箱边界。永不隐式开启 `BypassPermissions`。
    pub fn capabilities(mut self, capabilities: CapabilitiesConfig) -> Self {
        self.requested_capabilities = Some(capabilities);
        self.permission_mode = Some(capabilities.resolved_permission_mode());
        self.sandbox = Some(capabilities.resolved_sandbox_mode());
        if !capabilities.network {
            for rule in ["tool:web_fetch", "tool:web_search"] {
                if !self.permission_deny.iter().any(|item| item == rule) {
                    self.permission_deny.push(rule.into());
                }
            }
        }
        self
    }
}
