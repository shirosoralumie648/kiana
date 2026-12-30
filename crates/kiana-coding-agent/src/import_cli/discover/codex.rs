//! Codex 配置发现。

use std::collections::BTreeMap;
use std::path::Path;

use serde_json::{Map, Value};

use crate::import_cli::secrets::text_has_secret;
use crate::import_cli::toml_lite::parse_toml;
use crate::import_cli::types::{Action, Entry, Item, ItemSpec, Scope, Status, Tool};
use crate::import_cli::util::{path_string, read_text, sha256_text};

use super::assets::{
    SupportedEntry, add_already_supported, add_cannot_import, add_global_instruction,
    scan_prompts_dir, scan_skills_root,
};
use super::mcp::{McpLocation, add_mcp_entry};
use super::{DiscoverContext, note_source};

pub fn scan(ctx: &DiscoverContext, out: &mut Vec<Entry>, sources: &mut Vec<String>) {
    if ctx.scope.includes(Scope::Global)
        && let Some(home) = &ctx.home
    {
        let root = home.join(".codex");
        scan_config(ctx, &root.join("config.toml"), out, sources);
        add_global_instruction(ctx, Tool::Codex, &root.join("AGENTS.md"), out, sources);
        scan_prompts_dir(
            ctx,
            Tool::Codex,
            Scope::Global,
            &root.join("prompts"),
            out,
            sources,
        );
        scan_skills_root(
            ctx,
            Tool::Codex,
            Scope::Global,
            &root.join("skills"),
            out,
            sources,
        );
        let sessions = root.join("sessions");
        if sessions.exists() {
            note_source(sources, &sessions);
            add_cannot_import(
                ctx,
                Tool::Codex,
                "history",
                Scope::Global,
                &sessions,
                Path::new(""),
                "sessions",
                "Codex 历史会话暂不支持导入",
                out,
            );
        }
        let history = root.join("history.jsonl");
        if history.exists() {
            note_source(sources, &history);
            add_cannot_import(
                ctx,
                Tool::Codex,
                "history",
                Scope::Global,
                &history,
                Path::new(""),
                "history",
                "Codex 历史记录暂不支持导入",
                out,
            );
        }
    }
    if ctx.scope.includes(Scope::Project) {
        let agents = ctx.cwd.join("AGENTS.md");
        add_already_supported(
            SupportedEntry {
                tool: Tool::Codex,
                kind: "instruction",
                scope: Scope::Project,
                source: &agents,
                target: &agents,
                id_key: "AGENTS.md",
                reason: "Kiana 已原生读取项目 AGENTS.md",
            },
            out,
            sources,
        );
        let override_md = ctx.cwd.join("AGENTS.override.md");
        add_already_supported(
            SupportedEntry {
                tool: Tool::Codex,
                kind: "instruction",
                scope: Scope::Project,
                source: &override_md,
                target: &override_md,
                id_key: "AGENTS.override.md",
                reason: "Kiana 已原生读取项目 AGENTS.override.md",
            },
            out,
            sources,
        );
    }
}

fn scan_config(
    ctx: &DiscoverContext,
    path: &Path,
    out: &mut Vec<Entry>,
    sources: &mut Vec<String>,
) {
    if !path.exists() {
        return;
    }
    note_source(sources, path);
    let target = ctx.settings_target(Scope::Global);
    let text = match read_text(path) {
        Ok(text) => text,
        Err(_) => {
            add_cannot_import(
                ctx,
                Tool::Codex,
                "commonSetting",
                Scope::Global,
                path,
                &target,
                "config.toml",
                "无法读取或不是 UTF-8 文本",
                out,
            );
            return;
        }
    };
    let root = match parse_toml(&text) {
        Ok(value) => value,
        Err(error) => {
            add_cannot_import(
                ctx,
                Tool::Codex,
                "commonSetting",
                Scope::Global,
                path,
                &target,
                "config.toml",
                &format!("config.toml 解析失败：{error}"),
                out,
            );
            return;
        }
    };
    let Some(map) = root.as_object() else {
        add_cannot_import(
            ctx,
            Tool::Codex,
            "commonSetting",
            Scope::Global,
            path,
            &target,
            "config.toml",
            "config.toml 根必须是表",
            out,
        );
        return;
    };
    let sorted: BTreeMap<&String, &Value> = map.iter().collect();
    for (key, value) in sorted {
        match key.as_str() {
            "mcp_servers" => scan_mcp_servers(ctx, path, value, out),
            "model" => add_model(ctx, path, &target, value, out),
            "model_provider" => add_cannot_import(
                ctx,
                Tool::Codex,
                "commonSetting",
                Scope::Global,
                path,
                &target,
                "model_provider",
                "Codex model_provider 暂不支持映射",
                out,
            ),
            other => add_cannot_import(
                ctx,
                Tool::Codex,
                "commonSetting",
                Scope::Global,
                path,
                &target,
                &format!("config:{other}"),
                &format!("暂不支持导入的 Codex 配置项：{other}"),
                out,
            ),
        }
    }
}

fn add_model(
    ctx: &DiscoverContext,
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
            Tool::Codex,
            "commonSetting",
            Scope::Global,
            source,
            target,
            "model",
            "model 必须是非空字符串",
            out,
        );
        return;
    };
    let item_id = "codex:commonSetting:global:model".to_string();
    if text_has_secret(model) {
        let mut item = Item::new(
            item_id,
            Tool::Codex,
            ItemSpec {
                kind: "commonSetting",
                scope: Scope::Global,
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
        Tool::Codex,
        ItemSpec {
            kind: "commonSetting",
            scope: Scope::Global,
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
    out.push(entry);
}

fn scan_mcp_servers(ctx: &DiscoverContext, source: &Path, value: &Value, out: &mut Vec<Entry>) {
    let target = ctx.mcp_target(Scope::Global);
    let Some(map) = value.as_object() else {
        add_cannot_import(
            ctx,
            Tool::Codex,
            "mcp",
            Scope::Global,
            source,
            &target,
            "mcp_servers",
            "mcp_servers 必须是表",
            out,
        );
        return;
    };
    let sorted: BTreeMap<&String, &Value> = map.iter().collect();
    for (name, raw) in sorted {
        let mapped = map_codex_server(raw);
        add_mcp_entry(
            &McpLocation {
                ctx,
                tool: Tool::Codex,
                scope: Scope::Global,
                source,
                target: &target,
            },
            name,
            &mapped,
            out,
        );
    }
}

fn map_codex_server(raw: &Value) -> Value {
    let Some(map) = raw.as_object() else {
        return raw.clone();
    };
    let mut mapped = Map::new();
    let mut headers = Map::new();
    for (key, value) in map {
        match key.as_str() {
            "command" | "args" | "env" | "cwd" | "url" | "type" | "enabled" => {
                mapped.insert(key.clone(), value.clone());
            }
            "bearer_token_env_var" => {
                if let Some(var) = value.as_str().map(str::trim).filter(|v| !v.is_empty()) {
                    headers.insert(
                        "Authorization".to_string(),
                        Value::String(format!("Bearer ${{{var}}}")),
                    );
                }
            }
            "http_headers" => {
                if let Some(items) = value.as_object() {
                    for (header, header_value) in items {
                        headers.insert(header.clone(), header_value.clone());
                    }
                }
            }
            "env_http_headers" => {
                if let Some(items) = value.as_object() {
                    for (header, var) in items {
                        if let Some(var) = var.as_str().map(str::trim).filter(|v| !v.is_empty()) {
                            headers.insert(header.clone(), Value::String(format!("${{{var}}}")));
                        } else {
                            headers.insert(header.clone(), var.clone());
                        }
                    }
                }
            }
            _ => {
                mapped.insert(key.clone(), value.clone());
            }
        }
    }
    if !headers.is_empty() {
        mapped.insert("headers".to_string(), Value::Object(headers));
    }
    Value::Object(mapped)
}
