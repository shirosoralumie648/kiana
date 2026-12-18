//! 声明权限与工具授权对象可接受的键和值，供严格配置校验使用。

use super::{FieldKind, FieldSchema};

pub(in crate::settings) fn permissions_schema(rule: FieldSchema) -> FieldSchema {
    FieldSchema::object([
        ("mode", FieldSchema::leaf(FieldKind::PermissionMode)),
        ("defaultMode", FieldSchema::leaf(FieldKind::PermissionMode)),
        ("authorization", tool_authorization_schema()),
        ("rules", FieldSchema::array(rule)),
        ("allow", FieldSchema::array(FieldSchema::any())),
        ("deny", FieldSchema::array(FieldSchema::any())),
        ("ask", FieldSchema::array(FieldSchema::any())),
        ("addDirs", FieldSchema::array(FieldSchema::string())),
        ("workspaceRoots", FieldSchema::array(FieldSchema::string())),
        ("disableBypassPermissionsMode", FieldSchema::disable_flag()),
        (
            "disable_bypass_permissions_mode",
            FieldSchema::disable_flag(),
        ),
        (
            "additionalDirectories",
            FieldSchema::array(FieldSchema::string()),
        ),
        (
            "enabledMcpjsonServers",
            FieldSchema::array(FieldSchema::string()),
        ),
        (
            "disabledMcpjsonServers",
            FieldSchema::array(FieldSchema::string()),
        ),
        // managed policy 键同样可以写在 `permissions` 里（`layers.rs` 的
        // `PolicySettings::from_value` 会同时查两处）。
        ("allowedMcpServers", FieldSchema::array(FieldSchema::any())),
        (
            "allowed_mcp_servers",
            FieldSchema::array(FieldSchema::any()),
        ),
        ("deniedMcpServers", FieldSchema::array(FieldSchema::any())),
        ("denied_mcp_servers", FieldSchema::array(FieldSchema::any())),
        (
            "allowManagedPermissionRulesOnly",
            FieldSchema::disable_flag(),
        ),
        (
            "allow_managed_permission_rules_only",
            FieldSchema::disable_flag(),
        ),
        ("allowManagedHooksOnly", FieldSchema::disable_flag()),
        ("allow_managed_hooks_only", FieldSchema::disable_flag()),
    ])
}

fn tool_authorization_schema() -> FieldSchema {
    FieldSchema::object([
        ("principal", FieldSchema::string()),
        (
            "cedar",
            FieldSchema::object([
                ("policy", FieldSchema::string()),
                ("policyFile", FieldSchema::string()),
                ("managedForbids", FieldSchema::string()),
                ("managedForbidsFile", FieldSchema::string()),
            ]),
        ),
        (
            "oap",
            FieldSchema::object([
                ("passport", FieldSchema::object_any()),
                ("passportFile", FieldSchema::string()),
                ("trustedIssuers", FieldSchema::object_any()),
            ]),
        ),
    ])
}
