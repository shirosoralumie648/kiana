//! Gemini CLI `commands/*.toml` 的解析与转换。

use std::path::Path;

use serde_json::Value;

use crate::import_cli::toml_lite::parse_toml;
use crate::import_cli::types::{Entry, Scope, Status, Tool};
use crate::import_cli::util::{path_string, read_text, short_hash, yaml_quote};

use super::assets::{add_cannot_import, add_text_entry, relative_rel, sorted_dir_entries};
use super::{DiscoverContext, note_source};

pub(super) fn scan_commands(
    ctx: &DiscoverContext,
    scope: Scope,
    dir: &Path,
    out: &mut Vec<Entry>,
    sources: &mut Vec<String>,
) {
    if !dir.exists() {
        return;
    }
    note_source(sources, dir);
    for path in sorted_dir_entries(dir) {
        let Some(name) = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
        else {
            continue;
        };
        if path.is_dir() {
            if matches!(name.as_str(), ".git" | "node_modules") {
                continue;
            }
            collect_nested_commands(ctx, scope, &path, dir, out);
            continue;
        }
        if path.extension().and_then(|ext| ext.to_str()) != Some("toml") {
            continue;
        }
        add_toml_command(ctx, scope, &path, &name, out);
    }
}

fn collect_nested_commands(
    ctx: &DiscoverContext,
    scope: Scope,
    dir: &Path,
    root: &Path,
    out: &mut Vec<Entry>,
) {
    let mut stack = vec![dir.to_path_buf()];
    while let Some(current) = stack.pop() {
        for path in sorted_dir_entries(&current) {
            if path.is_dir() {
                if path
                    .file_name()
                    .is_some_and(|name| name == ".git" || name == "node_modules")
                {
                    continue;
                }
                stack.push(path);
                continue;
            }
            if path.extension().and_then(|ext| ext.to_str()) != Some("toml") {
                continue;
            }
            let rel = relative_rel(root, &path).unwrap_or_else(|| path_string(&path));
            add_cannot_import(
                ctx,
                Tool::Gemini,
                "prompt",
                scope,
                &path,
                &ctx.prompts_root(scope).join(&rel),
                &format!("nested:{}", short_hash(&rel)),
                &format!("嵌套目录中的命令暂不支持导入：{rel}"),
                out,
            );
        }
    }
}

struct GeminiCommand {
    prompt: String,
    description: Option<String>,
    argument_hint: Option<String>,
    unknown: Vec<String>,
}

fn parse_command_toml(text: &str) -> Result<GeminiCommand, String> {
    let root = parse_toml(text).map_err(|error| format!("命令 TOML 解析失败：{error}"))?;
    let map = root
        .as_object()
        .ok_or_else(|| "命令 TOML 根必须是表".to_string())?;
    let prompt = map
        .get("prompt")
        .and_then(Value::as_str)
        .filter(|value| !value.trim().is_empty())
        .ok_or_else(|| "命令缺少非空 prompt 字符串".to_string())?;
    let description = match map.get("description") {
        Some(Value::String(value)) if !value.trim().is_empty() => Some(value.clone()),
        Some(Value::String(_)) | None => None,
        Some(_) => return Err("description 必须是字符串".to_string()),
    };
    let argument_hint = match map
        .get("argument-hint")
        .or_else(|| map.get("argument_hint"))
    {
        Some(Value::String(value)) if !value.trim().is_empty() => Some(value.clone()),
        Some(Value::String(_)) | None => None,
        Some(_) => return Err("argument-hint 必须是字符串".to_string()),
    };
    let unknown: Vec<String> = map
        .keys()
        .filter(|key| {
            !matches!(
                key.as_str(),
                "prompt" | "description" | "argument-hint" | "argument_hint"
            )
        })
        .cloned()
        .collect();
    Ok(GeminiCommand {
        prompt: prompt.to_string(),
        description,
        argument_hint,
        unknown,
    })
}

fn render_command(command: &GeminiCommand) -> (String, Status, String) {
    let mut content = String::new();
    if command.description.is_some() || command.argument_hint.is_some() {
        content.push_str("---\n");
        if let Some(text) = &command.description {
            content.push_str("description: ");
            content.push_str(&yaml_quote(text));
            content.push('\n');
        }
        if let Some(text) = &command.argument_hint {
            content.push_str("argument-hint: ");
            content.push_str(&yaml_quote(text));
            content.push('\n');
        }
        content.push_str("---\n");
    }
    content.push_str(command.prompt.trim());
    content.push('\n');
    let (status, reason) = if command.unknown.is_empty() {
        (Status::Usable, "可直接导入".to_string())
    } else {
        (
            Status::NeedsChanges,
            format!("已忽略未识别的 TOML 字段：{}", command.unknown.join("、")),
        )
    };
    (content, status, reason)
}

fn add_toml_command(
    ctx: &DiscoverContext,
    scope: Scope,
    source: &Path,
    file_name: &str,
    out: &mut Vec<Entry>,
) {
    let stem = source
        .file_stem()
        .map(|stem| stem.to_string_lossy().into_owned())
        .unwrap_or_else(|| file_name.trim_end_matches(".toml").to_string());
    let target = ctx.prompts_root(scope).join(format!("{stem}.md"));
    let text = match read_text(source) {
        Ok(text) => text,
        Err(_) => {
            add_cannot_import(
                ctx,
                Tool::Gemini,
                "prompt",
                scope,
                source,
                &target,
                &stem,
                "无法读取或不是 UTF-8 文本",
                out,
            );
            return;
        }
    };
    let command = match parse_command_toml(&text) {
        Ok(command) => command,
        Err(reason) => {
            add_cannot_import(
                ctx,
                Tool::Gemini,
                "prompt",
                scope,
                source,
                &target,
                &stem,
                &reason,
                out,
            );
            return;
        }
    };
    let (content, status, reason) = render_command(&command);
    add_text_entry(
        ctx,
        Tool::Gemini,
        "prompt",
        scope,
        source,
        &target,
        &stem,
        content,
        status,
        &reason,
        Vec::new(),
        out,
    );
}
