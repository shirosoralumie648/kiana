use std::path::{Component, Path, PathBuf};

use kiana_session_core::work_protocol::errors::ErrorCode;
use serde_json::Value;

use crate::commands::CommandName;

pub const CSP: &str = "default-src 'self'; script-src 'self'; style-src 'self'; img-src 'self' data: blob:; connect-src ipc: http://ipc.localhost https://ipc.localhost; object-src 'none'; base-uri 'none'; frame-ancestors 'none'";
pub const TAURI_CONFIG: &str = include_str!("../tauri.conf.json");

pub fn validate_csp(config: &str) -> Result<(), &'static str> {
    let config: Value = serde_json::from_str(config).map_err(|_| "invalid Tauri config")?;
    if config.pointer("/app/security/csp").and_then(Value::as_str) == Some(CSP) {
        Ok(())
    } else {
        Err("Tauri CSP differs from golden")
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum WindowRole {
    Main,
    Mini,
}

impl WindowRole {
    pub fn from_label(label: &str) -> Result<Self, ErrorCode> {
        match label {
            "main" => Ok(Self::Main),
            "mini" => Ok(Self::Mini),
            _ => Err(ErrorCode::CapabilityDenied),
        }
    }

    pub fn allows(self, command: CommandName) -> bool {
        self == Self::Main || command == CommandName::DetailRead
    }
}

pub fn allows_external_url(url: &str) -> bool {
    if url
        .chars()
        .any(|c| c.is_control() || c.is_whitespace() || c == '\\')
    {
        return false;
    }
    let Some(rest) = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))
    else {
        return false;
    };
    rest.split(['/', '?', '#'])
        .next()
        .is_some_and(|authority| !authority.is_empty())
}

pub fn jailed_evidence_path(workspace: &Path, relative: &Path) -> Result<PathBuf, ErrorCode> {
    if relative.as_os_str().is_empty()
        || relative
            .components()
            .any(|part| !matches!(part, Component::Normal(_) | Component::CurDir))
    {
        return Err(ErrorCode::InvalidParams);
    }
    let root = workspace.canonicalize().map_err(|_| ErrorCode::NotFound)?;
    let path = root
        .join(relative)
        .canonicalize()
        .map_err(|_| ErrorCode::NotFound)?;
    if !path.starts_with(&root) {
        return Err(ErrorCode::CapabilityDenied);
    }
    if !path.is_file() {
        return Err(ErrorCode::InvalidParams);
    }
    Ok(path)
}
