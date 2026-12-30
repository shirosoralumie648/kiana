//! Gemini CLI 配置发现。

use std::collections::BTreeMap;
use std::path::Path;

use serde_json::{Map, Value};

use crate::import_cli::secrets::text_has_secret;
use crate::import_cli::types::{Action, Entry, Item, ItemSpec, Scope, Status, Tool};
use crate::import_cli::util::{canonical_digest, path_string, read_text, sha256_text, short_hash};

use super::assets::{add_cannot_import, add_global_instruction, add_text_entry, scan_skills_root};
use super::gemini_commands::scan_commands;
use super::mcp::{McpLocation, add_mcp_entry};
use super::{DiscoverContext, note_source};

pub fn scan(ctx: &DiscoverContext, out: &mut Vec<Entry>, sources: &mut Vec<String>) {
    if ctx.scope.includes(Scope::Global)
        && let Some(home) = &ctx.home
    {
        let root = home.join(".gemini");
        scan_settings(
            ctx,
            Scope::Global,
            &root.join("settings.json"),
            out,
            sources,
        );
        add_global_instruction(ctx, Tool::Gemini, &root.join("GEMINI.md"), out, sources);
        scan_commands(ctx, Scope::Global, &root.join("commands"), out, sources);
        scan_skills_root(
            ctx,
            Tool::Gemini,
            Scope::Global,
            &root.join("skills"),
            out,
            sources,
        );
        for (name, label) in [
            ("tmp", "Gemini 临时会话暂不支持导入"),
            ("chats", "Gemini 历史会话暂不支持导入"),
        ] {
            let dir = root.join(name);
            if dir.exists() {
                note_source(sources, &dir);
                add_cannot_import(
                    ctx,
                    Tool::Gemini,
                    "history",
                    Scope::Global,
                    &dir,
                    Path::new(""),
                    name,
                    label,
                    out,
                );
            }
        }
    }
    if !ctx.scope.includes(Scope::Project) {
        return;
    }
    let root = &ctx.cwd;
    let gemini = root.join(".gemini");
    scan_settings(
        ctx,
        Scope::Project,
        &gemini.join("settings.json"),
        out,
        sources,
    );
    let project_md = root.join("GEMINI.md");
    if project_md.exists() {
        note_source(sources, &project_md);
        let target = ctx.rules_root(Scope::Project).join("gemini.md");
        match read_text(&project_md) {
            Ok(content) => add_text_entry(
                ctx,
                Tool::Gemini,
                "rule",
                Scope::Project,
                &project_md,
                &target,
                "GEMINI.md",
                content,
                Status::Usable,
                "可直接导入为项目规则",
                Vec::new(),
                out,
            ),
            Err(_) => add_cannot_import(
                ctx,
                Tool::Gemini,
                "rule",
                Scope::Project,
                &project_md,
                &target,
                "GEMINI.md",
                "无法读取或不是 UTF-8 文本",
                out,
            ),
        }
    }
    scan_commands(ctx, Scope::Project, &gemini.join("commands"), out, sources);
    scan_skills_root(
        ctx,
        Tool::Gemini,
        Scope::Project,
        &gemini.join("skills"),
        out,
        sources,
    );
}

fn scan_settings(
    ctx: &DiscoverContext,
    scope: Scope,
    source: &Path,
    out: &mut Vec<Entry>,
    sources: &mut Vec<String>,
) {
    if !source.exists() {
        return;
    }
    note_source(sources, source);
    let target = ctx.settings_target(scope);
    let text = match read_text(source) {
        Ok(text) => text,
        Err(_) => {
            add_cannot_import(
                ctx,
                Tool::Gemini,
                "commonSetting",
                scope,
                source,
                &target,
                "settings.json",
                "无法读取或不是 UTF-8 文本",
                out,
            );
            return;
        }
    };
    let root = match crate::import_cli::util::parse_json_no_raw(&text) {
        Ok(value) => value,
        Err(error) => {
            add_cannot_import(
                ctx,
                Tool::Gemini,
                "commonSetting",
                scope,
                source,
                &target,
                "settings.json",
                &error,
                out,
            );
            return;
        }
    };
    let Some(map) = root.as_object() else {
        add_cannot_import(
            ctx,
            Tool::Gemini,
            "commonSetting",
            scope,
            source,
            &target,
            "settings.json",
            "settings.json 根必须是对象",
            out,
        );
        return;
    };
    let sorted: BTreeMap<&String, &Value> = map.iter().collect();
    for (key, value) in sorted {
        match key.as_str() {
            "mcpServers" => scan_mcp_servers(ctx, scope, source, &target, value, out),
            "model" => add_model(ctx, scope, source, &target, value, out),
            "includeDirectories" => {
                add_include_dirs(ctx, scope, source, &target, value, out);
            }
            "contextFileName" => {
                let item = Item::new(
                    format!("gemini:commonSetting:{}:contextFileName", scope.as_str()),
                    Tool::Gemini,
                    ItemSpec {
                        kind: "commonSetting",
                        scope,
                        source: &path_string(source),
                        target: &path_string(&target),
                        status: Status::NeedsChanges,
                        reason: "contextFileName 暂不支持自动映射，请手动确认项目指令文件",
                    },
                );
                out.push(Entry::new(item, Action::None));
            }
            other => add_cannot_import(
                ctx,
                Tool::Gemini,
                "commonSetting",
                scope,
                source,
                &target,
                &format!("settings:{other}"),
                &format!("暂不支持导入的 Gemini 配置项：{other}"),
                out,
            ),
        }
    }
}

fn scan_mcp_servers(
    ctx: &DiscoverContext,
    scope: Scope,
    source: &Path,
    target: &Path,
    value: &Value,
    out: &mut Vec<Entry>,
) {
    let Some(map) = value.as_object() else {
        add_cannot_import(
            ctx,
            Tool::Gemini,
            "mcp",
            scope,
            source,
            target,
            "mcpServers",
            "mcpServers 必须是对象",
            out,
        );
        return;
    };
    let sorted: BTreeMap<&String, &Value> = map.iter().collect();
    for (name, raw) in sorted {
        if let Some(kind) = unsupported_transport(raw) {
            let item = Item::new(
                format!("gemini:mcp:{}:{name}", scope.as_str()),
                Tool::Gemini,
                ItemSpec {
                    kind: "mcp",
                    scope,
                    source: &path_string(source),
                    target: &path_string(target),
                    status: Status::CannotImport,
                    reason: &format!("不支持的 MCP transport：{kind}"),
                },
            );
            out.push(Entry::new(item, Action::None));
            continue;
        }
        let mapped = map_gemini_server(raw);
        add_mcp_entry(
            &McpLocation {
                ctx,
                tool: Tool::Gemini,
                scope,
                source,
                target,
            },
            name,
            &mapped,
            out,
        );
    }
}

fn unsupported_transport(raw: &Value) -> Option<String> {
    let kind = raw.get("type").and_then(Value::as_str)?;
    let normalized = kind.to_ascii_lowercase();
    match normalized.as_str() {
        "stdio" | "http" | "streamable-http" | "streamable_http" | "streamablehttp" => None,
        _ => Some(kind.to_string()),
    }
}

fn map_gemini_server(raw: &Value) -> Value {
    let Some(map) = raw.as_object() else {
        return raw.clone();
    };
    let mut mapped = Map::new();
    for (key, value) in map {
        match key.as_str() {
            "httpUrl" => {
                if !map.contains_key("url") {
                    mapped.insert("url".to_string(), value.clone());
                }
            }
            _ => {
                mapped.insert(key.clone(), value.clone());
            }
        }
    }
    Value::Object(mapped)
}

fn add_model(
    ctx: &DiscoverContext,
    scope: Scope,
    source: &Path,
    target: &Path,
    value: &Value,
    out: &mut Vec<Entry>,
) {
    let Some(model) = value
        .as_str()
        .map(str::trim)
        .filter(|text| !text.is_empty())
    else {
        add_cannot_import(
            ctx,
            Tool::Gemini,
            "commonSetting",
            scope,
            source,
            target,
            "model",
            "model 必须是非空字符串",
            out,
        );
        return;
    };
    let item_id = format!("gemini:commonSetting:{}:model", scope.as_str());
    if text_has_secret(model) {
        let mut item = Item::new(
            item_id,
            Tool::Gemini,
            ItemSpec {
                kind: "commonSetting",
                scope,
                source: &path_string(source),
                target: &path_string(target),
                status: Status::NeedsChanges,
                reason: "model 包含疑似密钥，未导入",
            },
        );
        item.importable = false;
        item.secret_keys = vec!["model".to_string()];
        out.push(Entry::new(item, Action::None));
        return;
    }
    let item = Item::new(
        item_id,
        Tool::Gemini,
        ItemSpec {
            kind: "commonSetting",
            scope,
            source: &path_string(source),
            target: &path_string(target),
            status: Status::Usable,
            reason: "映射为默认模型 defaultModel",
        },
    );
    let digest = sha256_text(model);
    let mut entry = Entry::new(
        item,
        Action::Setting {
            key_path: "defaultModel".to_string(),
            value: Value::String(model.to_string()),
        },
    );
    entry.source_digest = digest.clone();
    entry.payload_digest = digest;
    entry.project_cwd = ctx.project_cwd(scope);
    out.push(entry);
}

fn add_include_dirs(
    ctx: &DiscoverContext,
    scope: Scope,
    source: &Path,
    target: &Path,
    value: &Value,
    out: &mut Vec<Entry>,
) {
    let Some(items) = value.as_array() else {
        add_cannot_import(
            ctx,
            Tool::Gemini,
            "permissionDir",
            scope,
            source,
            target,
            "includeDirectories",
            "includeDirectories 必须是数组",
            out,
        );
        return;
    };
    for item in items {
        let Some(dir) = item.as_str().map(str::trim).filter(|text| !text.is_empty()) else {
            add_cannot_import(
                ctx,
                Tool::Gemini,
                "permissionDir",
                scope,
                source,
                target,
                &format!(
                    "includeDirectories:bad:{}",
                    short_hash(&canonical_digest(item))
                ),
                "includeDirectories 只能包含非空字符串",
                out,
            );
            continue;
        };
        let item_id = format!(
            "gemini:permissionDir:{}:{}",
            scope.as_str(),
            short_hash(dir)
        );
        if text_has_secret(dir) {
            let mut entry_item = Item::new(
                item_id,
                Tool::Gemini,
                ItemSpec {
                    kind: "permissionDir",
                    scope,
                    source: &path_string(source),
                    target: &path_string(target),
                    status: Status::NeedsChanges,
                    reason: "目录路径包含疑似密钥，未导入",
                },
            );
            entry_item.importable = false;
            entry_item.secret_keys = vec!["content".to_string()];
            out.push(Entry::new(entry_item, Action::None));
            continue;
        }
        let item = Item::new(
            item_id,
            Tool::Gemini,
            ItemSpec {
                kind: "permissionDir",
                scope,
                source: &path_string(source),
                target: &path_string(target),
                status: Status::Usable,
                reason: "导入为额外可写目录 additionalDirectories",
            },
        );
        let digest = sha256_text(dir);
        let mut entry = Entry::new(
            item,
            Action::PermissionDir {
                dir: dir.to_string(),
            },
        );
        entry.source_digest = digest.clone();
        entry.payload_digest = digest;
        entry.project_cwd = ctx.project_cwd(scope);
        out.push(entry);
    }
}
