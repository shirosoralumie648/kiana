//! 应用勾选的导入项，并把摘要和操作记录写入 `state.json`。

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use kiana_config::settings::permissions::update_permissions_file;
use kiana_config::settings::{FingerprintExpectation, SettingsValueError};
use kiana_config::trust::manager::ProjectTrustStore;
use kiana_core::mcp_servers::validate_mcp_server_config;
use kiana_extensions::builtins::mcp::config::{add_mcp_server_config, remove_mcp_server_config};
use serde_json::Value;

use super::discover::DiscoverContext;
use super::marker::plan_append;
use super::state::{pending_hooks_path, save_pending_hooks, save_state};
use super::target_io::{
    expected_skill_files, make_settings_manager, mcp_write_digest, read_mcp_servers_map,
    settings_scope,
};
use super::types::{
    Action, AppliedItem, AppliedOp, ApplyOutput, Batch, Entry, Manifest, PendingHook,
    PendingHooksFile, ReauthRow, ResultRow, StateFile, StoredFile,
};
use super::util::{
    canonical_digest, path_exists, read_text, remove_empty_dirs, safe_relative, sha256_text,
    write_bytes_atomic, write_text_atomic,
};

pub struct ApplyResult {
    pub output: ApplyOutput,
    pub had_failure: bool,
}

struct StepOutcome {
    outcome: &'static str,
    reason: String,
    applied: Option<AppliedItem>,
}

pub fn apply_entries(
    entries: &[Entry],
    manifest: &Manifest,
    ctx: &DiscoverContext,
    agent_dir: &str,
    state: &mut StateFile,
    pending: &mut PendingHooksFile,
) -> Result<ApplyResult, String> {
    let import_id = uuid::Uuid::new_v4().to_string();
    let pending_before = pending.hooks.len();
    let mut results = Vec::new();
    let mut reauth = Vec::new();
    let mut batch_items = Vec::new();
    let mut staged_ids = HashSet::new();
    let mut had_failure = false;
    for entry in entries {
        let item = &entry.item;
        if item.already_imported {
            results.push(row(&item.id, "alreadyImported", &item.reason));
            continue;
        }
        if !item.selected {
            let reason = if item.importable {
                "未勾选".to_string()
            } else if item.reason.is_empty() {
                "不可导入".to_string()
            } else {
                item.reason.clone()
            };
            results.push(row(&item.id, "skipped", &reason));
            continue;
        }
        if !item.importable || matches!(entry.action, Action::None) {
            results.push(row(&item.id, "skipped", &item.reason));
            continue;
        }
        if item.scope == "project" && !project_is_trusted(agent_dir, ctx, entry) {
            had_failure = true;
            results.push(row(
                &item.id,
                "failed",
                "项目未受信任，请先在 Kiana 中信任该项目后再导入",
            ));
            continue;
        }
        match apply_one(entry, &import_id, ctx, agent_dir, pending, &mut reauth) {
            Ok(step) => {
                if step.outcome == "staged" {
                    staged_ids.insert(item.id.clone());
                }
                if let Some(applied) = step.applied {
                    batch_items.push(applied);
                }
                results.push(row(&item.id, step.outcome, &step.reason));
            }
            Err(reason) => {
                had_failure = true;
                results.push(row(&item.id, "failed", &reason));
            }
        }
    }
    if !staged_ids.is_empty() {
        if let Err(error) = save_pending_hooks(agent_dir, pending) {
            pending.hooks.truncate(pending_before);
            had_failure = true;
            for row in results.iter_mut() {
                if staged_ids.contains(&row.id) {
                    row.outcome = "failed".to_string();
                    row.reason = format!("保存待确认 hooks 失败：{error}");
                }
            }
            batch_items.retain(|item| !staged_ids.contains(&item.item_id));
        }
    }
    let final_import_id = if batch_items.is_empty() {
        String::new()
    } else {
        remove_superseded(state, &batch_items);
        state.batches.push(Batch {
            import_id: import_id.clone(),
            created_at: chrono::Utc::now().to_rfc3339(),
            items: batch_items,
        });
        save_state(agent_dir, state)?;
        import_id
    };
    Ok(ApplyResult {
        output: ApplyOutput {
            manifest: manifest.clone(),
            import_id: final_import_id,
            results,
            reauth,
        },
        had_failure,
    })
}

fn row(id: &str, outcome: &str, reason: &str) -> ResultRow {
    ResultRow {
        id: id.to_string(),
        outcome: outcome.to_string(),
        reason: reason.to_string(),
    }
}

fn project_is_trusted(agent_dir: &str, ctx: &DiscoverContext, entry: &Entry) -> bool {
    let cwd = entry.project_cwd.as_deref().unwrap_or(&ctx.cwd_str);
    matches!(ProjectTrustStore::new(agent_dir).get(cwd), Ok(Some(true)))
}

fn remove_superseded(state: &mut StateFile, new_items: &[AppliedItem]) {
    for batch in state.batches.iter_mut() {
        batch.items.retain(|old| {
            !new_items.iter().any(|new| {
                old.item_id == new.item_id
                    && old.tool == new.tool
                    && old.kind == new.kind
                    && old.scope == new.scope
                    && old.target == new.target
                    && old.cwd == new.cwd
            })
        });
    }
    state.batches.retain(|batch| !batch.items.is_empty());
}

fn applied_item(entry: &Entry, op: AppliedOp) -> AppliedItem {
    AppliedItem {
        item_id: entry.item.id.clone(),
        tool: entry.item.tool.clone(),
        kind: entry.item.kind.clone(),
        scope: entry.item.scope.clone(),
        source: entry.item.source.clone(),
        target: entry.item.target.clone(),
        source_digest: entry.source_digest.clone(),
        payload_digest: entry.payload_digest.clone(),
        op,
        cwd: entry.project_cwd.clone(),
        reauth_server: entry.reauth_server.clone(),
        login_hint: entry.login_hint.clone(),
    }
}

fn step(outcome: &'static str, reason: String, entry: &Entry, op: AppliedOp) -> StepOutcome {
    StepOutcome {
        outcome,
        reason,
        applied: Some(applied_item(entry, op)),
    }
}

fn apply_one(
    entry: &Entry,
    import_id: &str,
    ctx: &DiscoverContext,
    agent_dir: &str,
    pending: &mut PendingHooksFile,
    reauth: &mut Vec<ReauthRow>,
) -> Result<StepOutcome, String> {
    let target = entry.item.target.as_str();
    match &entry.action {
        Action::None => Err("该项没有可应用的动作".to_string()),
        Action::AppendBlock { content } => apply_append(entry, import_id, content),
        Action::CreateFile { content } => apply_file(entry, content),
        Action::Skill { files } => apply_skill(entry, files),
        Action::Mcp { name, config } => apply_mcp(entry, name, config, reauth),
        Action::PermissionRule { bucket, rule } => apply_permission_array(entry, bucket, rule),
        Action::PermissionDir { dir } => {
            apply_permission_array(entry, "additionalDirectories", dir)
        }
        Action::PermissionMode { value } => apply_permission_mode(entry, value),
        Action::PermissionKey { key, value } => apply_permission_key(entry, key, value),
        Action::Setting { key_path, value } => apply_setting(entry, ctx, key_path, value),
        Action::Hook {
            event,
            matcher,
            handler,
        } => apply_hook(
            entry,
            import_id,
            agent_dir,
            pending,
            event,
            matcher.as_deref(),
            handler,
        ),
    }
    .map(|mut step| {
        if step.reason.is_empty() {
            step.reason = format!("已应用到 {target}");
        }
        step
    })
}

fn apply_append(entry: &Entry, import_id: &str, content: &str) -> Result<StepOutcome, String> {
    let target = Path::new(&entry.item.target);
    let created_file = !path_exists(target);
    let existing = if created_file {
        None
    } else {
        Some(read_text(target).map_err(|error| format!("读取目标指令文件失败：{error}"))?)
    };
    let plan = plan_append(existing.as_deref(), import_id, &entry.item.id, content);
    write_text_atomic(target, &plan.new_content, false)
        .map_err(|error| format!("写入目标指令文件失败：{error}"))?;
    Ok(step(
        "applied",
        format!("已追加到 {}", entry.item.target),
        entry,
        AppliedOp::Instruction {
            marker_hash: plan.marker_hash,
            sep: plan.sep,
            block_digest: plan.block_digest,
            created_file,
        },
    ))
}

fn apply_file(entry: &Entry, content: &str) -> Result<StepOutcome, String> {
    let target = Path::new(&entry.item.target);
    let created_file = !path_exists(target);
    let project = entry.item.scope == "project";
    write_text_atomic(target, content, project)
        .map_err(|error| format!("写入目标文件失败：{error}"))?;
    Ok(step(
        "applied",
        format!("已写入 {}", entry.item.target),
        entry,
        AppliedOp::File {
            digest: sha256_text(content),
            created_file,
        },
    ))
}

fn apply_skill(entry: &Entry, files: &[super::types::FilePayload]) -> Result<StepOutcome, String> {
    let target = Path::new(&entry.item.target);
    let stop = target.parent().map(Path::to_path_buf);
    let project = entry.item.scope == "project";
    let mut written: Vec<PathBuf> = Vec::new();
    for file in files {
        if !safe_relative(&file.rel) {
            cleanup_skill(&written, target, stop.as_deref());
            return Err(format!("技能文件路径不安全：{}", file.rel));
        }
        let dest = target.join(&file.rel);
        if path_exists(&dest) {
            cleanup_skill(&written, target, stop.as_deref());
            return Err(format!("目标技能文件已存在：{}", file.rel));
        }
        if let Err(error) = write_bytes_atomic(&dest, &file.bytes, project) {
            cleanup_skill(&written, target, stop.as_deref());
            return Err(format!("写入技能文件失败：{error}"));
        }
        written.push(dest);
    }
    let stored = expected_skill_files(files)
        .into_iter()
        .map(|(rel, sha256)| StoredFile { rel, sha256 })
        .collect();
    Ok(step(
        "applied",
        format!("已导入技能到 {}", entry.item.target),
        entry,
        AppliedOp::Skill { files: stored },
    ))
}

fn cleanup_skill(written: &[PathBuf], target: &Path, stop: Option<&Path>) {
    for path in written.iter().rev() {
        let _ = fs::remove_file(path);
    }
    for path in written {
        if let (Some(parent), Some(stop)) = (path.parent(), stop) {
            remove_empty_dirs(parent, stop);
        }
    }
    if let Some(stop) = stop {
        remove_empty_dirs(target, stop);
    }
}

fn apply_mcp(
    entry: &Entry,
    name: &str,
    config: &Value,
    reauth: &mut Vec<ReauthRow>,
) -> Result<StepOutcome, String> {
    let target = Path::new(&entry.item.target);
    let created_file = !path_exists(target);
    if let Some(servers) = read_mcp_servers_map(target)? {
        if servers.contains_key(name) {
            return Err("目标已存在同名 MCP 服务器且配置不同，不会覆盖".to_string());
        }
    }
    let validated = validate_mcp_server_config(name, config)
        .map_err(|error| format!("MCP 配置无法映射：{error}"))?;
    if let Some(parent) = target.parent() {
        fs::create_dir_all(parent).map_err(|error| format!("创建目标目录失败：{error}"))?;
    }
    let replaced = add_mcp_server_config(target, name, &validated)
        .map_err(|error| format!("写入 MCP 配置失败：{error}"))?;
    if replaced {
        let _ = remove_mcp_server_config(target, name);
        return Err("目标已存在同名 MCP 服务器，不会覆盖".to_string());
    }
    let expected = mcp_write_digest(name, config)?;
    let actual =
        read_mcp_servers_map(target)?.and_then(|servers| servers.get(name).map(canonical_digest));
    if actual.as_deref() != Some(expected.as_str()) {
        let _ = remove_mcp_server_config(target, name);
        return Err("写入 MCP 配置后校验失败".to_string());
    }
    if entry.item.needs_login {
        let server = entry
            .reauth_server
            .clone()
            .unwrap_or_else(|| name.to_string());
        let hint = entry
            .login_hint
            .clone()
            .unwrap_or_else(|| format!("kiana mcp login {server}"));
        reauth.push(ReauthRow { server, hint });
    }
    Ok(step(
        "applied",
        format!("已添加 MCP 服务器 {name} 到 {}", entry.item.target),
        entry,
        AppliedOp::Mcp {
            name: name.to_string(),
            config_digest: expected,
            created_file,
        },
    ))
}

fn apply_permission_array(entry: &Entry, bucket: &str, value: &str) -> Result<StepOutcome, String> {
    let target = Path::new(&entry.item.target);
    let created_file = !path_exists(target);
    let mut created_bucket = false;
    let changed = update_permissions_file(target, |permissions| {
        let map = permissions
            .as_object_mut()
            .ok_or_else(|| SettingsValueError::new("目标权限配置格式不正确，不会覆盖"))?;
        created_bucket = matches!(map.get(bucket), None | Some(Value::Null));
        let slot = map
            .entry(bucket.to_string())
            .or_insert_with(|| Value::Array(Vec::new()));
        if slot.is_null() {
            *slot = Value::Array(Vec::new());
        }
        let Some(array) = slot.as_array_mut() else {
            return Err(SettingsValueError::new(format!(
                "目标 permissions.{bucket} 不是数组，不会覆盖"
            )));
        };
        if array.iter().any(|item| item.as_str() == Some(value)) {
            return Ok(false);
        }
        array.push(Value::String(value.to_string()));
        Ok(true)
    })
    .map_err(|error| format!("写入权限配置失败：{error}"))?;
    if !changed {
        return Ok(StepOutcome {
            outcome: "alreadyImported",
            reason: "目标已存在相同权限规则，无需重复写入".to_string(),
            applied: None,
        });
    }
    Ok(step(
        "applied",
        format!("已添加权限规则到 {}", entry.item.target),
        entry,
        AppliedOp::PermissionArray {
            bucket: bucket.to_string(),
            value_hash: sha256_text(value),
            created_bucket,
            created_file,
        },
    ))
}

fn apply_permission_mode(entry: &Entry, value: &str) -> Result<StepOutcome, String> {
    let target = Path::new(&entry.item.target);
    let created_file = !path_exists(target);
    let owned = value.to_string();
    let changed = update_permissions_file(target, |permissions| {
        let map = permissions
            .as_object_mut()
            .ok_or_else(|| SettingsValueError::new("目标权限配置格式不正确，不会覆盖"))?;
        if map.get("mode").and_then(Value::as_str) == Some(owned.as_str()) {
            return Ok(false);
        }
        map.insert("mode".to_string(), Value::String(owned.clone()));
        Ok(true)
    })
    .map_err(|error| format!("写入权限配置失败：{error}"))?;
    if !changed {
        return Ok(StepOutcome {
            outcome: "alreadyImported",
            reason: "目标权限模式已存在且值相同，无需重复写入".to_string(),
            applied: None,
        });
    }
    Ok(step(
        "applied",
        format!("已设置权限模式到 {}", entry.item.target),
        entry,
        AppliedOp::PermissionKey {
            key: "mode".to_string(),
            value_digest: canonical_digest(&Value::String(owned)),
            created_key: true,
            created_file,
        },
    ))
}

fn apply_permission_key(entry: &Entry, key: &str, value: &Value) -> Result<StepOutcome, String> {
    let target = Path::new(&entry.item.target);
    let created_file = !path_exists(target);
    let key_owned = key.to_string();
    let value_owned = value.clone();
    let changed = update_permissions_file(target, |permissions| {
        let map = permissions
            .as_object_mut()
            .ok_or_else(|| SettingsValueError::new("目标权限配置格式不正确，不会覆盖"))?;
        if map
            .get(&key_owned)
            .is_some_and(|current| !current.is_null())
        {
            return Ok(false);
        }
        map.insert(key_owned.clone(), value_owned.clone());
        Ok(true)
    })
    .map_err(|error| format!("写入权限配置失败：{error}"))?;
    if !changed {
        return Ok(StepOutcome {
            outcome: "alreadyImported",
            reason: "目标权限设置已存在且值相同，无需重复写入".to_string(),
            applied: None,
        });
    }
    Ok(step(
        "applied",
        format!("已写入权限设置到 {}", entry.item.target),
        entry,
        AppliedOp::PermissionKey {
            key: key_owned,
            value_digest: canonical_digest(&value_owned),
            created_key: true,
            created_file,
        },
    ))
}

fn apply_setting(
    entry: &Entry,
    ctx: &DiscoverContext,
    key_path: &str,
    value: &Value,
) -> Result<StepOutcome, String> {
    let target = Path::new(&entry.item.target);
    let created_file = !path_exists(target);
    let cwd = entry.project_cwd.as_deref().unwrap_or(&ctx.cwd_str);
    let manager = make_settings_manager(cwd, &ctx.agent_dir_str, ctx.project_trusted);
    let scope = settings_scope(&entry.item.scope);
    let outcome = manager
        .set_value(scope, key_path, value.clone(), &FingerprintExpectation::Any)
        .map_err(|error| format!("写入设置失败：{error}"))?;
    if !outcome.modified {
        return Ok(StepOutcome {
            outcome: "alreadyImported",
            reason: format!("目标设置 {key_path} 已存在且值相同，无需重复写入"),
            applied: None,
        });
    }
    Ok(step(
        "applied",
        format!("已写入设置 {key_path} 到 {}", entry.item.target),
        entry,
        AppliedOp::Setting {
            key_path: key_path.to_string(),
            value_digest: canonical_digest(value),
            created_file,
        },
    ))
}

fn apply_hook(
    entry: &Entry,
    import_id: &str,
    agent_dir: &str,
    pending: &mut PendingHooksFile,
    event: &str,
    matcher: Option<&str>,
    handler: &Value,
) -> Result<StepOutcome, String> {
    if let Some(existing) = pending
        .hooks
        .iter()
        .find(|hook| hook.item_id == entry.item.id)
    {
        if existing.digest == entry.payload_digest {
            return Ok(StepOutcome {
                outcome: "alreadyImported",
                reason: "已暂存待审核，无需重复暂存".to_string(),
                applied: None,
            });
        }
        return Err("已暂存不同版本的 hook，请先处理后再导入".to_string());
    }
    pending.hooks.push(PendingHook {
        import_id: import_id.to_string(),
        item_id: entry.item.id.clone(),
        tool: entry.item.tool.clone(),
        event: event.to_string(),
        matcher: matcher.map(str::to_string),
        handler: handler.clone(),
        enabled: false,
        digest: entry.payload_digest.clone(),
    });
    Ok(step(
        "staged",
        format!(
            "已暂存到 {} 等待审核，未自动启用",
            pending_hooks_path(agent_dir).to_string_lossy()
        ),
        entry,
        AppliedOp::Hook {
            digest: entry.payload_digest.clone(),
        },
    ))
}
