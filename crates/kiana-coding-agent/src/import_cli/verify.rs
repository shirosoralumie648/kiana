//! 校验已导入项在目标位置是否仍然完整。

use std::fs;
use std::path::Path;

use serde_json::Value;

use super::marker::find_block;
use super::target_io::{
    make_settings_manager, normalize_bool_flag, read_mcp_servers_map, read_permissions_map,
    read_settings_root, settings_scope,
};
use super::types::{AppliedItem, AppliedOp, PendingHooksFile};
use super::util::{
    canonical_digest, is_symlink, path_exists, path_string, read_text, sha256_bytes, sha256_text,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AppliedState {
    Intact,
    Deleted,
    Modified,
}

pub fn verify_applied(
    import_id: &str,
    applied: &AppliedItem,
    agent_dir: &str,
    pending: &PendingHooksFile,
) -> AppliedState {
    match &applied.op {
        AppliedOp::Instruction {
            marker_hash,
            block_digest,
            ..
        } => verify_instruction(import_id, &applied.target, marker_hash, block_digest),
        AppliedOp::File { digest, .. } => verify_file(&applied.target, digest),
        AppliedOp::Skill { files } => verify_skill(&applied.target, files),
        AppliedOp::Mcp {
            name,
            config_digest,
            ..
        } => verify_mcp(&applied.target, name, config_digest),
        AppliedOp::PermissionArray {
            bucket, value_hash, ..
        } => verify_permission_array(&applied.target, bucket, value_hash),
        AppliedOp::PermissionKey {
            key, value_digest, ..
        } => verify_permission_key(&applied.target, key, value_digest),
        AppliedOp::Setting {
            key_path,
            value_digest,
            ..
        } => verify_setting(applied, agent_dir, key_path, value_digest),
        AppliedOp::Hook { digest } => verify_hook(import_id, &applied.item_id, digest, pending),
    }
}

fn verify_instruction(
    import_id: &str,
    target: &str,
    marker_hash: &str,
    block_digest: &str,
) -> AppliedState {
    let target = Path::new(target);
    if !path_exists(target) {
        return AppliedState::Deleted;
    }
    let Ok(meta) = fs::metadata(target) else {
        return AppliedState::Modified;
    };
    if !meta.is_file() {
        return AppliedState::Modified;
    }
    let Ok(content) = read_text(target) else {
        return AppliedState::Modified;
    };
    let Some(range) = find_block(&content, import_id, marker_hash) else {
        return AppliedState::Deleted;
    };
    if range.body_digest == block_digest {
        AppliedState::Intact
    } else {
        AppliedState::Modified
    }
}

fn verify_file(target: &str, digest: &str) -> AppliedState {
    let target = Path::new(target);
    if !path_exists(target) {
        return AppliedState::Deleted;
    }
    let Ok(meta) = fs::metadata(target) else {
        return AppliedState::Modified;
    };
    if !meta.is_file() {
        return AppliedState::Modified;
    }
    match fs::read(target) {
        Ok(bytes) if sha256_bytes(&bytes) == digest => AppliedState::Intact,
        _ => AppliedState::Modified,
    }
}

fn verify_skill(target: &str, files: &[super::types::StoredFile]) -> AppliedState {
    let target = Path::new(target);
    if !path_exists(target) {
        return AppliedState::Deleted;
    }
    if is_symlink(target) {
        return AppliedState::Modified;
    }
    let Ok(meta) = fs::metadata(target) else {
        return AppliedState::Modified;
    };
    if !meta.is_dir() {
        return AppliedState::Modified;
    }
    let mut expected: Vec<(String, String)> = files
        .iter()
        .map(|file| (file.rel.clone(), file.sha256.clone()))
        .collect();
    expected.sort();
    let Ok(current) = super::target_io::collect_dir_files(target) else {
        return AppliedState::Modified;
    };
    if current == expected {
        AppliedState::Intact
    } else if current.is_empty() {
        AppliedState::Deleted
    } else {
        AppliedState::Modified
    }
}

fn verify_mcp(target: &str, name: &str, config_digest: &str) -> AppliedState {
    let target = Path::new(target);
    if !path_exists(target) {
        return AppliedState::Deleted;
    }
    let servers = match read_mcp_servers_map(target) {
        Ok(Some(servers)) => servers,
        Ok(None) => return AppliedState::Deleted,
        Err(_) => return AppliedState::Modified,
    };
    let Some(current) = servers.get(name) else {
        return AppliedState::Deleted;
    };
    if canonical_digest(current) == config_digest {
        AppliedState::Intact
    } else {
        AppliedState::Modified
    }
}

fn verify_permission_array(target: &str, bucket: &str, value_hash: &str) -> AppliedState {
    let target = Path::new(target);
    if !path_exists(target) {
        return AppliedState::Deleted;
    }
    let permissions = match read_permissions_map(target) {
        Ok(Some(permissions)) => permissions,
        Ok(None) => return AppliedState::Deleted,
        Err(_) => return AppliedState::Modified,
    };
    match permissions.get(bucket) {
        None | Some(Value::Null) => AppliedState::Deleted,
        Some(Value::Array(items)) => {
            if items.iter().any(|item| {
                item.as_str()
                    .is_some_and(|text| sha256_text(text) == value_hash)
            }) {
                AppliedState::Intact
            } else {
                AppliedState::Deleted
            }
        }
        Some(_) => AppliedState::Modified,
    }
}

fn verify_permission_key(target: &str, key: &str, value_digest: &str) -> AppliedState {
    let target = Path::new(target);
    if !path_exists(target) {
        return AppliedState::Deleted;
    }
    let permissions = match read_permissions_map(target) {
        Ok(Some(permissions)) => permissions,
        Ok(None) => return AppliedState::Deleted,
        Err(_) => return AppliedState::Modified,
    };
    let current = if key == "disableBypassPermissionsMode" {
        permissions
            .get(key)
            .or_else(|| permissions.get("disable_bypass_permissions_mode"))
    } else {
        permissions.get(key)
    };
    let Some(current) = current else {
        return AppliedState::Deleted;
    };
    if current.is_null() {
        return AppliedState::Deleted;
    }
    if key == "disableBypassPermissionsMode" {
        let Some(flag) = normalize_bool_flag(current) else {
            return AppliedState::Modified;
        };
        if canonical_digest(&Value::Bool(flag)) == value_digest {
            AppliedState::Intact
        } else {
            AppliedState::Modified
        }
    } else if canonical_digest(current) == value_digest {
        AppliedState::Intact
    } else {
        AppliedState::Modified
    }
}

fn verify_setting(
    applied: &AppliedItem,
    agent_dir: &str,
    key_path: &str,
    value_digest: &str,
) -> AppliedState {
    let target = Path::new(&applied.target);
    if !path_exists(target) {
        return AppliedState::Deleted;
    }
    match read_settings_root(target) {
        Ok(Some(_)) => {}
        Ok(None) => return AppliedState::Deleted,
        Err(_) => return AppliedState::Modified,
    }
    let cwd = setting_cwd(applied, agent_dir);
    let manager = make_settings_manager(&cwd, agent_dir, true);
    let info = manager.get_key_info(key_path, Some(settings_scope(&applied.scope)));
    let Some(current) = info.value else {
        return AppliedState::Deleted;
    };
    if canonical_digest(&current) == value_digest {
        AppliedState::Intact
    } else {
        AppliedState::Modified
    }
}

fn setting_cwd(applied: &AppliedItem, agent_dir: &str) -> String {
    if let Some(cwd) = &applied.cwd {
        return cwd.clone();
    }
    if applied.scope == "project" {
        if let Some(cwd) = Path::new(&applied.target).parent().and_then(Path::parent) {
            return path_string(cwd);
        }
    }
    agent_dir.to_string()
}

fn verify_hook(
    import_id: &str,
    item_id: &str,
    digest: &str,
    pending: &PendingHooksFile,
) -> AppliedState {
    let mut found_item = false;
    for hook in &pending.hooks {
        if hook.import_id != import_id || hook.item_id != item_id {
            continue;
        }
        found_item = true;
        if hook.digest == digest {
            return AppliedState::Intact;
        }
    }
    if found_item {
        AppliedState::Modified
    } else {
        AppliedState::Deleted
    }
}
