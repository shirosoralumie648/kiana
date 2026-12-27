//! `kiana import` 共用的小工具：摘要、路径与文件读写。

use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};

use kiana_config::atomic_file::{AtomicWriteMode, write_atomic};
use serde_json::Value;

use crate::sha256_hex;

pub fn sha256_text(text: &str) -> String {
    sha256_hex(text.as_bytes())
}

pub fn sha256_bytes(bytes: &[u8]) -> String {
    sha256_hex(bytes)
}

pub fn short_hash(text: &str) -> String {
    sha256_text(text).chars().take(8).collect()
}

/// 对象键序无关的 JSON 摘要。
pub fn canonical_digest(value: &Value) -> String {
    let sorted = kiana_json::sort_js_keys(value);
    sha256_text(&kiana_json::stringify(&sorted))
}

pub fn value_digest(value: &Value) -> String {
    canonical_digest(value)
}

pub fn path_string(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

pub fn home_dir() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("USERPROFILE")
                .filter(|value| !value.is_empty())
                .map(PathBuf::from)
        })
}

pub fn appdata_dir() -> Option<PathBuf> {
    std::env::var_os("APPDATA")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
}

/// 解析 `--project`；相对路径按当前工作目录解析。
pub fn resolve_project(cwd: &str, raw: &str) -> Result<PathBuf, String> {
    let base = PathBuf::from(cwd);
    let joined = if Path::new(raw).is_absolute() {
        PathBuf::from(raw)
    } else {
        base.join(raw)
    };
    let meta = fs::metadata(&joined).map_err(|_| format!("项目目录不存在：{raw}"))?;
    if !meta.is_dir() {
        return Err(format!("项目路径不是目录：{raw}"));
    }
    Ok(fs::canonicalize(&joined).unwrap_or(joined))
}

pub fn is_symlink(path: &Path) -> bool {
    fs::symlink_metadata(path)
        .map(|meta| meta.file_type().is_symlink())
        .unwrap_or(false)
}

pub fn path_exists(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok()
}

pub fn read_text(path: &Path) -> io::Result<String> {
    let bytes = fs::read(path)?;
    String::from_utf8(bytes)
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "文件不是 UTF-8"))
}

pub fn write_text_atomic(path: &Path, text: &str, project: bool) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let mode = if project {
        AtomicWriteMode::ProjectShared
    } else {
        AtomicWriteMode::PreserveOrPrivate
    };
    write_atomic(path, text.as_bytes(), mode)
}

pub fn write_bytes_atomic(path: &Path, bytes: &[u8], project: bool) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let mode = if project {
        AtomicWriteMode::ProjectShared
    } else {
        AtomicWriteMode::PreserveOrPrivate
    };
    write_atomic(path, bytes, mode)
}

pub fn write_private_atomic(path: &Path, text: &str) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    write_atomic(path, text.as_bytes(), AtomicWriteMode::Private)
}

pub fn yaml_quote(value: &str) -> String {
    let mut out = String::with_capacity(value.len() + 2);
    out.push('"');
    for ch in value.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            other => out.push(other),
        }
    }
    out.push('"');
    out
}

/// `SettingsManager` 的对象成员路径转义：`\` 与 `.`。
pub fn escape_key_segment(segment: &str) -> String {
    let mut out = String::with_capacity(segment.len());
    for ch in segment.chars() {
        if ch == '\\' || ch == '.' {
            out.push('\\');
        }
        out.push(ch);
    }
    out
}

pub fn join_key_path(parts: &[&str]) -> String {
    parts
        .iter()
        .map(|part| escape_key_segment(part))
        .collect::<Vec<_>>()
        .join(".")
}

pub fn safe_relative(rel: &str) -> bool {
    if rel.is_empty() || rel.starts_with('/') || rel.starts_with('\\') {
        return false;
    }
    let path = Path::new(rel);
    path.components()
        .all(|component| matches!(component, Component::Normal(_)))
}

pub fn remove_empty_dirs(mut dir: &Path, stop: &Path) {
    loop {
        if dir == stop || !dir.starts_with(stop) {
            break;
        }
        match fs::remove_dir(dir) {
            Ok(()) => {}
            Err(_) => break,
        }
        match dir.parent() {
            Some(parent) => dir = parent,
            None => break,
        }
    }
}

pub fn truncate_reason(text: &str, limit: usize) -> String {
    if text.chars().count() <= limit {
        return text.to_string();
    }
    let mut out: String = text.chars().take(limit).collect();
    out.push('…');
    out
}

/// 解析 JSON，错误只保留行列，不回显原文。
pub fn parse_json_no_raw(text: &str) -> Result<Value, String> {
    match kiana_json::parse(text) {
        Ok(value) => Ok(value),
        Err(error) => {
            let (line, column) = error.position.unwrap_or((1, 1));
            Err(format!("JSON 解析失败（第 {line} 行第 {column} 列）"))
        }
    }
}
