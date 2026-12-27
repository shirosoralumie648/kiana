//! 指令、提示词、技能与规则文件的通用发现逻辑。

use std::fs;
use std::path::{Path, PathBuf};

use kiana_core::frontmatter::parse_frontmatter;

use crate::import_cli::secrets::{dedupe_keys, text_has_secret};
use crate::import_cli::types::{Action, Entry, Item, ItemSpec, Scope, Status, Tool};
use crate::import_cli::util::{path_string, read_text, sha256_text, short_hash};

use super::{DiscoverContext, note_source};

pub fn add_global_instruction(
    ctx: &DiscoverContext,
    tool: Tool,
    source: &Path,
    out: &mut Vec<Entry>,
    sources: &mut Vec<String>,
) {
    if !source.exists() {
        return;
    }
    note_source(sources, source);
    let file_name = source
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "AGENTS.md".to_string());
    let item_id = format!("{}:instruction:global:{}", tool.as_str(), file_name);
    let target = &ctx.global_instruction_target;
    let mut item = Item::new(
        item_id,
        tool,
        ItemSpec {
            kind: "instruction",
            scope: Scope::Global,
            source: &path_string(source),
            target: &path_string(target),
            status: Status::Usable,
            reason: "可直接导入",
        },
    );
    let content = match read_text(source) {
        Ok(text) => text,
        Err(_) => {
            item.status = Status::CannotImport.as_str().to_string();
            item.importable = false;
            item.reason = "无法读取或不是 UTF-8 文本".to_string();
            out.push(Entry::new(item, Action::None));
            return;
        }
    };
    if content.trim().is_empty() {
        item.importable = false;
        item.reason = "源文件为空，无需导入".to_string();
        out.push(Entry::new(item, Action::None));
        return;
    }
    if text_has_secret(&content) {
        item.status = Status::NeedsChanges.as_str().to_string();
        item.importable = false;
        item.reason = "包含疑似密钥，请先移除".to_string();
        item.secret_keys = vec!["content".to_string()];
        out.push(Entry::new(item, Action::None));
        return;
    }
    if ctx.global_override_exists {
        item.status = Status::NeedsChanges.as_str().to_string();
        item.importable = false;
        item.reason = "存在 AGENTS.override.md，导入不会生效，请手动处理".to_string();
        out.push(Entry::new(item, Action::None));
        return;
    }
    let digest = sha256_text(&content);
    let mut entry = Entry::new(item, Action::AppendBlock { content });
    entry.source_digest = digest.clone();
    entry.payload_digest = digest;
    out.push(entry);
}

pub fn scan_prompts_dir(
    ctx: &DiscoverContext,
    tool: Tool,
    scope: Scope,
    dir: &Path,
    out: &mut Vec<Entry>,
    sources: &mut Vec<String>,
) {
    if !dir.exists() {
        return;
    }
    note_source(sources, dir);
    let mut entries = sorted_dir_entries(dir);
    while let Some(path) = entries.pop() {
        let Some(name) = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
        else {
            continue;
        };
        if path.is_dir() {
            if path
                .file_name()
                .is_some_and(|n| n == ".git" || n == "node_modules")
            {
                continue;
            }
            collect_nested_prompts(ctx, tool, scope, &path, dir, out);
            continue;
        }
        if path.extension().and_then(|ext| ext.to_str()) != Some("md") {
            continue;
        }
        add_prompt_file(ctx, tool, scope, &path, &name, out);
    }
}

fn collect_nested_prompts(
    ctx: &DiscoverContext,
    tool: Tool,
    scope: Scope,
    dir: &Path,
    root: &Path,
    out: &mut Vec<Entry>,
) {
    let mut stack = vec![dir.to_path_buf()];
    while let Some(current) = stack.pop() {
        let mut entries = sorted_dir_entries(&current);
        while let Some(path) = entries.pop() {
            if path.is_dir() {
                if path
                    .file_name()
                    .is_some_and(|n| n == ".git" || n == "node_modules")
                {
                    continue;
                }
                stack.push(path);
                continue;
            }
            if path.extension().and_then(|ext| ext.to_str()) != Some("md") {
                continue;
            }
            let rel = relative_rel(root, &path).unwrap_or_else(|| path_string(&path));
            let target = ctx.prompts_root(scope).join(&rel);
            let item = Item::new(
                format!(
                    "{}:prompt:{}:nested:{}",
                    tool.as_str(),
                    scope.as_str(),
                    short_hash(&rel)
                ),
                tool,
                ItemSpec {
                    kind: "prompt",
                    scope,
                    source: &path_string(&path),
                    target: &path_string(&target),
                    status: Status::CannotImport,
                    reason: &format!("嵌套目录中的命令暂不支持导入：{rel}"),
                },
            );
            out.push(Entry::new(item, Action::None));
        }
    }
}

fn add_prompt_file(
    ctx: &DiscoverContext,
    tool: Tool,
    scope: Scope,
    source: &Path,
    file_name: &str,
    out: &mut Vec<Entry>,
) {
    let stem = source
        .file_stem()
        .map(|stem| stem.to_string_lossy().into_owned())
        .unwrap_or_else(|| file_name.to_string());
    let target = ctx.prompts_root(scope).join(file_name);
    let content = match read_text(source) {
        Ok(text) => text,
        Err(_) => {
            add_text_entry(
                ctx,
                tool,
                "prompt",
                scope,
                source,
                &target,
                &stem,
                String::new(),
                Status::CannotImport,
                "无法读取或不是 UTF-8 文本",
                Vec::new(),
                out,
            );
            return;
        }
    };
    match parse_frontmatter(&content) {
        Err(error) => {
            let reason = format!(
                "frontmatter 解析失败（第 {} 行第 {} 列）",
                error.line(),
                error.column()
            );
            add_text_entry(
                ctx,
                tool,
                "prompt",
                scope,
                source,
                &target,
                &stem,
                content,
                Status::CannotImport,
                &reason,
                Vec::new(),
                out,
            );
        }
        Ok(parsed) => {
            let unknown: Vec<String> = parsed
                .frontmatter
                .keys()
                .filter(|key| {
                    !matches!(
                        key.as_str(),
                        "description" | "argument-hint" | "argument_hint"
                    )
                })
                .cloned()
                .collect();
            if unknown.is_empty() {
                add_text_entry(
                    ctx,
                    tool,
                    "prompt",
                    scope,
                    source,
                    &target,
                    &stem,
                    content,
                    Status::Usable,
                    "可直接导入",
                    Vec::new(),
                    out,
                );
            } else {
                let reason = format!("包含未识别的 frontmatter 字段：{}", unknown.join("、"));
                add_text_entry(
                    ctx,
                    tool,
                    "prompt",
                    scope,
                    source,
                    &target,
                    &stem,
                    content,
                    Status::NeedsChanges,
                    &reason,
                    Vec::new(),
                    out,
                );
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub fn add_text_entry(
    ctx: &DiscoverContext,
    tool: Tool,
    kind: &str,
    scope: Scope,
    source: &Path,
    target: &Path,
    id_key: &str,
    content: String,
    status: Status,
    reason: &str,
    mut secret_keys: Vec<String>,
    out: &mut Vec<Entry>,
) {
    let item_id = format!("{}:{}:{}:{}", tool.as_str(), kind, scope.as_str(), id_key);
    let mut item = Item::new(
        item_id,
        tool,
        ItemSpec {
            kind,
            scope,
            source: &path_string(source),
            target: &path_string(target),
            status,
            reason,
        },
    );
    if status != Status::CannotImport && text_has_secret(&content) {
        item.status = Status::NeedsChanges.as_str().to_string();
        item.reason = "包含疑似密钥，请先移除".to_string();
        item.importable = false;
        secret_keys.push("content".to_string());
        item.secret_keys = dedupe_keys(secret_keys);
        out.push(Entry::new(item, Action::None));
        return;
    }
    if status != Status::CannotImport && content.trim().is_empty() {
        item.status = Status::Usable.as_str().to_string();
        item.importable = false;
        item.reason = "源文件为空，无需导入".to_string();
        item.secret_keys = dedupe_keys(secret_keys);
        out.push(Entry::new(item, Action::None));
        return;
    }
    item.secret_keys = dedupe_keys(secret_keys);
    if status == Status::CannotImport {
        item.importable = false;
        out.push(Entry::new(item, Action::None));
        return;
    }
    item.status = status.as_str().to_string();
    item.importable = true;
    let digest = sha256_text(&content);
    let mut entry = Entry::new(item, Action::CreateFile { content });
    entry.source_digest = digest.clone();
    entry.payload_digest = digest;
    entry.project_cwd = ctx.project_cwd(scope);
    out.push(entry);
}

pub use super::skills::scan_skills_root;

pub fn sorted_dir_entries(dir: &Path) -> Vec<PathBuf> {
    let mut paths: Vec<PathBuf> = match fs::read_dir(dir) {
        Ok(reader) => reader
            .filter_map(|entry| entry.ok().map(|entry| entry.path()))
            .collect(),
        Err(_) => Vec::new(),
    };
    paths.sort_by_key(|path| path.file_name().map(|n| n.to_string_lossy().into_owned()));
    paths
}

pub fn relative_rel(root: &Path, path: &Path) -> Option<String> {
    let rel = path.strip_prefix(root).ok()?;
    let mut parts = Vec::new();
    for component in rel.components() {
        match component {
            std::path::Component::Normal(part) => parts.push(part.to_string_lossy().into_owned()),
            _ => return None,
        }
    }
    if parts.is_empty() {
        None
    } else {
        Some(parts.join("/"))
    }
}

/// 已经由 Kiana 原生读取、无需导入的配置项。
pub struct SupportedEntry<'a> {
    pub tool: Tool,
    pub kind: &'a str,
    pub scope: Scope,
    pub source: &'a Path,
    pub target: &'a Path,
    pub id_key: &'a str,
    pub reason: &'a str,
}

pub fn add_already_supported(
    spec: SupportedEntry<'_>,
    out: &mut Vec<Entry>,
    sources: &mut Vec<String>,
) {
    let SupportedEntry {
        tool,
        kind,
        scope,
        source,
        target,
        id_key,
        reason,
    } = spec;
    if !super::super::util::path_exists(source) {
        return;
    }
    note_source(sources, source);
    let item_id = format!("{}:{}:{}:{}", tool.as_str(), kind, scope.as_str(), id_key);
    let mut item = Item::new(
        item_id,
        tool,
        ItemSpec {
            kind,
            scope,
            source: &path_string(source),
            target: &path_string(target),
            status: Status::Usable,
            reason,
        },
    );
    item.already_supported = true;
    item.importable = false;
    out.push(Entry::new(item, Action::None));
}

#[allow(clippy::too_many_arguments)]
pub fn add_cannot_import(
    ctx: &DiscoverContext,
    tool: Tool,
    kind: &str,
    scope: Scope,
    source: &Path,
    target: &Path,
    id_key: &str,
    reason: &str,
    out: &mut Vec<Entry>,
) {
    let item_id = format!("{}:{}:{}:{}", tool.as_str(), kind, scope.as_str(), id_key);
    let item = Item::new(
        item_id,
        tool,
        ItemSpec {
            kind,
            scope,
            source: &path_string(source),
            target: &path_string(target),
            status: Status::CannotImport,
            reason,
        },
    );
    let mut entry = Entry::new(item, Action::None);
    entry.project_cwd = ctx.project_cwd(scope);
    out.push(entry);
}
