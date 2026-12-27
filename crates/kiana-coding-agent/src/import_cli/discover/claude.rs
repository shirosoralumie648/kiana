//! Claude Code 与 Claude Desktop 的配置发现。

use std::fs;
use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::import_cli::types::{Entry, Scope, Status, Tool};
use crate::import_cli::util::{appdata_dir, parse_json_no_raw, path_string, read_text};

use super::assets::{
    SupportedEntry, add_already_supported, add_cannot_import, add_global_instruction,
    add_text_entry, relative_rel, scan_prompts_dir, scan_skills_root, sorted_dir_entries,
};
use super::claude_settings::process_settings_file;
use super::mcp::{McpLocation, add_servers_value, read_mcp_servers_file};
use super::{DiscoverContext, note_source};

pub fn scan(ctx: &DiscoverContext, out: &mut Vec<Entry>, sources: &mut Vec<String>) {
    if ctx.scope.includes(Scope::Global)
        && let Some(home) = &ctx.home
    {
        let root = home.join(".claude");
        process_settings_file(
            ctx,
            Scope::Global,
            &root.join("settings.json"),
            out,
            sources,
        );
        add_global_instruction(ctx, Tool::Claude, &root.join("CLAUDE.md"), out, sources);
        scan_skills_root(
            ctx,
            Tool::Claude,
            Scope::Global,
            &root.join("skills"),
            out,
            sources,
        );
        scan_prompts_dir(
            ctx,
            Tool::Claude,
            Scope::Global,
            &root.join("commands"),
            out,
            sources,
        );
        scan_global_agents(ctx, &root.join("agents"), out, sources);
        scan_global_rules(ctx, &root.join("rules"), out, sources);
        scan_claude_json(ctx, &home.join(".claude.json"), out, sources);
    }
    if ctx.scope.includes(Scope::Project) {
        let root = &ctx.cwd;
        let claude = root.join(".claude");
        process_settings_file(
            ctx,
            Scope::Project,
            &claude.join("settings.json"),
            out,
            sources,
        );
        process_settings_file(
            ctx,
            Scope::Project,
            &claude.join("settings.local.json"),
            out,
            sources,
        );
        let project_md = root.join("CLAUDE.md");
        add_already_supported(
            SupportedEntry {
                tool: Tool::Claude,
                kind: "instruction",
                scope: Scope::Project,
                source: &project_md,
                target: &project_md,
                id_key: "CLAUDE.md",
                reason: "Kiana 已原生读取项目 CLAUDE.md",
            },
            out,
            sources,
        );
        scan_skills_root(
            ctx,
            Tool::Claude,
            Scope::Project,
            &claude.join("skills"),
            out,
            sources,
        );
        scan_prompts_dir(
            ctx,
            Tool::Claude,
            Scope::Project,
            &claude.join("commands"),
            out,
            sources,
        );
        scan_native_agents(&claude.join("agents"), out, sources);
        scan_native_rules(&claude.join("rules"), out, sources);
        read_mcp_servers_file(
            ctx,
            Tool::Claude,
            Scope::Project,
            &root.join(".mcp.json"),
            out,
            sources,
        );
    }
}

pub fn scan_desktop(ctx: &DiscoverContext, out: &mut Vec<Entry>, sources: &mut Vec<String>) {
    if !ctx.scope.includes(Scope::Global) {
        return;
    }
    let Some(path) = desktop_config_path(ctx) else {
        return;
    };
    if !path.exists() {
        return;
    }
    note_source(sources, &path);
    let target = ctx.mcp_target(Scope::Global);
    let label = "claude_desktop_config.json";
    let text = match read_text(&path) {
        Ok(text) => text,
        Err(_) => {
            add_cannot_import(
                ctx,
                Tool::ClaudeDesktop,
                "mcp",
                Scope::Global,
                &path,
                &target,
                label,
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
                Tool::ClaudeDesktop,
                "mcp",
                Scope::Global,
                &path,
                &target,
                label,
                &error,
                out,
            );
            return;
        }
    };
    let Some(map) = root.as_object() else {
        add_cannot_import(
            ctx,
            Tool::ClaudeDesktop,
            "mcp",
            Scope::Global,
            &path,
            &target,
            label,
            "MCP 配置文件根必须是对象",
            out,
        );
        return;
    };
    if let Some(servers) = map.get("mcpServers") {
        add_servers_value(
            &McpLocation {
                ctx,
                tool: Tool::ClaudeDesktop,
                scope: Scope::Global,
                source: &path,
                target: &target,
            },
            servers,
            out,
            label,
        );
    }
    for key in map.keys() {
        if key == "mcpServers" {
            continue;
        }
        add_cannot_import(
            ctx,
            Tool::ClaudeDesktop,
            "mcp",
            Scope::Global,
            &path,
            &target,
            &format!("{label}:{key}"),
            &format!("不支持的 MCP 配置键：{key}"),
            out,
        );
    }
}

fn desktop_config_path(ctx: &DiscoverContext) -> Option<PathBuf> {
    if cfg!(target_os = "macos") {
        return ctx.home.as_ref().map(|home| {
            home.join("Library")
                .join("Application Support")
                .join("Claude")
                .join("claude_desktop_config.json")
        });
    }
    if cfg!(target_os = "windows") {
        return appdata_dir().map(|dir| dir.join("Claude").join("claude_desktop_config.json"));
    }
    ctx.home.as_ref().map(|home| {
        home.join(".config")
            .join("Claude")
            .join("claude_desktop_config.json")
    })
}

fn scan_claude_json(
    ctx: &DiscoverContext,
    path: &Path,
    out: &mut Vec<Entry>,
    sources: &mut Vec<String>,
) {
    if !path.exists() {
        return;
    }
    note_source(sources, path);
    let global_target = ctx.mcp_target(Scope::Global);
    let text = match read_text(path) {
        Ok(text) => text,
        Err(_) => {
            add_cannot_import(
                ctx,
                Tool::Claude,
                "mcp",
                Scope::Global,
                path,
                &global_target,
                "claude.json",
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
                "mcp",
                Scope::Global,
                path,
                &global_target,
                "claude.json",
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
            "mcp",
            Scope::Global,
            path,
            &global_target,
            "claude.json",
            "配置文件根必须是对象",
            out,
        );
        return;
    };
    if let Some(servers) = map.get("mcpServers") {
        add_servers_value(
            &McpLocation {
                ctx,
                tool: Tool::Claude,
                scope: Scope::Global,
                source: path,
                target: &global_target,
            },
            servers,
            out,
            "claude.json",
        );
    }
    if ctx.scope.includes(Scope::Project)
        && let Some(projects) = map.get("projects").and_then(Value::as_object)
    {
        for (key, value) in projects {
            if !same_project_path(ctx, key) {
                continue;
            }
            if let Some(servers) = value.get("mcpServers") {
                let target = ctx.mcp_target(Scope::Project);
                add_servers_value(
                    &McpLocation {
                        ctx,
                        tool: Tool::Claude,
                        scope: Scope::Project,
                        source: path,
                        target: &target,
                    },
                    servers,
                    out,
                    "claude.json.projects",
                );
            }
        }
    }
}

fn same_project_path(ctx: &DiscoverContext, key: &str) -> bool {
    if key == ctx.cwd_str {
        return true;
    }
    let candidate = Path::new(key);
    if candidate == ctx.cwd {
        return true;
    }
    match (fs::canonicalize(candidate), fs::canonicalize(&ctx.cwd)) {
        (Ok(left), Ok(right)) => left == right,
        _ => false,
    }
}

fn scan_global_agents(
    ctx: &DiscoverContext,
    dir: &Path,
    out: &mut Vec<Entry>,
    sources: &mut Vec<String>,
) {
    if !dir.exists() {
        return;
    }
    note_source(sources, dir);
    for path in collect_markdown_files(dir) {
        let Some(rel) = relative_rel(dir, &path) else {
            continue;
        };
        let key = rel.trim_end_matches(".md").to_string();
        let target = ctx.agent_dir.join("agents").join(&rel);
        add_cannot_import(
            ctx,
            Tool::Claude,
            "agent",
            Scope::Global,
            &path,
            &target,
            &key,
            "全局子代理暂不支持导入",
            out,
        );
    }
}

fn scan_global_rules(
    ctx: &DiscoverContext,
    dir: &Path,
    out: &mut Vec<Entry>,
    sources: &mut Vec<String>,
) {
    if !dir.exists() {
        return;
    }
    note_source(sources, dir);
    for path in collect_markdown_files(dir) {
        let Some(rel) = relative_rel(dir, &path) else {
            continue;
        };
        let key = rel.trim_end_matches(".md").to_string();
        let target = ctx.rules_root(Scope::Global).join("claude").join(&rel);
        let content = match read_text(&path) {
            Ok(text) => text,
            Err(_) => {
                add_cannot_import(
                    ctx,
                    Tool::Claude,
                    "rule",
                    Scope::Global,
                    &path,
                    &target,
                    &key,
                    "无法读取或不是 UTF-8 文本",
                    out,
                );
                continue;
            }
        };
        add_text_entry(
            ctx,
            Tool::Claude,
            "rule",
            Scope::Global,
            &path,
            &target,
            &key,
            content,
            Status::Usable,
            "可直接导入为全局规则",
            Vec::new(),
            out,
        );
    }
}

fn scan_native_agents(dir: &Path, out: &mut Vec<Entry>, sources: &mut Vec<String>) {
    if !dir.exists() {
        return;
    }
    note_source(sources, dir);
    for path in sorted_dir_entries(dir) {
        if path.extension().and_then(|ext| ext.to_str()) != Some("md") {
            continue;
        }
        let Some(name) = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
        else {
            continue;
        };
        let key = name.trim_end_matches(".md").to_string();
        add_already_supported(
            SupportedEntry {
                tool: Tool::Claude,
                kind: "agent",
                scope: Scope::Project,
                source: &path,
                target: &path,
                id_key: &key,
                reason: "Kiana 已原生读取项目子代理",
            },
            out,
            sources,
        );
    }
}

fn scan_native_rules(dir: &Path, out: &mut Vec<Entry>, sources: &mut Vec<String>) {
    if !dir.exists() {
        return;
    }
    note_source(sources, dir);
    for path in collect_markdown_files(dir) {
        let Some(rel) = relative_rel(dir, &path) else {
            continue;
        };
        let key = rel.trim_end_matches(".md").to_string();
        add_already_supported(
            SupportedEntry {
                tool: Tool::Claude,
                kind: "rule",
                scope: Scope::Project,
                source: &path,
                target: &path,
                id_key: &key,
                reason: "Kiana 已原生读取项目规则",
            },
            out,
            sources,
        );
    }
}

fn collect_markdown_files(dir: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(current) = stack.pop() {
        let mut entries = sorted_dir_entries(&current);
        while let Some(path) = entries.pop() {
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
            if path.extension().and_then(|ext| ext.to_str()) == Some("md") {
                files.push(path);
            }
        }
    }
    files.sort_by_key(|path| path_string(path));
    files
}
