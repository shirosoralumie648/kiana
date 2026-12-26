//! 保留副本的合并交接记录（sidecar）：跨进程重启后仍能恢复 baseline 与检查命令。
//!
//! 文件位置 `<state_dir>/changes/<id>.json`，版本字段 `version = 1`。写出统一走
//! `kiana-json`（先把类型序列化成 `Value`，再用 `kiana_json::stringify_pretty` 写盘），
//! 读取用 `kiana_json::parse_native` 解析回 `Value` 后反序列化。

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::super::WorkspaceBaseline;

pub(crate) const SIDECAR_VERSION: u32 = 1;
const MAX_SIDECAR_BYTES: u64 = 512 * 1024 * 1024;

#[derive(Debug, thiserror::Error)]
pub(crate) enum HandoffError {
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("{0}")]
    Message(String),
}

/// 一次隔离运行的交接记录。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HandoffSidecar {
    pub version: u32,
    pub id: String,
    pub state_dir: PathBuf,
    /// 子代理相对其起始快照改动的基线（用于结束后重新捕获最新 delta）。
    pub baseline: WorkspaceBaseline,
    /// 该次运行声明的验收标准（`tests_passed:<cmd>` 会作为合并后检查命令）。
    #[serde(default)]
    pub acceptance_criteria: Vec<String>,
    pub agent: String,
    #[serde(default)]
    pub task_description: String,
}

pub(crate) fn is_valid_id(id: &str) -> bool {
    !id.is_empty()
        && id != "."
        && id != ".."
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
}

pub(crate) fn sidecar_path(state_dir: &Path, id: &str) -> PathBuf {
    state_dir.join("changes").join(format!("{id}.json"))
}

pub(crate) fn save_handoff_sidecar(sidecar: &HandoffSidecar) -> Result<(), HandoffError> {
    if !is_valid_id(&sidecar.id) {
        return Err(HandoffError::Message(format!(
            "invalid isolation id `{}`",
            sidecar.id
        )));
    }
    let dir = sidecar.state_dir.join("changes");
    if let Ok(meta) = std::fs::symlink_metadata(&dir) {
        if meta.file_type().is_symlink() {
            return Err(HandoffError::Message(format!(
                "refusing symlinked sidecar directory {}",
                dir.display()
            )));
        }
    }
    std::fs::create_dir_all(&dir)?;
    let value = serde_json::to_value(sidecar)
        .map_err(|error| HandoffError::Message(format!("sidecar encode failed: {error}")))?;
    let text = kiana_json::stringify_pretty(&value, 2);
    let tmp = dir.join(format!(".{}.{}.tmp", sidecar.id, uuid::Uuid::new_v4()));
    std::fs::write(&tmp, text.as_bytes())?;
    match std::fs::rename(&tmp, sidecar_path(&sidecar.state_dir, &sidecar.id)) {
        Ok(()) => Ok(()),
        Err(error) => {
            let _ = std::fs::remove_file(&tmp);
            Err(error.into())
        }
    }
}

/// 保存本次运行的交接记录，同时保留同一副本最早的 baseline 和全部验收标准。
///
/// 会话恢复后再次结束时，新一轮 baseline 已经包含前一轮的改动；若直接用新 baseline
/// 覆盖旧记录，合入时会丢掉前一轮的改动。这里保留已有记录里的最早 baseline，并把
/// 新旧验收标准按出现顺序合并。
pub(crate) fn save_handoff_sidecar_preserving_baseline(
    sidecar: &HandoffSidecar,
) -> Result<(), HandoffError> {
    let mut merged = sidecar.clone();
    if let Some(existing) = load_handoff_sidecar(&sidecar.state_dir, &sidecar.id)? {
        if existing.baseline.root != sidecar.baseline.root {
            return Err(HandoffError::Message(format!(
                "existing sidecar baseline root {} does not match {}",
                existing.baseline.root.display(),
                sidecar.baseline.root.display()
            )));
        }
        merged.baseline = existing.baseline;
        let mut criteria = existing.acceptance_criteria;
        for criterion in &sidecar.acceptance_criteria {
            if !criteria.iter().any(|current| current == criterion) {
                criteria.push(criterion.clone());
            }
        }
        merged.acceptance_criteria = criteria;
    }
    save_handoff_sidecar(&merged)
}

pub(crate) fn load_handoff_sidecar(
    state_dir: &Path,
    id: &str,
) -> Result<Option<HandoffSidecar>, HandoffError> {
    if !is_valid_id(id) {
        return Err(HandoffError::Message(format!(
            "invalid isolation id `{id}`"
        )));
    }
    let path = sidecar_path(state_dir, id);
    let meta = match std::fs::symlink_metadata(&path) {
        Ok(meta) => meta,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    if meta.file_type().is_symlink() || !meta.is_file() || meta.len() > MAX_SIDECAR_BYTES {
        return Err(HandoffError::Message(format!(
            "unsafe sidecar file {}",
            path.display()
        )));
    }
    let text = std::fs::read_to_string(&path)?;
    let value = kiana_json::parse_native(&text).map_err(|error| {
        HandoffError::Message(format!("sidecar {} invalid: {error}", path.display()))
    })?;
    let sidecar: HandoffSidecar = serde_json::from_value(value).map_err(|error| {
        HandoffError::Message(format!("sidecar {} decode failed: {error}", path.display()))
    })?;
    if sidecar.version != SIDECAR_VERSION || sidecar.id != id {
        return Err(HandoffError::Message(format!(
            "unsupported sidecar version or id mismatch in {}",
            path.display()
        )));
    }
    Ok(Some(sidecar))
}

pub(crate) fn remove_handoff_sidecar(state_dir: &Path, id: &str) -> Result<(), HandoffError> {
    match std::fs::remove_file(sidecar_path(state_dir, id)) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error.into()),
    }
}

/// 从验收标准中提取确定性的 `tests_passed:<command>` 命令。
pub(crate) fn check_commands_from_criteria(criteria: &[String]) -> Vec<String> {
    let mut commands = Vec::new();
    for criterion in criteria {
        if let Some(command) = criterion.trim().strip_prefix("tests_passed:") {
            let command = command.trim();
            if !command.is_empty() && !commands.iter().any(|existing| existing == command) {
                commands.push(command.to_string());
            }
        }
    }
    commands
}
