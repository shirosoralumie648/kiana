//! `<agentDir>/import/state.json` 与 `pending-hooks.json` 的读写。
//!
//! 状态只记录路径、名称、摘要、标记和是否新建；不保存密钥值、原始配置或文件备份。

use std::path::{Path, PathBuf};

use serde::Serialize;
use serde::de::DeserializeOwned;

use super::types::{PendingHooksFile, StateFile};
use super::util::{parse_json_no_raw, read_text, write_private_atomic};

pub fn import_dir(agent_dir: &str) -> PathBuf {
    Path::new(agent_dir).join("import")
}

pub fn state_path(agent_dir: &str) -> PathBuf {
    import_dir(agent_dir).join("state.json")
}

pub fn pending_hooks_path(agent_dir: &str) -> PathBuf {
    import_dir(agent_dir).join("pending-hooks.json")
}

pub fn load_state(agent_dir: &str) -> Result<StateFile, String> {
    load_json(&state_path(agent_dir), "导入状态文件")
}

pub fn save_state(agent_dir: &str, state: &StateFile) -> Result<(), String> {
    save_json(&state_path(agent_dir), state, "导入状态文件")
}

pub fn load_pending_hooks(agent_dir: &str) -> Result<PendingHooksFile, String> {
    load_json(&pending_hooks_path(agent_dir), "待确认 hooks 文件")
}

pub fn save_pending_hooks(agent_dir: &str, pending: &PendingHooksFile) -> Result<(), String> {
    save_json(&pending_hooks_path(agent_dir), pending, "待确认 hooks 文件")
}

fn load_json<T: DeserializeOwned + Default>(path: &Path, label: &str) -> Result<T, String> {
    if !path.exists() {
        return Ok(T::default());
    }
    let text = read_text(path).map_err(|error| format!("读取{label}失败：{error}"))?;
    let value = parse_json_no_raw(&text).map_err(|error| format!("{label}{error}"))?;
    serde_json::from_value(value).map_err(|_| format!("{label}格式不正确"))
}

fn save_json<T: Serialize>(path: &Path, value: &T, label: &str) -> Result<(), String> {
    let json_value = serde_json::to_value(value).map_err(|_| format!("无法序列化{label}"))?;
    let mut text = kiana_json::stringify_pretty(&json_value, 2);
    text.push('\n');
    write_private_atomic(path, &text).map_err(|error| format!("写入{label}失败：{error}"))
}
