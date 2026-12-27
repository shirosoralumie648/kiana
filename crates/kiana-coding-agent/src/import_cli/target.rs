//! 应用前检查目标位置是否已存在相同内容或冲突。

use std::fs;
use std::path::Path;

use kiana_policy::PermissionMode;
use serde_json::Value;

use super::discover::DiscoverContext;
use super::target_io::{
    make_settings_manager, mcp_write_digest, normalize_bool_flag, read_mcp_servers_map,
    read_permissions_map, read_settings_root, settings_scope, skill_dir_matches,
};
use super::types::{Action, Entry, PendingHooksFile};
use super::util::{canonical_digest, is_symlink, path_exists, read_text, sha256_bytes};

#[derive(Clone, Debug)]
pub enum TargetState {
    Clear,
    AlreadySame(String),
    Conflict(String),
}

pub fn check_target(
    entry: &Entry,
    ctx: &DiscoverContext,
    pending: &PendingHooksFile,
) -> TargetState {
    match &entry.action {
        Action::None => TargetState::Clear,
        Action::AppendBlock { .. } => check_append_target(Path::new(&entry.item.target)),
        Action::CreateFile { content } => check_create_file(
            Path::new(&entry.item.target),
            content,
            &entry.payload_digest,
        ),
        Action::Skill { files } => check_skill(Path::new(&entry.item.target), files),
        Action::Mcp { name, config } => check_mcp(Path::new(&entry.item.target), name, config),
        Action::PermissionRule { bucket, rule } => {
            check_permission_array(Path::new(&entry.item.target), bucket, rule)
        }
        Action::PermissionDir { dir } => {
            check_permission_array(Path::new(&entry.item.target), "additionalDirectories", dir)
        }
        Action::PermissionMode { value } => {
            check_permission_mode(Path::new(&entry.item.target), value)
        }
        Action::PermissionKey { key, value } => {
            check_permission_key(Path::new(&entry.item.target), key, value)
        }
        Action::Setting { key_path, value } => check_setting(entry, ctx, key_path, value),
        Action::Hook { .. } => check_hook(entry, pending),
    }
}

fn check_append_target(target: &Path) -> TargetState {
    if is_symlink(target) {
        return TargetState::Conflict("目标指令文件是符号链接，不会覆盖".to_string());
    }
    if !path_exists(target) {
        return TargetState::Clear;
    }
    let meta = match fs::metadata(target) {
        Ok(meta) => meta,
        Err(_) => return TargetState::Conflict("目标指令文件无法读取，不会覆盖".to_string()),
    };
    if !meta.is_file() {
        return TargetState::Conflict("目标指令路径不是普通文件，不会覆盖".to_string());
    }
    match read_text(target) {
        Ok(_) => TargetState::Clear,
        Err(_) => TargetState::Conflict("目标指令文件无法读取，不会覆盖".to_string()),
    }
}

fn check_create_file(target: &Path, content: &str, payload_digest: &str) -> TargetState {
    if is_symlink(target) {
        return TargetState::Conflict("目标文件是符号链接，不会覆盖".to_string());
    }
    if !path_exists(target) {
        return TargetState::Clear;
    }
    let meta = match fs::metadata(target) {
        Ok(meta) => meta,
        Err(_) => return TargetState::Conflict("目标文件无法读取，不会覆盖".to_string()),
    };
    if !meta.is_file() {
        return TargetState::Conflict("目标路径不是普通文件，不会覆盖".to_string());
    }
    let bytes = match fs::read(target) {
        Ok(bytes) => bytes,
        Err(_) => return TargetState::Conflict("目标文件无法读取，不会覆盖".to_string()),
    };
    let expected = if payload_digest.is_empty() {
        super::util::sha256_text(content)
    } else {
        payload_digest.to_string()
    };
    if sha256_bytes(&bytes) == expected {
        TargetState::AlreadySame("目标文件已存在相同内容，无需重复写入".to_string())
    } else {
        TargetState::Conflict("目标文件已存在且内容不同，不会覆盖".to_string())
    }
}

fn check_skill(target: &Path, files: &[super::types::FilePayload]) -> TargetState {
    if is_symlink(target) {
        return TargetState::Conflict("目标技能目录是符号链接，不会覆盖".to_string());
    }
    if !path_exists(target) {
        return TargetState::Clear;
    }
    let meta = match fs::metadata(target) {
        Ok(meta) => meta,
        Err(_) => return TargetState::Conflict("目标技能目录无法读取，不会覆盖".to_string()),
    };
    if !meta.is_dir() {
        return TargetState::Conflict("目标技能路径不是目录，不会覆盖".to_string());
    }
    match skill_dir_matches(target, files) {
        Ok(true) => {
            TargetState::AlreadySame("目标技能目录已存在且内容相同，无需重复写入".to_string())
        }
        Ok(false) => TargetState::Conflict("目标技能目录已存在且内容不同，不会覆盖".to_string()),
        Err(reason) => TargetState::Conflict(reason),
    }
}

fn check_mcp(target: &Path, name: &str, config: &Value) -> TargetState {
    let servers = match read_mcp_servers_map(target) {
        Ok(Some(servers)) => servers,
        Ok(None) => return TargetState::Clear,
        Err(reason) => return TargetState::Conflict(reason),
    };
    let Some(current) = servers.get(name) else {
        return TargetState::Clear;
    };
    let digest = match mcp_write_digest(name, config) {
        Ok(digest) => digest,
        Err(error) => return TargetState::Conflict(format!("MCP 配置无法映射：{error}")),
    };
    if canonical_digest(current) == digest {
        TargetState::AlreadySame("目标已存在相同 MCP 服务器，无需重复写入".to_string())
    } else {
        TargetState::Conflict("目标已存在同名 MCP 服务器且配置不同，不会覆盖".to_string())
    }
}

fn check_permission_array(target: &Path, bucket: &str, value: &str) -> TargetState {
    let permissions = match read_permissions_map(target) {
        Ok(Some(permissions)) => permissions,
        Ok(None) => return TargetState::Clear,
        Err(reason) => return TargetState::Conflict(reason),
    };
    match permissions.get(bucket) {
        None | Some(Value::Null) => TargetState::Clear,
        Some(Value::Array(items)) => {
            if items.iter().any(|item| item.as_str() == Some(value)) {
                TargetState::AlreadySame("目标已存在相同权限规则，无需重复写入".to_string())
            } else {
                TargetState::Clear
            }
        }
        Some(_) => TargetState::Conflict(format!("目标 permissions.{bucket} 不是数组，不会覆盖")),
    }
}

fn check_permission_mode(target: &Path, value: &str) -> TargetState {
    let permissions = match read_permissions_map(target) {
        Ok(Some(permissions)) => permissions,
        Ok(None) => return TargetState::Clear,
        Err(reason) => return TargetState::Conflict(reason),
    };
    for key in ["mode", "defaultMode"] {
        if let Some(current) = permissions.get(key) {
            if current.is_null() {
                continue;
            }
            return compare_permission_mode(current, value);
        }
    }
    TargetState::Clear
}

fn compare_permission_mode(current: &Value, value: &str) -> TargetState {
    let Some(text) = current.as_str() else {
        return TargetState::Conflict("目标权限模式不是字符串，不会覆盖".to_string());
    };
    if text.trim().is_empty() {
        return TargetState::Clear;
    }
    let Some(expected) = PermissionMode::parse(value) else {
        return TargetState::Conflict("导入的权限模式无法识别".to_string());
    };
    let Some(parsed) = PermissionMode::parse(text) else {
        return TargetState::Conflict("目标权限模式无法识别，不会覆盖".to_string());
    };
    if parsed == expected {
        TargetState::AlreadySame("目标权限模式已存在且值相同，无需重复写入".to_string())
    } else {
        TargetState::Conflict("目标权限模式已存在且值不同，不会覆盖".to_string())
    }
}

fn check_permission_key(target: &Path, key: &str, value: &Value) -> TargetState {
    let permissions = match read_permissions_map(target) {
        Ok(Some(permissions)) => permissions,
        Ok(None) => return TargetState::Clear,
        Err(reason) => return TargetState::Conflict(reason),
    };
    let current = if key == "disableBypassPermissionsMode" {
        permissions
            .get(key)
            .or_else(|| permissions.get("disable_bypass_permissions_mode"))
    } else {
        permissions.get(key)
    };
    let Some(current) = current else {
        return TargetState::Clear;
    };
    if current.is_null() {
        return TargetState::Clear;
    }
    let Some(expected) = normalize_bool_flag(value) else {
        return TargetState::Conflict("导入的权限设置值无法识别".to_string());
    };
    let Some(parsed) = normalize_bool_flag(current) else {
        return TargetState::Conflict("目标权限设置值无法识别，不会覆盖".to_string());
    };
    if parsed == expected {
        TargetState::AlreadySame("目标权限设置已存在且值相同，无需重复写入".to_string())
    } else {
        TargetState::Conflict("目标权限设置已存在且值不同，不会覆盖".to_string())
    }
}

fn check_setting(
    entry: &Entry,
    ctx: &DiscoverContext,
    key_path: &str,
    value: &Value,
) -> TargetState {
    let target = Path::new(&entry.item.target);
    match read_settings_root(target) {
        Ok(Some(_)) => {}
        Ok(None) => return TargetState::Clear,
        Err(reason) => return TargetState::Conflict(reason),
    }
    let cwd = entry.project_cwd.as_deref().unwrap_or(&ctx.cwd_str);
    let manager = make_settings_manager(cwd, &ctx.agent_dir_str, ctx.project_trusted);
    let scope = settings_scope(&entry.item.scope);
    let info = manager.get_key_info(key_path, Some(scope));
    let Some(current) = info.value else {
        return TargetState::Clear;
    };
    if canonical_digest(&current) == canonical_digest(value) {
        TargetState::AlreadySame(format!("目标设置 {key_path} 已存在且值相同，无需重复写入"))
    } else {
        TargetState::Conflict(format!("目标设置 {key_path} 已存在且值不同，不会覆盖"))
    }
}

fn check_hook(entry: &Entry, pending: &PendingHooksFile) -> TargetState {
    let mut found = false;
    for hook in &pending.hooks {
        if hook.item_id != entry.item.id {
            continue;
        }
        found = true;
        if hook.digest == entry.payload_digest {
            return TargetState::AlreadySame("已暂存待审核，无需重复暂存".to_string());
        }
    }
    if found {
        TargetState::Conflict("已暂存不同版本的 hook，请先处理后再导入".to_string())
    } else {
        TargetState::Clear
    }
}
