//! 目标文件的只读检查与共享摘要辅助。

use std::fs;
use std::path::Path;

use kiana_config::settings::permissions::read_permissions_file;
use kiana_config::settings::{SettingsManager, SettingsManagerCreateOptions, SettingsScope};
use serde_json::{Map, Value};

use super::types::FilePayload;
use super::util::{
    canonical_digest, is_symlink, parse_json_no_raw, path_exists, read_text, sha256_bytes,
};

pub fn normalize_bool_flag(value: &Value) -> Option<bool> {
    match value {
        Value::Bool(flag) => Some(*flag),
        Value::String(text) => match text.trim().to_ascii_lowercase().as_str() {
            "disable" | "true" => Some(true),
            "false" => Some(false),
            _ => None,
        },
        _ => None,
    }
}

pub fn settings_scope(scope: &str) -> SettingsScope {
    if scope == "global" {
        SettingsScope::Global
    } else {
        SettingsScope::Project
    }
}

pub fn make_settings_manager(cwd: &str, agent_dir: &str, project_trusted: bool) -> SettingsManager {
    SettingsManager::create_with_options(
        cwd,
        agent_dir,
        SettingsManagerCreateOptions {
            project_trusted: Some(project_trusted),
        },
    )
}

/// 校验并读取目标设置文件；文件不存在或为空返回 `None`，结构异常返回中文原因。
pub fn read_settings_root(path: &Path) -> Result<Option<Value>, String> {
    if !path_exists(path) {
        return Ok(None);
    }
    if is_symlink(path) {
        return Err("目标设置文件是符号链接，不会覆盖".to_string());
    }
    let meta = fs::metadata(path).map_err(|_| "目标设置文件无法读取，不会覆盖".to_string())?;
    if !meta.is_file() {
        return Err("目标设置路径不是普通文件，不会覆盖".to_string());
    }
    let text = read_text(path).map_err(|_| "目标设置文件无法读取，不会覆盖".to_string())?;
    let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
    if text.trim().is_empty() {
        return Ok(None);
    }
    let root = parse_json_no_raw(text)
        .map_err(|error| format!("目标设置文件格式不正确，不会覆盖（{error}）"))?;
    if !root.is_object() {
        return Err("目标设置文件根必须是对象，不会覆盖".to_string());
    }
    Ok(Some(root))
}

/// 读取目标设置文件里的 `permissions` 对象；不存在返回 `None`。
pub fn read_permissions_map(path: &Path) -> Result<Option<Map<String, Value>>, String> {
    if !path_exists(path) {
        return Ok(None);
    }
    if is_symlink(path) {
        return Err("目标权限配置是符号链接，不会覆盖".to_string());
    }
    let meta = fs::metadata(path).map_err(|_| "目标权限配置无法读取，不会覆盖".to_string())?;
    if !meta.is_file() {
        return Err("目标权限配置路径不是普通文件，不会覆盖".to_string());
    }
    match read_permissions_file(path) {
        Ok(Some(Value::Object(map))) => Ok(Some(map)),
        Ok(None) => Ok(None),
        Ok(Some(_)) => Err("目标权限配置格式不正确，不会覆盖".to_string()),
        Err(_) => Err("目标权限配置无法读取或格式不正确，不会覆盖".to_string()),
    }
}

/// 读取目标 `mcp.json` 的 `mcpServers` 对象；文件不存在返回 `None`。
pub fn read_mcp_servers_map(path: &Path) -> Result<Option<Map<String, Value>>, String> {
    if !path_exists(path) {
        return Ok(None);
    }
    if is_symlink(path) {
        return Err("目标 MCP 配置文件是符号链接，不会覆盖".to_string());
    }
    let meta = fs::metadata(path).map_err(|_| "目标 MCP 配置文件无法读取，不会覆盖".to_string())?;
    if !meta.is_file() {
        return Err("目标 MCP 配置路径不是普通文件，不会覆盖".to_string());
    }
    let text = read_text(path).map_err(|_| "目标 MCP 配置文件无法读取，不会覆盖".to_string())?;
    let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
    if text.trim().is_empty() {
        return Err("目标 MCP 配置文件解析失败，不会覆盖".to_string());
    }
    let root = parse_json_no_raw(text)
        .map_err(|error| format!("目标 MCP 配置文件解析失败，不会覆盖（{error}）"))?;
    let Some(object) = root.as_object() else {
        return Err("目标 MCP 配置文件根必须是对象，不会覆盖".to_string());
    };
    match object.get("mcpServers") {
        None | Some(Value::Null) => Ok(Some(Map::new())),
        Some(Value::Object(servers)) => Ok(Some(servers.clone())),
        Some(_) => Err("目标 MCP 配置中的 mcpServers 必须是对象，不会覆盖".to_string()),
    }
}

/// 校验 MCP 配置并返回实际写入 JSON 的摘要（含别名归一化后的形态）。
pub fn mcp_write_digest(name: &str, config: &Value) -> Result<String, String> {
    let validated = kiana_core::mcp_servers::validate_mcp_server_config(name, config)?;
    let value =
        serde_json::to_value(&validated).map_err(|error| format!("MCP 配置无法序列化：{error}"))?;
    Ok(canonical_digest(&value))
}

pub fn expected_skill_files(files: &[FilePayload]) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = files
        .iter()
        .map(|file| (file.rel.clone(), sha256_bytes(&file.bytes)))
        .collect();
    out.sort();
    out
}

/// 递归收集目录中的普通文件，遇到符号链接或特殊文件返回错误。
pub fn collect_dir_files(root: &Path) -> Result<Vec<(String, String)>, String> {
    let mut out = Vec::new();
    collect_dir_files_inner(root, "", &mut out)?;
    out.sort();
    Ok(out)
}

fn collect_dir_files_inner(
    dir: &Path,
    prefix: &str,
    out: &mut Vec<(String, String)>,
) -> Result<(), String> {
    let reader = fs::read_dir(dir).map_err(|_| "目标技能目录无法读取，不会覆盖".to_string())?;
    for entry in reader {
        let entry = entry.map_err(|_| "目标技能目录无法读取，不会覆盖".to_string())?;
        let name = entry.file_name().to_string_lossy().into_owned();
        let rel = if prefix.is_empty() {
            name
        } else {
            format!("{prefix}/{name}")
        };
        let path = entry.path();
        let meta = fs::symlink_metadata(&path)
            .map_err(|_| "目标技能目录无法读取，不会覆盖".to_string())?;
        if meta.file_type().is_symlink() {
            return Err("目标技能目录包含符号链接，不会覆盖".to_string());
        }
        if meta.is_dir() {
            collect_dir_files_inner(&path, &rel, out)?;
        } else if meta.is_file() {
            let bytes =
                fs::read(&path).map_err(|_| "目标技能目录无法读取，不会覆盖".to_string())?;
            out.push((rel, sha256_bytes(&bytes)));
        } else {
            return Err("目标技能目录包含不支持的文件类型，不会覆盖".to_string());
        }
    }
    Ok(())
}

pub fn skill_dir_matches(target: &Path, files: &[FilePayload]) -> Result<bool, String> {
    let current = collect_dir_files(target)?;
    Ok(current == expected_skill_files(files))
}
