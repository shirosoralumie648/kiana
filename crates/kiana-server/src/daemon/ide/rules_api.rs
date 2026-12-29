//! Serves the project rules page: lists the effective rules and saves a new rule file.
//!
//! Endpoints:
//! - `GET /api/v1/spaces/:id/rules`
//! - `POST /api/v1/spaces/:id/rules`

use std::fs;

use hyper::StatusCode;
use kiana_session::project_rules::{RuleInfo, list_project_rules, validate_rule_pattern};
use serde::Deserialize;
use serde_json::{Value, json};

use super::{Ide, IdeError, Space, paths};
use crate::event_feed::EventFeed;

/// 保存一条规则时请求体的形状。
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct SaveRule {
    name: String,
    content: String,
    #[serde(default)]
    paths: Vec<String>,
}

/// 列出生效的规则（开场规则与按路径规则）及发现时的诊断。
pub(super) fn list(ide: &Ide, space: &Space) -> Result<Value, IdeError> {
    let snapshot = list_project_rules(
        &space.root.to_string_lossy(),
        &ide.agent_dir.to_string_lossy(),
        space.trusted(),
    );
    let rules: Vec<Value> = snapshot.rules.iter().map(rule_json).collect();
    let diagnostics: Vec<Value> = snapshot
        .diagnostics
        .iter()
        .map(|diagnostic| {
            json!({
                "file": diagnostic.path.clone().unwrap_or_default(),
                "line": diagnostic_line(&diagnostic.message),
                "message": diagnostic.message,
            })
        })
        .collect();
    Ok(json!({ "rules": rules, "diagnostics": diagnostics }))
}

fn rule_json(rule: &RuleInfo) -> Value {
    json!({
        "path": rule.path,
        "origin": rule.origin,
        "patterns": rule.patterns,
        "eager": rule.eager,
        "bytes": rule.bytes,
    })
}

/// 从规则诊断文案里取出行号（`... at line N`）。
fn diagnostic_line(message: &str) -> Option<u32> {
    let rest = message.split(" at line ").nth(1)?;
    let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
    digits.parse().ok()
}

/// 把用户提交的规则写进 `<cwd>/.kiana/rules/<name>.md`。
pub(super) fn save(
    ide: &Ide,
    space: &Space,
    body: &[u8],
    feed: &EventFeed,
) -> Result<Value, IdeError> {
    if !space.trusted() {
        return Err(IdeError::new(
            StatusCode::FORBIDDEN,
            "E_WORKSPACE_UNTRUSTED",
            "Saving project rules requires a trusted workspace",
        ));
    }
    let request: SaveRule = super::parse(body)?;
    let file_name = rule_file_name(&request.name)?;
    let patterns = rule_patterns(&request.paths)?;
    let relative = paths::relative_path(&format!(".kiana/rules/{file_name}"))?;
    paths::validate_planned_path(&space.root, &relative)?;
    fs::create_dir_all(space.root.join(".kiana").join("rules"))?;
    let target = paths::resolve(&space.root, &relative, true)?;
    if target.symlink_metadata().is_ok() {
        return Err(IdeError::new(
            StatusCode::CONFLICT,
            "E_RULE_EXISTS",
            "A rule with this name already exists",
        ));
    }
    let rendered = render_rule(&request.content, &patterns);
    kiana_config::atomic_file::write_atomic(
        &target,
        rendered.as_bytes(),
        kiana_config::atomic_file::AtomicWriteMode::ProjectShared,
    )?;
    let etag = super::files::etag(rendered.as_bytes());
    super::files::publish(feed, space, "write", &relative, None, Some(&etag));
    Ok(json!({ "path": paths::wire_path(&relative), "etag": etag }))
}

/// 规则名只允许安全文件名：自动补 `.md`，拒绝路径分隔符、`..` 和绝对路径。
fn rule_file_name(name: &str) -> Result<String, IdeError> {
    let name = name.trim();
    if name.is_empty() {
        return Err(IdeError::with_message(
            StatusCode::BAD_REQUEST,
            "E_INVALID_RULE_NAME",
            "A rule name is required",
        ));
    }
    if name.contains(['/', '\\', '\0', ':'])
        || name.contains("..")
        || name.starts_with('.')
        || name.chars().any(char::is_control)
    {
        return Err(IdeError::with_message(
            StatusCode::BAD_REQUEST,
            "E_INVALID_RULE_NAME",
            format!("Invalid rule name: {name:?}"),
        ));
    }
    if name.to_ascii_lowercase().ends_with(".md") {
        Ok(name.to_owned())
    } else {
        Ok(format!("{name}.md"))
    }
}

/// 校验每一条 `paths` glob；错误里写明是第几条。
fn rule_patterns(paths: &[String]) -> Result<Vec<String>, IdeError> {
    let mut patterns = Vec::new();
    for (index, raw) in paths.iter().enumerate() {
        let pattern = raw.trim();
        if pattern.is_empty() {
            continue;
        }
        if pattern.contains(['\n', '\r']) {
            return Err(IdeError::with_message(
                StatusCode::BAD_REQUEST,
                "E_INVALID_RULE_PATH",
                format!(
                    "Invalid rule path pattern at position {}: {pattern:?}",
                    index + 1
                ),
            ));
        }
        if let Err(error) = validate_rule_pattern(pattern) {
            return Err(IdeError::with_message(
                StatusCode::BAD_REQUEST,
                "E_INVALID_RULE_PATH",
                format!(
                    "Invalid rule path pattern at position {}: {pattern:?}: {error}",
                    index + 1
                ),
            ));
        }
        patterns.push(pattern.to_owned());
    }
    Ok(patterns)
}

/// 有 `paths` 时写 frontmatter；没有 `paths` 时就是开场规则。
fn render_rule(content: &str, patterns: &[String]) -> String {
    if patterns.is_empty() {
        return content.to_owned();
    }
    let mut rendered = String::from("---\npaths:\n");
    for pattern in patterns {
        rendered.push_str("  - ");
        rendered.push_str(&kiana_json::js_quote(pattern));
        rendered.push('\n');
    }
    rendered.push_str("---\n");
    rendered.push_str(content);
    rendered
}
