//! 撤销导入批次：校验摘要、反向操作并更新 `state.json`。

use std::fs;
use std::path::{Path, PathBuf};

use kiana_config::settings::permissions::update_permissions_file;
use kiana_config::settings::{FingerprintExpectation, SettingsValueError};
use kiana_extensions::builtins::mcp::config::remove_mcp_server_config;
use serde_json::Value;

use super::marker::remove_block;
use super::state::{pending_hooks_path, save_pending_hooks, save_state};
use super::target_io::{make_settings_manager, read_settings_root, settings_scope};
use super::types::{
    AppliedItem, AppliedOp, Batch, PendingHooksFile, ResultRow, StateFile, UndoOutput,
};
use super::util::{
    path_exists, read_text, remove_empty_dirs, safe_relative, sha256_text, write_text_atomic,
};
use super::verify::{AppliedState, verify_applied};

enum ItemUndo {
    Undone(String),
    Skipped(String),
    Failed(String),
}

pub fn undo_batches(
    state: &mut StateFile,
    pending: &mut PendingHooksFile,
    agent_dir: &str,
    all: bool,
) -> Result<(UndoOutput, bool), String> {
    if state.batches.is_empty() {
        return Err("没有可撤销的导入".to_string());
    }
    let batches = std::mem::take(&mut state.batches);
    let total = batches.len();
    let start = if all { 0 } else { total - 1 };
    let mut remaining_by_index: Vec<Option<Vec<AppliedItem>>> = vec![None; total];
    let mut undone = Vec::new();
    let mut results = Vec::new();
    let mut had_problem = false;
    let mut pending_changed = false;
    for index in (start..total).rev() {
        let batch = &batches[index];
        let mut remaining = Vec::new();
        for applied in batch.items.iter().rev() {
            match undo_item(
                &batch.import_id,
                applied,
                agent_dir,
                pending,
                &mut pending_changed,
            ) {
                ItemUndo::Undone(reason) => results.push(row(&applied.item_id, "undone", &reason)),
                ItemUndo::Skipped(reason) => {
                    had_problem = true;
                    results.push(row(&applied.item_id, "skipped", &reason));
                    remaining.push(applied.clone());
                }
                ItemUndo::Failed(reason) => {
                    had_problem = true;
                    results.push(row(&applied.item_id, "failed", &reason));
                    remaining.push(applied.clone());
                }
            }
        }
        remaining.reverse();
        if remaining.is_empty() {
            undone.push(batch.import_id.clone());
        } else {
            remaining_by_index[index] = Some(remaining);
        }
    }
    if pending_changed {
        let path = pending_hooks_path(agent_dir);
        if pending.hooks.is_empty() {
            if path_exists(&path) {
                fs::remove_file(&path)
                    .map_err(|error| format!("删除待确认 hooks 文件失败：{error}"))?;
            }
        } else {
            save_pending_hooks(agent_dir, pending)?;
        }
    }
    let mut kept: Vec<Batch> = batches[..start].to_vec();
    for (index, remaining) in remaining_by_index.into_iter().enumerate().skip(start) {
        if let Some(items) = remaining {
            kept.push(Batch {
                import_id: batches[index].import_id.clone(),
                created_at: batches[index].created_at.clone(),
                items,
            });
        }
    }
    state.batches = kept;
    save_state(agent_dir, state)?;
    Ok((UndoOutput { undone, results }, had_problem))
}

fn row(id: &str, outcome: &str, reason: &str) -> ResultRow {
    ResultRow {
        id: id.to_string(),
        outcome: outcome.to_string(),
        reason: reason.to_string(),
    }
}

fn undo_item(
    import_id: &str,
    applied: &AppliedItem,
    agent_dir: &str,
    pending: &mut PendingHooksFile,
    pending_changed: &mut bool,
) -> ItemUndo {
    match verify_applied(import_id, applied, agent_dir, pending) {
        AppliedState::Intact => {}
        AppliedState::Deleted => {
            return ItemUndo::Skipped("目标已不存在或已被外部修改，跳过撤销".to_string());
        }
        AppliedState::Modified => {
            return ItemUndo::Skipped("目标已被外部修改，跳过撤销".to_string());
        }
    }
    match undo_op(import_id, applied, agent_dir, pending) {
        Ok(None) => {
            if matches!(applied.op, AppliedOp::Hook { .. }) {
                *pending_changed = true;
            }
            ItemUndo::Undone("已撤销".to_string())
        }
        Ok(Some(reason)) => ItemUndo::Skipped(reason),
        Err(reason) => ItemUndo::Failed(reason),
    }
}

fn undo_op(
    import_id: &str,
    applied: &AppliedItem,
    agent_dir: &str,
    pending: &mut PendingHooksFile,
) -> Result<Option<String>, String> {
    let stop = target_stop(applied, agent_dir);
    match &applied.op {
        AppliedOp::Instruction {
            marker_hash,
            sep,
            created_file,
            ..
        } => undo_instruction(import_id, applied, marker_hash, sep, *created_file),
        AppliedOp::File { created_file, .. } => undo_file(applied, *created_file, &stop),
        AppliedOp::Skill { files } => undo_skill(applied, files),
        AppliedOp::Mcp {
            name, created_file, ..
        } => undo_mcp(applied, name, *created_file, &stop),
        AppliedOp::PermissionArray {
            bucket,
            value_hash,
            created_bucket,
            created_file,
        } => undo_permission_array(
            applied,
            bucket,
            value_hash,
            *created_bucket,
            *created_file,
            &stop,
        ),
        AppliedOp::PermissionKey {
            key, created_file, ..
        } => undo_permission_key(applied, key, *created_file, &stop),
        AppliedOp::Setting {
            key_path,
            created_file,
            ..
        } => undo_setting(applied, agent_dir, key_path, *created_file, &stop),
        AppliedOp::Hook { digest } => undo_hook(import_id, applied, digest, pending),
    }
}

fn target_stop(applied: &AppliedItem, agent_dir: &str) -> PathBuf {
    if applied.scope == "project" {
        if let Some(cwd) = &applied.cwd {
            return PathBuf::from(cwd);
        }
        if let Some(cwd) = Path::new(&applied.target).parent().and_then(Path::parent) {
            return cwd.to_path_buf();
        }
    }
    PathBuf::from(agent_dir)
}

fn undo_instruction(
    import_id: &str,
    applied: &AppliedItem,
    marker_hash: &str,
    sep: &str,
    created_file: bool,
) -> Result<Option<String>, String> {
    let target = Path::new(&applied.target);
    let content = read_text(target).map_err(|error| format!("读取目标指令文件失败：{error}"))?;
    let Some(updated) = remove_block(&content, import_id, marker_hash, sep) else {
        return Ok(Some("未找到导入标记块，跳过撤销".to_string()));
    };
    if created_file && updated.trim().is_empty() {
        fs::remove_file(target).map_err(|error| format!("删除目标指令文件失败：{error}"))?;
    } else {
        write_text_atomic(target, &updated, false)
            .map_err(|error| format!("写回目标指令文件失败：{error}"))?;
    }
    Ok(None)
}

fn undo_file(
    applied: &AppliedItem,
    created_file: bool,
    stop: &Path,
) -> Result<Option<String>, String> {
    if !created_file {
        return Ok(Some("目标文件不是由导入创建，跳过撤销".to_string()));
    }
    let target = Path::new(&applied.target);
    fs::remove_file(target).map_err(|error| format!("删除目标文件失败：{error}"))?;
    if let Some(parent) = target.parent() {
        remove_empty_dirs(parent, stop);
    }
    Ok(None)
}

fn undo_skill(
    applied: &AppliedItem,
    files: &[super::types::StoredFile],
) -> Result<Option<String>, String> {
    let target = Path::new(&applied.target);
    let stop = target.parent().map(Path::to_path_buf);
    for file in files {
        if !safe_relative(&file.rel) {
            return Ok(Some("记录的技能文件路径不安全，跳过撤销".to_string()));
        }
    }
    for file in files {
        let path = target.join(&file.rel);
        fs::remove_file(&path).map_err(|error| format!("删除技能文件失败：{error}"))?;
    }
    if let Some(stop) = stop.as_deref() {
        for file in files {
            let path = target.join(&file.rel);
            if let Some(parent) = path.parent() {
                remove_empty_dirs(parent, stop);
            }
        }
        remove_empty_dirs(target, stop);
    }
    Ok(None)
}

fn undo_mcp(
    applied: &AppliedItem,
    name: &str,
    created_file: bool,
    stop: &Path,
) -> Result<Option<String>, String> {
    let target = Path::new(&applied.target);
    let removed = remove_mcp_server_config(target, name)
        .map_err(|error| format!("移除 MCP 服务器失败：{error}"))?;
    if !removed {
        return Ok(Some("目标 MCP 服务器不存在，跳过撤销".to_string()));
    }
    if created_file && mcp_file_is_empty(target)? {
        fs::remove_file(target).map_err(|error| format!("删除目标 MCP 配置文件失败：{error}"))?;
        if let Some(parent) = target.parent() {
            remove_empty_dirs(parent, stop);
        }
    }
    Ok(None)
}

fn mcp_file_is_empty(target: &Path) -> Result<bool, String> {
    let root = read_settings_root(target)?;
    Ok(match root {
        None => true,
        Some(Value::Object(map)) => {
            map.is_empty()
                || (map.len() == 1
                    && map.get("mcpServers").is_some_and(|value| {
                        value.as_object().is_some_and(|servers| servers.is_empty())
                    }))
        }
        Some(_) => false,
    })
}

fn undo_permission_array(
    applied: &AppliedItem,
    bucket: &str,
    value_hash: &str,
    created_bucket: bool,
    created_file: bool,
    stop: &Path,
) -> Result<Option<String>, String> {
    let target = Path::new(&applied.target);
    let changed = update_permissions_file(target, |permissions| {
        let map = permissions
            .as_object_mut()
            .ok_or_else(|| SettingsValueError::new("目标权限配置格式不正确"))?;
        let mut empty_after = false;
        {
            let Some(Value::Array(array)) = map.get_mut(bucket) else {
                return Ok(false);
            };
            let Some(position) = array.iter().position(|item| {
                item.as_str()
                    .is_some_and(|text| sha256_text(text) == value_hash)
            }) else {
                return Ok(false);
            };
            array.remove(position);
            empty_after = array.is_empty();
        }
        if created_bucket && empty_after {
            map.remove(bucket);
        }
        Ok(true)
    })
    .map_err(|error| format!("更新权限配置失败：{error}"))?;
    if !changed {
        return Ok(Some("目标权限规则已不存在，跳过撤销".to_string()));
    }
    cleanup_permissions_file(target, created_file, stop)?;
    Ok(None)
}

fn undo_permission_key(
    applied: &AppliedItem,
    key: &str,
    created_file: bool,
    stop: &Path,
) -> Result<Option<String>, String> {
    let target = Path::new(&applied.target);
    let changed = update_permissions_file(target, |permissions| {
        let map = permissions
            .as_object_mut()
            .ok_or_else(|| SettingsValueError::new("目标权限配置格式不正确"))?;
        if map.remove(key).is_some() {
            return Ok(true);
        }
        if key == "disableBypassPermissionsMode"
            && map.remove("disable_bypass_permissions_mode").is_some()
        {
            return Ok(true);
        }
        Ok(false)
    })
    .map_err(|error| format!("更新权限配置失败：{error}"))?;
    if !changed {
        return Ok(Some("目标权限设置已不存在，跳过撤销".to_string()));
    }
    cleanup_permissions_file(target, created_file, stop)?;
    Ok(None)
}

fn cleanup_permissions_file(target: &Path, created_file: bool, stop: &Path) -> Result<(), String> {
    if !created_file {
        return Ok(());
    }
    let root = read_settings_root(target)?;
    let remove = match root {
        None => true,
        Some(Value::Object(map)) => {
            map.is_empty()
                || (map.len() == 1
                    && map.get("permissions").is_some_and(|value| match value {
                        Value::Object(permissions) => permissions.is_empty(),
                        Value::Null => true,
                        _ => false,
                    }))
        }
        Some(_) => false,
    };
    if remove {
        fs::remove_file(target).map_err(|error| format!("删除目标权限配置文件失败：{error}"))?;
        if let Some(parent) = target.parent() {
            remove_empty_dirs(parent, stop);
        }
    }
    Ok(())
}

fn undo_setting(
    applied: &AppliedItem,
    agent_dir: &str,
    key_path: &str,
    created_file: bool,
    stop: &Path,
) -> Result<Option<String>, String> {
    let target = Path::new(&applied.target);
    let cwd = setting_cwd(applied, agent_dir);
    let manager = make_settings_manager(&cwd, agent_dir, true);
    let scope = settings_scope(&applied.scope);
    let outcome = manager
        .unset_value(scope, key_path, &FingerprintExpectation::Any)
        .map_err(|error| format!("移除设置失败：{error}"))?;
    if !outcome.modified {
        return Ok(Some("目标设置已不存在，跳过撤销".to_string()));
    }
    if created_file {
        cleanup_settings_file(target, stop)?;
    }
    Ok(None)
}

fn setting_cwd(applied: &AppliedItem, agent_dir: &str) -> String {
    if let Some(cwd) = &applied.cwd {
        return cwd.clone();
    }
    if applied.scope == "project" {
        if let Some(cwd) = Path::new(&applied.target).parent().and_then(Path::parent) {
            return cwd.to_string_lossy().into_owned();
        }
    }
    agent_dir.to_string()
}

fn is_empty_settings_container(value: &Value) -> bool {
    match value {
        Value::Object(map) => map.values().all(is_empty_settings_container),
        _ => false,
    }
}

fn cleanup_settings_file(target: &Path, stop: &Path) -> Result<(), String> {
    let root = read_settings_root(target)?;
    let remove = match root {
        None => true,
        Some(Value::Object(map)) => map.iter().all(|(key, value)| {
            key.as_str() == "settingsVersion" || is_empty_settings_container(value)
        }),
        Some(_) => false,
    };
    if remove {
        fs::remove_file(target).map_err(|error| format!("删除目标设置文件失败：{error}"))?;
        if let Some(parent) = target.parent() {
            remove_empty_dirs(parent, stop);
        }
    }
    Ok(())
}

fn undo_hook(
    import_id: &str,
    applied: &AppliedItem,
    digest: &str,
    pending: &mut PendingHooksFile,
) -> Result<Option<String>, String> {
    let before = pending.hooks.len();
    pending.hooks.retain(|hook| {
        !(hook.import_id == import_id && hook.item_id == applied.item_id && hook.digest == digest)
    });
    if pending.hooks.len() == before {
        return Ok(Some("待确认 hooks 中不存在该条目，跳过撤销".to_string()));
    }
    Ok(None)
}
