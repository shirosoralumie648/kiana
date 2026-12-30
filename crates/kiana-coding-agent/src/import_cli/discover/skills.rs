//! 技能目录扫描与文件收集。

use std::fs;
use std::path::Path;

use kiana_core::frontmatter::parse_frontmatter;
use serde_json::Value;

use crate::import_cli::secrets::text_has_secret;
use crate::import_cli::types::{Action, Entry, FilePayload, Item, ItemSpec, Scope, Status, Tool};
use crate::import_cli::util::{
    path_string, read_text, safe_relative, sha256_bytes, sha256_text, short_hash,
};

use super::assets::{relative_rel, sorted_dir_entries};
use super::{DiscoverContext, note_source};

pub fn scan_skills_root(
    ctx: &DiscoverContext,
    tool: Tool,
    scope: Scope,
    root: &Path,
    out: &mut Vec<Entry>,
    sources: &mut Vec<String>,
) {
    if !root.exists() {
        return;
    }
    note_source(sources, root);
    let entries = sorted_dir_entries(root);
    for path in entries {
        let Some(name) = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
        else {
            continue;
        };
        if super::super::util::is_symlink(&path) {
            let item = Item::new(
                format!("{}:skill:{}:{}", tool.as_str(), scope.as_str(), name),
                tool,
                ItemSpec {
                    kind: "skill",
                    scope,
                    source: &path_string(&path),
                    target: &path_string(&ctx.skills_root(scope).join(&name)),
                    status: Status::CannotImport,
                    reason: "符号链接技能目录未导入",
                },
            );
            out.push(Entry::new(item, Action::None));
            continue;
        }
        if !path.is_dir() {
            continue;
        }
        let skill_md = path.join("SKILL.md");
        if skill_md.exists() {
            add_skill_entry(ctx, tool, scope, &path, &name, out);
        }
    }
}

fn push_skill_cannot(
    tool: Tool,
    scope: Scope,
    source: &str,
    target: &Path,
    id: &str,
    reason: &str,
    out: &mut Vec<Entry>,
) {
    let item = Item::new(
        id.to_string(),
        tool,
        ItemSpec {
            kind: "skill",
            scope,
            source,
            target: &path_string(target),
            status: Status::CannotImport,
            reason,
        },
    );
    out.push(Entry::new(item, Action::None));
}

fn resolve_skill_name(front_name: Option<&str>, dir_name: &str) -> Result<String, &'static str> {
    match front_name {
        Some(name) if valid_skill_name(name) => Ok(name.to_string()),
        Some(_) => Err("技能 name 只能包含小写字母、数字和连字符"),
        None if valid_skill_name(dir_name) => Ok(dir_name.to_string()),
        None => Err("技能目录名只能包含小写字母、数字和连字符"),
    }
}

struct SkillHeader {
    skill_name: String,
    has_description: bool,
    advanced: bool,
}

fn load_skill_header(skill_dir: &Path, dir_name: &str) -> Result<SkillHeader, String> {
    let content = read_text(&skill_dir.join("SKILL.md"))
        .map_err(|_| "无法读取 SKILL.md 或不是 UTF-8 文本".to_string())?;
    let parsed = parse_frontmatter(&content).map_err(|error| {
        format!(
            "frontmatter 解析失败（第 {} 行第 {} 列）",
            error.line(),
            error.column()
        )
    })?;
    let front = parsed.frontmatter;
    let front_name = front.get("name").and_then(Value::as_str);
    let skill_name = resolve_skill_name(front_name, dir_name).map_err(str::to_string)?;
    let has_description = front
        .get("description")
        .and_then(Value::as_str)
        .is_some_and(|text| !text.trim().is_empty());
    let advanced = ["model", "effort", "context", "agent", "hooks"]
        .iter()
        .any(|key| front.contains_key(*key));
    Ok(SkillHeader {
        skill_name,
        has_description,
        advanced,
    })
}

enum SkillFilesOutcome {
    Files(Vec<FilePayload>),
    Secret(String),
    Empty,
}

fn gather_skill_files(
    tool: Tool,
    scope: Scope,
    skill_dir: &Path,
    target: &Path,
    item_id: &str,
    out: &mut Vec<Entry>,
) -> SkillFilesOutcome {
    let mut files = Vec::new();
    let mut skipped: Vec<(String, &'static str)> = Vec::new();
    collect_skill_files(skill_dir, skill_dir, &mut files, &mut skipped);
    for (rel, reason) in skipped {
        let file_id = format!("{item_id}:file:{}", short_hash(&rel));
        let file_reason = format!("{reason}：{rel}");
        let file_source = path_string(&skill_dir.join(&rel));
        push_skill_cannot(
            tool,
            scope,
            &file_source,
            &target.join(&rel),
            &file_id,
            &file_reason,
            out,
        );
    }
    let secret_file = files.iter().find_map(|file| {
        String::from_utf8(file.bytes.clone())
            .ok()
            .filter(|text| text_has_secret(text))
            .map(|_| file.rel.clone())
    });
    if let Some(rel) = secret_file {
        return SkillFilesOutcome::Secret(rel);
    }
    if files.is_empty() {
        return SkillFilesOutcome::Empty;
    }
    SkillFilesOutcome::Files(files)
}

fn add_skill_entry(
    ctx: &DiscoverContext,
    tool: Tool,
    scope: Scope,
    skill_dir: &Path,
    dir_name: &str,
    out: &mut Vec<Entry>,
) {
    let source_str = path_string(skill_dir);
    let fallback_id = format!("{}:skill:{}:{}", tool.as_str(), scope.as_str(), dir_name);
    let fallback_target = ctx.skills_root(scope).join(dir_name);
    let header = match load_skill_header(skill_dir, dir_name) {
        Ok(header) => header,
        Err(reason) => {
            push_skill_cannot(
                tool,
                scope,
                &source_str,
                &fallback_target,
                &fallback_id,
                &reason,
                out,
            );
            return;
        }
    };
    let target = ctx.skills_root(scope).join(&header.skill_name);
    let item_id = format!(
        "{}:skill:{}:{}",
        tool.as_str(),
        scope.as_str(),
        header.skill_name
    );
    if !header.has_description {
        push_skill_cannot(
            tool,
            scope,
            &source_str,
            &target,
            &item_id,
            "技能缺少非空 description",
            out,
        );
        return;
    }
    let files = match gather_skill_files(tool, scope, skill_dir, &target, &item_id, out) {
        SkillFilesOutcome::Files(files) => files,
        SkillFilesOutcome::Secret(rel) => {
            let mut item = Item::new(
                item_id,
                tool,
                ItemSpec {
                    kind: "skill",
                    scope,
                    source: &source_str,
                    target: &path_string(&target),
                    status: Status::NeedsChanges,
                    reason: &format!("技能文件包含疑似密钥，请先移除：{rel}"),
                },
            );
            item.secret_keys = vec!["content".to_string()];
            out.push(Entry::new(item, Action::None));
            return;
        }
        SkillFilesOutcome::Empty => {
            push_skill_cannot(
                tool,
                scope,
                &source_str,
                &target,
                &item_id,
                "技能目录里没有可导入的文件",
                out,
            );
            return;
        }
    };
    let mut digest_input = String::new();
    for file in &files {
        digest_input.push_str(&file.rel);
        digest_input.push(':');
        digest_input.push_str(&sha256_bytes(&file.bytes));
        digest_input.push('\n');
    }
    let digest = sha256_text(&digest_input);
    let (status, reason) = if header.advanced {
        (
            Status::NeedsChanges,
            "技能包含 model/hooks 等高级字段，当前仅导入技能文本（#295）",
        )
    } else {
        (Status::Usable, "可直接导入")
    };
    let mut item = Item::new(
        item_id,
        tool,
        ItemSpec {
            kind: "skill",
            scope,
            source: &source_str,
            target: &path_string(&target),
            status,
            reason,
        },
    );
    if header.advanced {
        item.importable = true;
    }
    let mut entry = Entry::new(item, Action::Skill { files });
    entry.source_digest = digest.clone();
    entry.payload_digest = digest;
    entry.project_cwd = ctx.project_cwd(scope);
    out.push(entry);
}

fn valid_skill_name(name: &str) -> bool {
    !name.is_empty()
        && name
            .chars()
            .all(|ch| ch.is_ascii_lowercase() || ch.is_ascii_digit() || ch == '-')
}

fn collect_skill_files(
    root: &Path,
    dir: &Path,
    files: &mut Vec<FilePayload>,
    skipped: &mut Vec<(String, &'static str)>,
) {
    let mut entries = sorted_dir_entries(dir);
    entries.sort_by_key(|path| path.file_name().map(|n| n.to_string_lossy().into_owned()));
    for path in entries {
        let Some(name) = path.file_name().map(|n| n.to_string_lossy().into_owned()) else {
            continue;
        };
        let Some(rel) = relative_rel(root, &path) else {
            continue;
        };
        if super::super::util::is_symlink(&path) {
            skipped.push((rel, "符号链接未复制"));
            continue;
        }
        if path.is_dir() {
            if name.starts_with('.') || name == "node_modules" {
                continue;
            }
            collect_skill_files(root, &path, files, skipped);
            continue;
        }
        if !path.is_file() {
            continue;
        }
        if is_sensitive_file(&name) {
            skipped.push((rel, "敏感文件未复制"));
            continue;
        }
        if !safe_relative(&rel) {
            continue;
        }
        if let Ok(bytes) = fs::read(&path) {
            files.push(FilePayload { rel, bytes });
        } else {
            skipped.push((rel, "文件无法读取，未复制"));
        }
    }
}

fn is_sensitive_file(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower == ".env"
        || lower.starts_with(".env.")
        || lower.ends_with(".key")
        || lower.ends_with(".pem")
        || matches!(
            lower.as_str(),
            "auth.json" | "mcp-auth.json" | "credentials.json" | "id_rsa" | "id_ed25519" | ".netrc"
        )
}
