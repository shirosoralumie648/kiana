//! 解析 Claude Code settings 中的权限、hooks、环境变量和通用设置。

use std::collections::BTreeMap;
use std::path::Path;

use serde_json::Value;

use crate::import_cli::secrets::{
    dedupe_keys, field_is_secret, json_has_secret, text_has_secret, value_looks_secret,
};
use crate::import_cli::types::{Action, Entry, Item, ItemSpec, Scope, Status, Tool};
use crate::import_cli::util::{
    canonical_digest, join_key_path, parse_json_no_raw, path_string, read_text, sha256_text,
    short_hash,
};

use super::assets::add_cannot_import;
use super::{DiscoverContext, note_source};

pub fn process_settings_file(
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
    let label = source
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "settings.json".to_string());
    let text = match read_text(source) {
        Ok(text) => text,
        Err(_) => {
            add_cannot_import(
                ctx,
                Tool::Claude,
                "commonSetting",
                scope,
                source,
                &target,
                &format!("file:{label}"),
                "无法读取或不是 UTF-8 文本",
                out,
            );
            return;
        }
    };
    let root = match parse_json_no_raw(&text) {
        Ok(value) => value,
        Err(error) => {
            add_cannot_import(
                ctx,
                Tool::Claude,
                "commonSetting",
                scope,
                source,
                &target,
                &format!("file:{label}"),
                &error,
                out,
            );
            return;
        }
    };
    let Some(map) = root.as_object() else {
        add_cannot_import(
            ctx,
            Tool::Claude,
            "commonSetting",
            scope,
            source,
            &target,
            &format!("file:{label}"),
            "settings 根必须是对象",
            out,
        );
        return;
    };
    let sorted: BTreeMap<&String, &Value> = map.iter().collect();
    for (key, value) in sorted {
        match key.as_str() {
            "permissions" => {
                super::claude_permissions::process_permissions(
                    ctx, scope, source, &target, value, out,
                );
            }
            "hooks" => {
                process_hooks(ctx, scope, source, &target, value, out);
            }
            "env" => {
                process_env(ctx, scope, source, &target, value, out);
            }
            "model" => {
                process_model(ctx, scope, source, &target, value, out);
            }
            other => {
                add_cannot_import(
                    ctx,
                    Tool::Claude,
                    "commonSetting",
                    scope,
                    source,
                    &target,
                    &format!("setting:{other}"),
                    &format!("暂不支持导入的设置项：{other}"),
                    out,
                );
            }
        }
    }
}

fn process_model(
    ctx: &DiscoverContext,
    scope: Scope,
    source: &Path,
    target: &Path,
    value: &Value,
    out: &mut Vec<Entry>,
) {
    let id = format!("claude:commonSetting:{}:model", scope.as_str());
    let Some(model) = value.as_str() else {
        add_cannot_import(
            ctx,
            Tool::Claude,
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
    let model = model.trim();
    if model.is_empty() {
        add_cannot_import(
            ctx,
            Tool::Claude,
            "commonSetting",
            scope,
            source,
            target,
            "model",
            "model 为空，无法映射",
            out,
        );
        return;
    }
    let mut item = Item::new(
        id,
        Tool::Claude,
        ItemSpec {
            kind: "commonSetting",
            scope,
            source: &path_string(source),
            target: &path_string(target),
            status: Status::Usable,
            reason: "映射为默认模型 defaultModel",
        },
    );
    if text_has_secret(model) {
        item.status = Status::NeedsChanges.as_str().to_string();
        item.importable = false;
        item.reason = "model 包含疑似密钥，未导入".to_string();
        item.secret_keys = vec!["model".to_string()];
        out.push(Entry::new(item, Action::None));
        return;
    }
    item.importable = true;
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

fn process_env(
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
            Tool::Claude,
            "commonSetting",
            scope,
            source,
            target,
            "env",
            "env 必须是对象",
            out,
        );
        return;
    };
    let sorted: BTreeMap<&String, &Value> = map.iter().collect();
    for (key, val) in sorted {
        let id_key = if key.is_empty() {
            format!("env:{}", short_hash("empty"))
        } else {
            format!("env:{key}")
        };
        let Some(text) = val.as_str() else {
            add_cannot_import(
                ctx,
                Tool::Claude,
                "commonSetting",
                scope,
                source,
                target,
                &id_key,
                &format!("环境变量 {key} 的值不是字符串"),
                out,
            );
            continue;
        };
        if field_is_secret(key, text) || value_looks_secret(text) {
            let item = Item::new(
                format!("claude:commonSetting:{}:{id_key}", scope.as_str()),
                Tool::Claude,
                ItemSpec {
                    kind: "commonSetting",
                    scope,
                    source: &path_string(source),
                    target: &path_string(target),
                    status: Status::NeedsChanges,
                    reason: &format!("环境变量 {key} 的值疑似密钥，未导入"),
                },
            );
            let mut entry = Entry::new(item, Action::None);
            entry.item.secret_keys = dedupe_keys(vec![key.clone()]);
            entry.project_cwd = ctx.project_cwd(scope);
            out.push(entry);
            continue;
        }
        let item = Item::new(
            format!("claude:commonSetting:{}:{id_key}", scope.as_str()),
            Tool::Claude,
            ItemSpec {
                kind: "commonSetting",
                scope,
                source: &path_string(source),
                target: &path_string(target),
                status: Status::Usable,
                reason: "导入为环境变量",
            },
        );
        let digest = sha256_text(text);
        let mut entry = Entry::new(
            item,
            Action::Setting {
                key_path: join_key_path(&["env", key]),
                value: Value::String(text.to_string()),
            },
        );
        entry.source_digest = digest.clone();
        entry.payload_digest = digest;
        entry.project_cwd = ctx.project_cwd(scope);
        out.push(entry);
    }
}

fn process_hooks(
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
            Tool::Claude,
            "hook",
            scope,
            source,
            target,
            "hooks",
            "hooks 必须是对象",
            out,
        );
        return;
    };
    let sorted: BTreeMap<&String, &Value> = map.iter().collect();
    for (event, entries) in sorted {
        let Some(list) = entries.as_array() else {
            add_cannot_import(
                ctx,
                Tool::Claude,
                "hook",
                scope,
                source,
                target,
                &format!("event:{event}"),
                &format!("hooks.{event} 必须是数组"),
                out,
            );
            continue;
        };
        for entry in list {
            let Some(obj) = entry.as_object() else {
                add_bad_hook(ctx, scope, source, target, event, entry, out);
                continue;
            };
            if let Some(handlers) = obj.get("hooks").and_then(Value::as_array) {
                let matcher = obj
                    .get("matcher")
                    .and_then(Value::as_str)
                    .map(str::to_string);
                if handlers.is_empty() {
                    add_cannot_import(
                        ctx,
                        Tool::Claude,
                        "hook",
                        scope,
                        source,
                        target,
                        &format!(
                            "event:{event}:empty:{}",
                            short_hash(&canonical_digest(entry))
                        ),
                        "hook 没有可暂存的处理命令",
                        out,
                    );
                }
                for handler in handlers {
                    add_hook(
                        ctx,
                        scope,
                        source,
                        target,
                        event,
                        matcher.clone(),
                        handler,
                        out,
                    );
                }
            } else if obj.contains_key("command") || obj.contains_key("type") {
                add_hook(ctx, scope, source, target, event, None, entry, out);
            } else {
                add_bad_hook(ctx, scope, source, target, event, entry, out);
            }
        }
    }
}

fn add_bad_hook(
    ctx: &DiscoverContext,
    scope: Scope,
    source: &Path,
    target: &Path,
    event: &str,
    entry: &Value,
    out: &mut Vec<Entry>,
) {
    let hash = short_hash(&canonical_digest(entry));
    add_cannot_import(
        ctx,
        Tool::Claude,
        "hook",
        scope,
        source,
        target,
        &format!("event:{event}:bad:{hash}"),
        "无法识别的 hook 配置",
        out,
    );
}

#[allow(clippy::too_many_arguments)]
fn add_hook(
    ctx: &DiscoverContext,
    scope: Scope,
    source: &Path,
    target: &Path,
    event: &str,
    matcher: Option<String>,
    handler: &Value,
    out: &mut Vec<Entry>,
) {
    if !handler.is_object() {
        add_bad_hook(ctx, scope, source, target, event, handler, out);
        return;
    }
    let digest = canonical_digest(handler);
    let id_hash = short_hash(&format!("{event}:{matcher:?}:{digest}"));
    let id = format!("claude:hook:{}:{event}:{id_hash}", scope.as_str());
    let mut item = Item::new(
        id,
        Tool::Claude,
        ItemSpec {
            kind: "hook",
            scope,
            source: &path_string(source),
            target: &path_string(target),
            status: Status::NeedsChanges,
            reason: "hook 暂存待确认，不会自动启用",
        },
    );
    item.requires_review = true;
    if json_has_secret(handler) {
        item.importable = false;
        item.reason = "hook 包含疑似密钥，未暂存".to_string();
        item.secret_keys = vec!["handler".to_string()];
        out.push(Entry::new(item, Action::None));
        return;
    }
    item.importable = true;
    let mut entry = Entry::new(
        item,
        Action::Hook {
            event: event.to_string(),
            matcher,
            handler: handler.clone(),
        },
    );
    entry.source_digest = digest.clone();
    entry.payload_digest = digest;
    entry.project_cwd = ctx.project_cwd(scope);
    out.push(entry);
}
