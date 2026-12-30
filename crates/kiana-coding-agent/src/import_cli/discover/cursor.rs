//! Cursor 配置发现。

use std::path::{Path, PathBuf};

use serde_json::{Map, Value};

use crate::import_cli::types::{Action, Entry, Item, ItemSpec, Scope, Status, Tool};
use crate::import_cli::util::{appdata_dir, path_string, read_text, yaml_quote};

use kiana_core::frontmatter::parse_frontmatter;

use super::assets::{add_cannot_import, add_text_entry, scan_prompts_dir, sorted_dir_entries};
use super::mcp::read_mcp_servers_file;
use super::{DiscoverContext, note_source};

pub fn scan(ctx: &DiscoverContext, out: &mut Vec<Entry>, sources: &mut Vec<String>) {
    if ctx.scope.includes(Scope::Global) {
        if let Some(home) = &ctx.home {
            let mcp = home.join(".cursor").join("mcp.json");
            read_mcp_servers_file(ctx, Tool::Cursor, Scope::Global, &mcp, out, sources);
        }
        if let Some(history) = cursor_history_path(ctx)
            && history.exists()
        {
            note_source(sources, &history);
            add_cannot_import(
                ctx,
                Tool::Cursor,
                "history",
                Scope::Global,
                &history,
                Path::new(""),
                "state.vscdb",
                "Cursor 历史会话暂不支持导入",
                out,
            );
        }
    }
    if !ctx.scope.includes(Scope::Project) {
        return;
    }
    let root = &ctx.cwd;
    let cursor = root.join(".cursor");
    read_mcp_servers_file(
        ctx,
        Tool::Cursor,
        Scope::Project,
        &cursor.join("mcp.json"),
        out,
        sources,
    );
    scan_rules_dir(ctx, &cursor.join("rules"), out, sources);
    let cursorrules = root.join(".cursorrules");
    if cursorrules.exists() {
        note_source(sources, &cursorrules);
        let target = ctx
            .rules_root(Scope::Project)
            .join("cursor")
            .join("cursorrules.md");
        match read_text(&cursorrules) {
            Ok(content) => add_text_entry(
                ctx,
                Tool::Cursor,
                "rule",
                Scope::Project,
                &cursorrules,
                &target,
                "cursorrules",
                content,
                Status::Usable,
                "可直接导入为项目规则",
                Vec::new(),
                out,
            ),
            Err(_) => add_cannot_import(
                ctx,
                Tool::Cursor,
                "rule",
                Scope::Project,
                &cursorrules,
                &target,
                "cursorrules",
                "无法读取或不是 UTF-8 文本",
                out,
            ),
        }
    }
    scan_prompts_dir(
        ctx,
        Tool::Cursor,
        Scope::Project,
        &cursor.join("commands"),
        out,
        sources,
    );
    let ignore = root.join(".cursorignore");
    if ignore.exists() {
        note_source(sources, &ignore);
        add_cannot_import(
            ctx,
            Tool::Cursor,
            "ignoreRule",
            Scope::Project,
            &ignore,
            Path::new(""),
            ".cursorignore",
            "Cursor 忽略规则暂不支持导入",
            out,
        );
    }
}

fn cursor_history_path(ctx: &DiscoverContext) -> Option<PathBuf> {
    if cfg!(target_os = "macos") {
        return ctx.home.as_ref().map(|home| {
            home.join("Library")
                .join("Application Support")
                .join("Cursor")
                .join("User")
                .join("globalStorage")
                .join("state.vscdb")
        });
    }
    if cfg!(target_os = "windows") {
        return appdata_dir().map(|dir| {
            dir.join("Cursor")
                .join("User")
                .join("globalStorage")
                .join("state.vscdb")
        });
    }
    ctx.home.as_ref().map(|home| {
        home.join(".config")
            .join("Cursor")
            .join("User")
            .join("globalStorage")
            .join("state.vscdb")
    })
}

fn scan_rules_dir(
    ctx: &DiscoverContext,
    dir: &Path,
    out: &mut Vec<Entry>,
    sources: &mut Vec<String>,
) {
    if !dir.exists() {
        return;
    }
    note_source(sources, dir);
    for path in sorted_dir_entries(dir) {
        if !path.is_file() {
            continue;
        }
        if path.extension().and_then(|ext| ext.to_str()) != Some("mdc") {
            continue;
        }
        let Some(name) = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
        else {
            continue;
        };
        let stem = path
            .file_stem()
            .map(|stem| stem.to_string_lossy().into_owned())
            .unwrap_or_else(|| name.clone());
        add_mdc_rule(ctx, &path, &stem, out);
    }
}

struct MdcMeta {
    description: Option<String>,
    globs: Option<Vec<String>>,
    always_apply: Option<bool>,
    unknown: Vec<String>,
}

fn parse_mdc_meta(front: &Map<String, Value>) -> Result<MdcMeta, String> {
    let unknown: Vec<String> = front
        .keys()
        .filter(|key| !matches!(key.as_str(), "description" | "globs" | "alwaysApply"))
        .cloned()
        .collect();
    let description = match front.get("description") {
        Some(Value::String(text)) if !text.trim().is_empty() => Some(text.clone()),
        Some(Value::String(_)) | None => None,
        Some(_) => return Err("description 必须是字符串".to_string()),
    };
    let always_apply = match front.get("alwaysApply") {
        Some(Value::Bool(flag)) => Some(*flag),
        Some(_) => return Err("alwaysApply 必须是布尔值".to_string()),
        None => None,
    };
    let globs = match front.get("globs") {
        Some(value) => parse_globs(value)?,
        None => None,
    };
    Ok(MdcMeta {
        description,
        globs,
        always_apply,
        unknown,
    })
}

fn add_mdc_rule(ctx: &DiscoverContext, source: &Path, stem: &str, out: &mut Vec<Entry>) {
    let target = ctx
        .rules_root(Scope::Project)
        .join("cursor")
        .join(format!("{stem}.md"));
    let content = match read_text(source) {
        Ok(text) => text,
        Err(_) => {
            add_cannot_import(
                ctx,
                Tool::Cursor,
                "rule",
                Scope::Project,
                source,
                &target,
                stem,
                "无法读取或不是 UTF-8 文本",
                out,
            );
            return;
        }
    };
    let parsed = match parse_frontmatter(&content) {
        Ok(parsed) => parsed,
        Err(error) => {
            add_cannot_import(
                ctx,
                Tool::Cursor,
                "rule",
                Scope::Project,
                source,
                &target,
                stem,
                &format!(
                    "frontmatter 解析失败（第 {} 行第 {} 列）",
                    error.line(),
                    error.column()
                ),
                out,
            );
            return;
        }
    };
    let meta = match parse_mdc_meta(&parsed.frontmatter) {
        Ok(meta) => meta,
        Err(reason) => {
            add_cannot_import(
                ctx,
                Tool::Cursor,
                "rule",
                Scope::Project,
                source,
                &target,
                stem,
                &reason,
                out,
            );
            return;
        }
    };
    if meta.always_apply == Some(true) && meta.globs.is_some() {
        let item = Item::new(
            format!("cursor:rule:project:{stem}"),
            Tool::Cursor,
            ItemSpec {
                kind: "rule",
                scope: Scope::Project,
                source: &path_string(source),
                target: &path_string(&target),
                status: Status::NeedsChanges,
                reason: "alwaysApply: true 与 globs 同时存在，无法确定生效方式",
            },
        );
        out.push(Entry::new(item, Action::None));
        return;
    }
    if meta.always_apply == Some(false) && meta.globs.is_none() {
        let item = Item::new(
            format!("cursor:rule:project:{stem}"),
            Tool::Cursor,
            ItemSpec {
                kind: "rule",
                scope: Scope::Project,
                source: &path_string(source),
                target: &path_string(&target),
                status: Status::NeedsChanges,
                reason: "Cursor 手动规则（alwaysApply: false 且没有 globs）无法自动生效",
            },
        );
        out.push(Entry::new(item, Action::None));
        return;
    }
    let (converted, status, reason) = render_mdc_rule(&parsed.body, &meta);
    add_text_entry(
        ctx,
        Tool::Cursor,
        "rule",
        Scope::Project,
        source,
        &target,
        stem,
        converted,
        status,
        &reason,
        Vec::new(),
        out,
    );
}

fn render_mdc_rule(body: &str, meta: &MdcMeta) -> (String, Status, String) {
    let paths = if meta.always_apply == Some(true) {
        None
    } else {
        meta.globs.as_ref()
    };
    let mut converted = String::new();
    if meta.description.is_some() || paths.is_some() {
        converted.push_str("---\n");
        if let Some(text) = &meta.description {
            converted.push_str("description: ");
            converted.push_str(&yaml_quote(text));
            converted.push('\n');
        }
        if let Some(patterns) = paths {
            converted.push_str("paths:\n");
            for pattern in patterns {
                converted.push_str("  - ");
                converted.push_str(&yaml_quote(pattern));
                converted.push('\n');
            }
        }
        converted.push_str("---\n");
    }
    converted.push_str(body.trim());
    converted.push('\n');
    let (status, reason) = if meta.unknown.is_empty() {
        (Status::Usable, "可直接导入为项目规则".to_string())
    } else {
        (
            Status::NeedsChanges,
            format!(
                "已忽略未识别的 frontmatter 字段：{}",
                meta.unknown.join("、")
            ),
        )
    };
    (converted, status, reason)
}

fn parse_globs(value: &Value) -> Result<Option<Vec<String>>, String> {
    match value {
        Value::String(text) => {
            let patterns: Vec<String> = text
                .split([',', '\n'])
                .map(str::trim)
                .filter(|part| !part.is_empty())
                .map(str::to_string)
                .collect();
            if patterns.is_empty() {
                Ok(None)
            } else {
                Ok(Some(patterns))
            }
        }
        Value::Array(items) => {
            let mut patterns = Vec::new();
            for item in items {
                let Some(text) = item.as_str().map(str::trim).filter(|part| !part.is_empty())
                else {
                    return Err("globs 数组只能包含非空字符串".to_string());
                };
                patterns.push(text.to_string());
            }
            if patterns.is_empty() {
                Ok(None)
            } else {
                Ok(Some(patterns))
            }
        }
        _ => Err("globs 必须是字符串或字符串数组".to_string()),
    }
}
