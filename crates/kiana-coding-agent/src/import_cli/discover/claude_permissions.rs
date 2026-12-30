//! 解析 Claude Code settings 中的权限模式、规则与额外目录。

use std::collections::BTreeMap;
use std::path::Path;

use kiana_policy::{PermissionMode, RuleDecision, RuleDisposition, RuleSeverity, parse_rule_spec};
use serde_json::Value;

use crate::import_cli::secrets::text_has_secret;
use crate::import_cli::types::{Action, Entry, Item, ItemSpec, Scope, Status, Tool};
use crate::import_cli::util::{
    canonical_digest, path_string, sha256_text, short_hash, truncate_reason,
};

use super::DiscoverContext;
use super::assets::add_cannot_import;

pub(super) fn process_permissions(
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
            "permissionRule",
            scope,
            source,
            target,
            "permissions",
            "permissions 必须是对象",
            out,
        );
        return;
    };
    let sorted: BTreeMap<&String, &Value> = map.iter().collect();
    for (key, val) in sorted {
        match key.as_str() {
            "allow" => process_rule_array(ctx, scope, source, target, "allow", val, out),
            "deny" => process_rule_array(ctx, scope, source, target, "deny", val, out),
            "ask" => process_rule_array(ctx, scope, source, target, "ask", val, out),
            "defaultMode" | "mode" => {
                process_mode(ctx, scope, source, target, key, val, out);
            }
            "additionalDirectories" => process_dirs(ctx, scope, source, target, val, out),
            "disableBypassPermissionsMode" | "disable_bypass_permissions_mode" => {
                process_disable_bypass(ctx, scope, source, target, key, val, out);
            }
            other => {
                add_cannot_import(
                    ctx,
                    Tool::Claude,
                    "permissionRule",
                    scope,
                    source,
                    target,
                    &format!("permissions:{other}"),
                    &format!("暂不支持导入的权限配置键：{other}"),
                    out,
                );
            }
        }
    }
}

fn process_rule_array(
    ctx: &DiscoverContext,
    scope: Scope,
    source: &Path,
    target: &Path,
    bucket: &str,
    value: &Value,
    out: &mut Vec<Entry>,
) {
    let Some(list) = value.as_array() else {
        add_cannot_import(
            ctx,
            Tool::Claude,
            "permissionRule",
            scope,
            source,
            target,
            &format!("permissions:{bucket}"),
            &format!("permissions.{bucket} 必须是数组"),
            out,
        );
        return;
    };
    for entry in list {
        process_rule_entry(ctx, scope, source, target, bucket, entry, out);
    }
}

fn process_rule_entry(
    ctx: &DiscoverContext,
    scope: Scope,
    source: &Path,
    target: &Path,
    bucket: &str,
    entry: &Value,
    out: &mut Vec<Entry>,
) {
    let decision = match bucket {
        "deny" => RuleDecision::Deny,
        "ask" => RuleDecision::Ask,
        _ => RuleDecision::Allow,
    };
    let Some(spec) = entry.as_str() else {
        let hash = short_hash(&canonical_digest(entry));
        add_cannot_import(
            ctx,
            Tool::Claude,
            "permissionRule",
            scope,
            source,
            target,
            &format!("{bucket}:bad:{hash}"),
            &format!("permissions.{bucket} 里的规则条目不是字符串"),
            out,
        );
        return;
    };
    let spec = spec.trim();
    if spec.is_empty() {
        add_cannot_import(
            ctx,
            Tool::Claude,
            "permissionRule",
            scope,
            source,
            target,
            &format!("{bucket}:empty"),
            &format!("permissions.{bucket} 里有空规则"),
            out,
        );
        return;
    }
    let rule_hash = short_hash(spec);
    let id = format!(
        "claude:permissionRule:{}:{bucket}:{rule_hash}",
        scope.as_str()
    );
    let item_target = path_string(target);
    let source_str = path_string(source);
    if text_has_secret(spec) {
        let mut item = Item::new(
            id,
            Tool::Claude,
            ItemSpec {
                kind: "permissionRule",
                scope,
                source: &source_str,
                target: &item_target,
                status: Status::NeedsChanges,
                reason: "权限规则包含疑似密钥，未导入",
            },
        );
        item.importable = false;
        item.secret_keys = vec!["content".to_string()];
        out.push(Entry::new(item, Action::None));
        return;
    }
    let (status, reason) = classify_rule(spec, decision);
    let mut item = Item::new(
        id,
        Tool::Claude,
        ItemSpec {
            kind: "permissionRule",
            scope,
            source: &source_str,
            target: &item_target,
            status,
            reason: &reason,
        },
    );
    item.importable = status != Status::CannotImport;
    if status == Status::CannotImport {
        out.push(Entry::new(item, Action::None));
        return;
    }
    let digest = sha256_text(spec);
    let mut entry = Entry::new(
        item,
        Action::PermissionRule {
            bucket: bucket.to_string(),
            rule: spec.to_string(),
        },
    );
    entry.source_digest = digest.clone();
    entry.payload_digest = digest;
    entry.project_cwd = ctx.project_cwd(scope);
    out.push(entry);
}

fn process_mode(
    ctx: &DiscoverContext,
    scope: Scope,
    source: &Path,
    target: &Path,
    key: &str,
    value: &Value,
    out: &mut Vec<Entry>,
) {
    let id_key = format!("permissions:{key}");
    let Some(raw) = value.as_str() else {
        add_cannot_import(
            ctx,
            Tool::Claude,
            "permissionMode",
            scope,
            source,
            target,
            &id_key,
            &format!("permissions.{key} 必须是字符串"),
            out,
        );
        return;
    };
    let Some(mode) = PermissionMode::parse(raw) else {
        add_cannot_import(
            ctx,
            Tool::Claude,
            "permissionMode",
            scope,
            source,
            target,
            &id_key,
            &format!("不支持的权限模式（permissions.{key}）"),
            out,
        );
        return;
    };
    let item = Item::new(
        format!("claude:permissionMode:{}:{key}", scope.as_str()),
        Tool::Claude,
        ItemSpec {
            kind: "permissionMode",
            scope,
            source: &path_string(source),
            target: &path_string(target),
            status: Status::Usable,
            reason: &format!("映射为权限模式 {}", mode.as_str()),
        },
    );
    let digest = sha256_text(raw);
    let mut entry = Entry::new(
        item,
        Action::PermissionMode {
            value: mode.as_str().to_string(),
        },
    );
    entry.source_digest = digest.clone();
    entry.payload_digest = digest;
    entry.project_cwd = ctx.project_cwd(scope);
    out.push(entry);
}

fn process_dirs(
    ctx: &DiscoverContext,
    scope: Scope,
    source: &Path,
    target: &Path,
    value: &Value,
    out: &mut Vec<Entry>,
) {
    let Some(list) = value.as_array() else {
        add_cannot_import(
            ctx,
            Tool::Claude,
            "permissionDir",
            scope,
            source,
            target,
            "permissions:additionalDirectories",
            "permissions.additionalDirectories 必须是数组",
            out,
        );
        return;
    };
    for entry in list {
        let Some(dir) = entry.as_str().map(str::trim).filter(|dir| !dir.is_empty()) else {
            let hash = short_hash(&canonical_digest(entry));
            add_cannot_import(
                ctx,
                Tool::Claude,
                "permissionDir",
                scope,
                source,
                target,
                &format!("additionalDirectories:bad:{hash}"),
                "additionalDirectories 里的条目不是非空字符串",
                out,
            );
            continue;
        };
        let item = Item::new(
            format!(
                "claude:permissionDir:{}:{}",
                scope.as_str(),
                short_hash(dir)
            ),
            Tool::Claude,
            ItemSpec {
                kind: "permissionDir",
                scope,
                source: &path_string(source),
                target: &path_string(target),
                status: Status::Usable,
                reason: "导入为额外可写目录 additionalDirectories",
            },
        );
        if text_has_secret(dir) {
            let mut item = item;
            item.status = Status::NeedsChanges.as_str().to_string();
            item.importable = false;
            item.reason = "目录包含疑似密钥，未导入".to_string();
            item.secret_keys = vec!["content".to_string()];
            out.push(Entry::new(item, Action::None));
            continue;
        }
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

fn process_disable_bypass(
    ctx: &DiscoverContext,
    scope: Scope,
    source: &Path,
    target: &Path,
    key: &str,
    value: &Value,
    out: &mut Vec<Entry>,
) {
    let normalized = match value {
        Value::Bool(flag) => Some(*flag),
        Value::String(text) => {
            let lower = text.trim().to_ascii_lowercase();
            if lower == "disable" || lower == "true" {
                Some(true)
            } else if lower == "false" {
                Some(false)
            } else {
                None
            }
        }
        _ => None,
    };
    let id_key = format!("permissions:{key}");
    let Some(flag) = normalized else {
        add_cannot_import(
            ctx,
            Tool::Claude,
            "permissionMode",
            scope,
            source,
            target,
            &id_key,
            "disableBypassPermissionsMode 的值无效",
            out,
        );
        return;
    };
    let item = Item::new(
        format!(
            "claude:permissionMode:{}:disableBypassPermissionsMode",
            scope.as_str()
        ),
        Tool::Claude,
        ItemSpec {
            kind: "permissionMode",
            scope,
            source: &path_string(source),
            target: &path_string(target),
            status: Status::Usable,
            reason: "导入为禁止跳过权限检查设置",
        },
    );
    let digest = canonical_digest(&Value::Bool(flag));
    let mut entry = Entry::new(
        item,
        Action::PermissionKey {
            key: "disableBypassPermissionsMode".to_string(),
            value: Value::Bool(flag),
        },
    );
    entry.source_digest = digest.clone();
    entry.payload_digest = digest;
    entry.project_cwd = ctx.project_cwd(scope);
    out.push(entry);
}

fn classify_rule(spec: &str, decision: RuleDecision) -> (Status, String) {
    let outcome = parse_rule_spec(spec, decision);
    let fatal = outcome.rule.is_none()
        || outcome.diagnostics.iter().any(|diagnostic| {
            diagnostic.severity == RuleSeverity::Error
                || diagnostic.disposition == RuleDisposition::Dropped
        });
    let messages: Vec<String> = outcome
        .diagnostics
        .iter()
        .map(|diagnostic| diagnostic.message.clone())
        .filter(|message| !message.trim().is_empty())
        .collect();
    let diagnostic_text = truncate_reason(&messages.join("；"), 200);
    if fatal {
        let reason = if diagnostic_text.is_empty() {
            "权限规则无法解析".to_string()
        } else {
            format!("权限规则无法导入：{diagnostic_text}")
        };
        (Status::CannotImport, reason)
    } else if !messages.is_empty() {
        (
            Status::NeedsChanges,
            format!("权限规则会被收紧或降级，请确认：{diagnostic_text}"),
        )
    } else {
        (Status::Usable, "可直接导入为权限规则".to_string())
    }
}
