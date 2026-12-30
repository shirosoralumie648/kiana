//! MCP 配置的脱敏、校验与条目生成。

use std::fs;
use std::path::Path;

use serde_json::{Map, Value};

use crate::import_cli::secrets::{
    collect_secret_values, dedupe_keys, field_is_secret, is_command_value, sanitize_message,
    value_looks_secret,
};
use crate::import_cli::types::{Action, Entry, Item, ItemSpec, Scope, Status, Tool};
use crate::import_cli::util::{canonical_digest, parse_json_no_raw, path_string};

use super::{DiscoverContext, note_source};

const KNOWN_KEYS: &[&str] = &[
    "type",
    "command",
    "args",
    "env",
    "cwd",
    "url",
    "headers",
    "oauth",
    "auth",
    "enabled",
    "description",
    "exposure",
    "toolExposure",
    "timeout",
];

pub fn read_mcp_servers_file(
    ctx: &DiscoverContext,
    tool: Tool,
    scope: Scope,
    source: &Path,
    out: &mut Vec<Entry>,
    sources: &mut Vec<String>,
) {
    if !source.exists() {
        return;
    }
    note_source(sources, source);
    let target = ctx.mcp_target(scope);
    let label = source
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "mcp.json".to_string());
    let text = match fs::read(source)
        .ok()
        .and_then(|bytes| String::from_utf8(bytes).ok())
    {
        Some(text) => text,
        None => {
            push_file_error(
                ctx,
                tool,
                scope,
                source,
                &target,
                &label,
                "无法读取或不是 UTF-8 文本",
                out,
            );
            return;
        }
    };
    let root = match parse_json_no_raw(&text) {
        Ok(value) => value,
        Err(error) => {
            push_file_error(ctx, tool, scope, source, &target, &label, &error, out);
            return;
        }
    };
    let Some(root_map) = root.as_object() else {
        push_file_error(
            ctx,
            tool,
            scope,
            source,
            &target,
            &label,
            "MCP 配置文件根必须是对象",
            out,
        );
        return;
    };
    if let Some(servers) = root_map.get("mcpServers") {
        let location = McpLocation {
            ctx,
            tool,
            scope,
            source,
            target: &target,
        };
        add_servers_value(&location, servers, out, &label);
    }
    for key in root_map.keys() {
        if key == "mcpServers" {
            continue;
        }
        let item = Item::new(
            format!("{}:mcp:{}:{}:{}", tool.as_str(), scope.as_str(), label, key),
            tool,
            ItemSpec {
                kind: "mcp",
                scope,
                source: &path_string(source),
                target: &path_string(&target),
                status: Status::CannotImport,
                reason: &format!("不支持的 MCP 配置键：{key}"),
            },
        );
        out.push(Entry::new(item, Action::None));
    }
}

/// MCP 配置文件所在的位置以及它属于哪个工具和范围。
#[derive(Clone, Copy)]
pub struct McpLocation<'a> {
    pub ctx: &'a DiscoverContext,
    pub tool: Tool,
    pub scope: Scope,
    pub source: &'a Path,
    pub target: &'a Path,
}

pub fn add_servers_value(
    location: &McpLocation<'_>,
    servers: &Value,
    out: &mut Vec<Entry>,
    label: &str,
) {
    let McpLocation {
        tool,
        scope,
        source,
        target,
        ..
    } = *location;
    let Some(servers_map) = servers.as_object() else {
        let item = Item::new(
            format!("{}:mcp:{}:{}", tool.as_str(), scope.as_str(), label),
            tool,
            ItemSpec {
                kind: "mcp",
                scope,
                source: &path_string(source),
                target: &path_string(target),
                status: Status::CannotImport,
                reason: "mcpServers 必须是对象",
            },
        );
        out.push(Entry::new(item, Action::None));
        return;
    };
    for (name, raw) in servers_map {
        add_mcp_entry(location, name, raw, out);
    }
}

#[allow(clippy::too_many_arguments)]
fn push_file_error(
    ctx: &DiscoverContext,
    tool: Tool,
    scope: Scope,
    source: &Path,
    target: &Path,
    label: &str,
    reason: &str,
    out: &mut Vec<Entry>,
) {
    let _ = ctx;
    let item = Item::new(
        format!("{}:mcp:{}:{}", tool.as_str(), scope.as_str(), label),
        tool,
        ItemSpec {
            kind: "mcp",
            scope,
            source: &path_string(source),
            target: &path_string(target),
            status: Status::CannotImport,
            reason,
        },
    );
    out.push(Entry::new(item, Action::None));
}

fn sanitize_env(value: &Value, has_command: &mut bool, secret_keys: &mut Vec<String>) -> Value {
    let Some(env_map) = value.as_object() else {
        return value.clone();
    };
    let mut clean = Map::new();
    for (env_key, env_value) in env_map {
        if let Some(text) = env_value.as_str() {
            if is_command_value(text) {
                *has_command = true;
                clean.insert(env_key.clone(), env_value.clone());
            } else if field_is_secret(env_key, text) {
                secret_keys.push(env_key.clone());
            } else {
                clean.insert(env_key.clone(), env_value.clone());
            }
        } else {
            clean.insert(env_key.clone(), env_value.clone());
        }
    }
    Value::Object(clean)
}

fn sanitize_headers(
    value: &Value,
    stripped_auth: &mut bool,
    secret_keys: &mut Vec<String>,
) -> Value {
    let Some(header_map) = value.as_object() else {
        return value.clone();
    };
    let mut clean = Map::new();
    for (header_name, header_value) in header_map {
        if let Some(text) = header_value.as_str() {
            if field_is_secret(header_name, text) {
                if header_name.eq_ignore_ascii_case("authorization") {
                    *stripped_auth = true;
                }
                secret_keys.push(header_name.clone());
            } else {
                clean.insert(header_name.clone(), header_value.clone());
            }
        } else {
            clean.insert(header_name.clone(), header_value.clone());
        }
    }
    Value::Object(clean)
}

fn sanitize_oauth(value: &Value, secret_keys: &mut Vec<String>) -> Value {
    let Some(oauth_map) = value.as_object() else {
        return value.clone();
    };
    let mut clean = Map::new();
    for (field, field_value) in oauth_map {
        if let Some(text) = field_value.as_str() {
            if field_is_secret(field, text) {
                secret_keys.push(format!("oauth.{field}"));
            } else {
                clean.insert(field.clone(), field_value.clone());
            }
        } else {
            clean.insert(field.clone(), field_value.clone());
        }
    }
    Value::Object(clean)
}

fn sanitize_auth(
    value: &Value,
    auth_provider: &mut Option<String>,
    secret_keys: &mut Vec<String>,
) -> Value {
    let Some(auth_map) = value.as_object() else {
        return value.clone();
    };
    let mut clean = Map::new();
    for (field, field_value) in auth_map {
        if field == "provider" {
            if let Some(provider) = field_value.as_str() {
                *auth_provider = Some(provider.to_string());
            }
            clean.insert(field.clone(), field_value.clone());
        } else if let Some(text) = field_value.as_str() {
            if field_is_secret(field, text) {
                secret_keys.push(format!("auth.{field}"));
            } else {
                clean.insert(field.clone(), field_value.clone());
            }
        } else {
            clean.insert(field.clone(), field_value.clone());
        }
    }
    Value::Object(clean)
}

struct SanitizedMcp {
    sanitized: Map<String, Value>,
    secrets: Vec<String>,
    secret_keys: Vec<String>,
    unknown_keys: Vec<String>,
    has_command: bool,
    needs_login: bool,
    stripped_auth: bool,
    auth_provider: Option<String>,
    fatal_secret: Option<&'static str>,
}

fn sanitize_mcp_fields(raw: &Value, raw_map: &Map<String, Value>) -> SanitizedMcp {
    let mut secrets = Vec::new();
    collect_secret_values(raw, &mut secrets);
    let mut secret_keys: Vec<String> = Vec::new();
    let mut unknown_keys: Vec<String> = Vec::new();
    let mut sanitized = Map::new();
    let mut has_command = false;
    let mut needs_login = false;
    let mut stripped_auth = false;
    let mut auth_provider: Option<String> = None;
    let mut fatal_secret: Option<&'static str> = None;

    for (key, value) in raw_map {
        match key.as_str() {
            "env" => {
                let clean = sanitize_env(value, &mut has_command, &mut secret_keys);
                sanitized.insert(key.clone(), clean);
            }
            "headers" => {
                let clean = sanitize_headers(value, &mut stripped_auth, &mut secret_keys);
                sanitized.insert(key.clone(), clean);
            }
            "oauth" => {
                needs_login = true;
                sanitized.insert(key.clone(), sanitize_oauth(value, &mut secret_keys));
            }
            "auth" => {
                needs_login = true;
                let clean = sanitize_auth(value, &mut auth_provider, &mut secret_keys);
                sanitized.insert(key.clone(), clean);
            }
            "url" | "command" => {
                if let Some(text) = value.as_str() {
                    if value_looks_secret(text) {
                        secret_keys.push(key.clone());
                        fatal_secret = Some(if key == "url" {
                            "URL 包含疑似密钥，请先改用环境变量"
                        } else {
                            "命令包含疑似密钥，请先移除"
                        });
                    } else {
                        sanitized.insert(key.clone(), value.clone());
                    }
                } else {
                    sanitized.insert(key.clone(), value.clone());
                }
            }
            other if KNOWN_KEYS.contains(&other) => {
                sanitized.insert(key.clone(), value.clone());
            }
            other => {
                if let Some(text) = value.as_str()
                    && field_is_secret(other, text)
                {
                    secret_keys.push(other.to_string());
                    continue;
                }
                unknown_keys.push(other.to_string());
            }
        }
    }

    SanitizedMcp {
        sanitized,
        secrets,
        secret_keys: dedupe_keys(secret_keys),
        unknown_keys,
        has_command,
        needs_login,
        stripped_auth,
        auth_provider,
        fatal_secret,
    }
}

fn mcp_reason(fields: &SanitizedMcp) -> String {
    let mut parts: Vec<String> = Vec::new();
    if !fields.secret_keys.is_empty() {
        parts.push(format!(
            "已去除疑似密钥字段（{}），请改用环境变量并重新配置",
            fields.secret_keys.join("、")
        ));
    }
    if fields.stripped_auth && fields.secret_keys.is_empty() {
        parts.push("已去除静态 Authorization 头，导入后需要登录".to_string());
    }
    if fields.needs_login {
        parts.push("导入后需要登录".to_string());
    }
    if !fields.unknown_keys.is_empty() {
        parts.push(format!(
            "已忽略未识别字段：{}",
            fields.unknown_keys.join("、")
        ));
    }
    if fields.has_command {
        parts.push("包含命令型值，请确认".to_string());
    }
    if parts.is_empty() {
        parts.push("可直接导入".to_string());
    }
    parts.join("；")
}

pub fn add_mcp_entry(location: &McpLocation<'_>, name: &str, raw: &Value, out: &mut Vec<Entry>) {
    let McpLocation {
        ctx,
        tool,
        scope,
        source,
        target,
    } = *location;
    let item_id = format!("{}:mcp:{}:{}", tool.as_str(), scope.as_str(), name);
    let source_str = path_string(source);
    let target_str = path_string(target);
    let Some(raw_map) = raw.as_object() else {
        let item = Item::new(
            item_id,
            tool,
            ItemSpec {
                kind: "mcp",
                scope,
                source: &source_str,
                target: &target_str,
                status: Status::CannotImport,
                reason: "MCP 服务器配置必须是对象",
            },
        );
        out.push(Entry::new(item, Action::None));
        return;
    };
    let fields = sanitize_mcp_fields(raw, raw_map);
    let mut item = Item::new(
        item_id,
        tool,
        ItemSpec {
            kind: "mcp",
            scope,
            source: &source_str,
            target: &target_str,
            status: Status::Usable,
            reason: "可直接导入",
        },
    );
    item.secret_keys = fields.secret_keys.clone();

    if let Some(reason) = fields.fatal_secret {
        item.status = Status::NeedsChanges.as_str().to_string();
        item.importable = false;
        item.reason = reason.to_string();
        out.push(Entry::new(item, Action::None));
        return;
    }

    let sanitized_value = Value::Object(fields.sanitized.clone());
    if let Err(error) = kiana_core::mcp_servers::validate_mcp_server_config(name, &sanitized_value)
    {
        let is_sse = raw_map
            .get("type")
            .and_then(Value::as_str)
            .is_some_and(|value| value == "sse");
        let reason = if is_sse {
            "不支持旧版 SSE transport，请改用 streamable HTTP URL".to_string()
        } else {
            format!(
                "MCP 配置无法映射：{}",
                sanitize_message(&error, &fields.secrets)
            )
        };
        item.status = Status::CannotImport.as_str().to_string();
        item.importable = false;
        item.reason = reason;
        out.push(Entry::new(item, Action::None));
        return;
    }

    if fields.needs_login
        || !fields.secret_keys.is_empty()
        || !fields.unknown_keys.is_empty()
        || fields.has_command
    {
        item.status = Status::NeedsChanges.as_str().to_string();
    }
    let needs_login = fields.needs_login || fields.stripped_auth || !fields.secret_keys.is_empty();
    item.needs_login = needs_login;
    item.importable = true;
    item.reason = mcp_reason(&fields);

    let payload_digest = canonical_digest(&sanitized_value);
    let login_hint = if let Some(provider) = &fields.auth_provider {
        Some(format!("kiana auth login --provider {provider}"))
    } else if needs_login {
        Some(format!("kiana mcp login {name}"))
    } else {
        None
    };
    let reauth_server = if needs_login {
        Some(name.to_string())
    } else {
        None
    };
    let mut entry = Entry::new(
        item,
        Action::Mcp {
            name: name.to_string(),
            config: sanitized_value,
        },
    );
    entry.source_digest = payload_digest.clone();
    entry.payload_digest = payload_digest;
    entry.login_hint = login_hint;
    entry.reauth_server = reauth_server;
    entry.project_cwd = ctx.project_cwd(scope);
    out.push(entry);
}
