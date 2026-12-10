//! Metadata for administrator policy keys and their alternate spellings.

use super::{
    SchemaFieldKind::{PolicyFlag, PolicyServers, Typed},
    SchemaFieldMeta,
};

pub(super) const POLICY_FIELDS: [SchemaFieldMeta; 13] = [
    SchemaFieldMeta::specialized(
        "allowedHttpHookUrls",
        Typed,
        "允许 HTTP hook 请求的 URL glob 列表，空列表禁止所有请求。",
    ),
    SchemaFieldMeta::specialized(
        "httpHookAllowedEnvVars",
        Typed,
        "允许 HTTP hook 使用的环境变量名称列表。",
    ),
    SchemaFieldMeta::specialized("security", Typed, "HTTP hook 白名单的兼容命名空间。"),
    SchemaFieldMeta::specialized(
        "allowManagedPermissionRulesOnly",
        PolicyFlag,
        "允许与询问规则仅采用管理员层，拒绝规则仍跨层合并。",
    ),
    SchemaFieldMeta::specialized(
        "allow_managed_permission_rules_only",
        PolicyFlag,
        "allowManagedPermissionRulesOnly 的兼容拼写。",
    ),
    SchemaFieldMeta::specialized(
        "allowManagedHooksOnly",
        PolicyFlag,
        "仅采用管理员提供的 hooks。",
    ),
    SchemaFieldMeta::specialized(
        "allow_managed_hooks_only",
        PolicyFlag,
        "allowManagedHooksOnly 的兼容拼写。",
    ),
    SchemaFieldMeta::specialized(
        "disableBypassPermissionsMode",
        PolicyFlag,
        "禁用绕过权限检查的模式。",
    ),
    SchemaFieldMeta::specialized(
        "disable_bypass_permissions_mode",
        PolicyFlag,
        "disableBypassPermissionsMode 的兼容拼写。",
    ),
    SchemaFieldMeta::specialized(
        "allowedMcpServers",
        PolicyServers,
        "管理员允许的 MCP 服务器匹配列表。",
    ),
    SchemaFieldMeta::specialized(
        "allowed_mcp_servers",
        PolicyServers,
        "allowedMcpServers 的兼容拼写。",
    ),
    SchemaFieldMeta::specialized(
        "deniedMcpServers",
        PolicyServers,
        "管理员禁止的 MCP 服务器匹配列表。",
    ),
    SchemaFieldMeta::specialized(
        "denied_mcp_servers",
        PolicyServers,
        "deniedMcpServers 的兼容拼写。",
    ),
];
