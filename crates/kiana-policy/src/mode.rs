//! 权限模式。

use std::str::FromStr;

/// 工具调用的权限模式。
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize,
)]
#[serde(rename_all = "kebab-case")]
pub enum PermissionMode {
    /// 只读模式允许工作区内读取、通过检查的内建只读 shell、内建网页查询和计划工具。
    /// 禁止写入。同名扩展不能继承内建工具的授权。
    ReadOnly,
    /// 工作区（默认安全基线）：区内读写与可静态分析的执行允许；区外读/写/执行询问；
    /// 敏感路径由安全地板拒绝；无交互 UI 时询问一律转为拒绝。
    Workspace,
    /// 默认：读允许；其余询问。
    #[default]
    Default,
    /// 接受编辑：工作区内写允许；区外写、执行、网络、MCP/其它询问。
    AcceptEdits,
    /// 全部放行（仍记录决策；灾难性命令也放行）。
    ///
    /// 序列化用 `as_str()` 的 `bypass`（与配置/环境变量一致）；反序列化也接受
    /// 旧拼写 `bypass-permissions`。
    #[serde(rename = "bypass", alias = "bypass-permissions")]
    BypassPermissions,
}

impl PermissionMode {
    /// Order shared by terminal and desktop permission pickers.
    pub const DISPLAY_ORDER: [Self; 5] = [
        Self::Workspace,
        Self::AcceptEdits,
        Self::ReadOnly,
        Self::Default,
        Self::BypassPermissions,
    ];

    /// Concise permission label for the Chinese product UI.
    pub fn ui_label(self) -> &'static str {
        match self {
            Self::Workspace => "工作区内自动",
            Self::AcceptEdits => "改文件不问",
            Self::ReadOnly => "只读",
            Self::Default => "改文件先问",
            Self::BypassPermissions => "跳过权限检查",
        }
    }

    /// Consequences displayed before choosing the mode.
    pub fn ui_summary(self) -> &'static str {
        match self {
            Self::Workspace => "工作区内读写和可分析的命令自动放行，越界时询问",
            Self::AcceptEdits => "工作区内改文件不再询问，命令和联网仍会问",
            Self::ReadOnly => "只允许读取、受限只读命令、内置查询和计划，禁止写入",
            Self::Default => "允许读取，改文件、命令和联网每次先问",
            Self::BypassPermissions => "放行所有工具调用，显式拒绝规则仍生效",
        }
    }

    /// 解析环境变量/配置里的字符串；未知值返回 `None`。
    ///
    /// 别名覆盖了 sandbox 与 Claude Code 的常见拼写：
    /// `plan` → `read-only`，`workspace-write` → `accept-edits`，
    /// `danger-full-access` → `bypass`。
    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "read-only" | "readonly" | "plan" | "ro" => Some(Self::ReadOnly),
            "default" | "ask" => Some(Self::Default),
            "accept-edits" | "acceptedits" | "accept" | "workspace-write" => {
                Some(Self::AcceptEdits)
            }
            "workspace" => Some(Self::Workspace),
            "bypass" | "bypass-permissions" | "bypasspermissions" | "danger-full-access"
            | "danger" | "full-access" => Some(Self::BypassPermissions),
            _ => None,
        }
    }

    /// 稳定字符串。
    pub fn as_str(self) -> &'static str {
        match self {
            Self::ReadOnly => "read-only",
            Self::Workspace => "workspace",
            Self::Default => "default",
            Self::AcceptEdits => "accept-edits",
            Self::BypassPermissions => "bypass",
        }
    }

    /// 给 UI/诊断用的一句话说明。
    pub fn description(self) -> &'static str {
        match self {
            Self::ReadOnly => {
                "allow workspace reads, approved read-only shell commands, built-in web queries and planning tools. No file edits"
            }
            Self::Workspace => {
                "allow reads, edits, and analyzed commands inside the workspace; ask outside; deny credentials"
            }
            Self::Default => "read freely; ask before writes, commands, network, and MCP tools",
            Self::AcceptEdits => {
                "allow edits inside the workspace; ask before commands, network, and outside writes"
            }
            Self::BypassPermissions => "allow every tool call without asking",
        }
    }

    /// 是否是显式的“全部放行”。
    pub fn is_bypass(self) -> bool {
        matches!(self, Self::BypassPermissions)
    }
}

impl FromStr for PermissionMode {
    type Err = ();

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        Self::parse(value).ok_or(())
    }
}

impl std::fmt::Display for PermissionMode {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(self.as_str())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn serde_spelling_matches_as_str() {
        for mode in [
            PermissionMode::ReadOnly,
            PermissionMode::Workspace,
            PermissionMode::Default,
            PermissionMode::AcceptEdits,
            PermissionMode::BypassPermissions,
        ] {
            let value = serde_json::to_value(mode).expect("serialize");
            let json = kiana_json::stringify(&value);
            assert_eq!(json, format!("\"{}\"", mode.as_str()));
            let back: PermissionMode = serde_json::from_str(&json).expect("deserialize");
            assert_eq!(back, mode);
        }
        // 旧拼写仍可反序列化。
        let legacy: PermissionMode =
            serde_json::from_str("\"bypass-permissions\"").expect("legacy alias");
        assert_eq!(legacy, PermissionMode::BypassPermissions);
    }
}
