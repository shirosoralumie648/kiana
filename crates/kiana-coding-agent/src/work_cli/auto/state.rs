//! Durable state for one `kiana work auto` run. Everything lives in the
//! state directory and is written through `kiana-json`.

use super::*;
use kiana_config::atomic_file::{AtomicWriteMode, write_atomic};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

const STATE_FILE: &str = "state.json";
const GITIGNORE: &str = "*\n";

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub(super) struct AutoState {
    pub version: u32,
    pub alias: String,
    pub goal: String,
    pub project: String,
    pub state_dir: String,
    pub phase: String,
    pub created_at_ms: u64,
    pub updated_at_ms: u64,
    pub max_cost: f64,
    pub max_time_ms: u64,
    pub max_rework: u32,
    pub max_parallel: u32,
    pub limit_reached: bool,
    pub exit_code: Option<i32>,
    pub planning_done: bool,
    pub cost_usd: f64,
    pub elapsed_ms: u64,
    pub tickets: Vec<TicketState>,
    pub pending_take: Option<PendingTake>,
    pub assumptions: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(super) struct PendingTake {
    pub ticket: String,
    pub token: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub(super) struct TicketState {
    pub id: String,
    pub objective: String,
    pub acceptance: Vec<String>,
    pub after: Vec<String>,
    pub state: String,
    pub attempts: u32,
    pub reworks: u32,
    pub return_reasons: Vec<String>,
    pub failure_reason: String,
    pub rejected_commands: Vec<String>,
    pub not_done: Vec<String>,
    pub work_id: i64,
    pub run_id: String,
    pub log: String,
    pub elapsed_ms: u64,
    pub exhausted: bool,
}

pub(super) fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|value| value.as_millis() as u64)
        .unwrap_or_default()
}

pub(super) fn new(options: &args::Options) -> AutoState {
    let now = now_ms();
    AutoState {
        version: STATE_VERSION,
        alias: ALIAS.to_owned(),
        goal: options.goal.clone(),
        project: options.project.to_string_lossy().into_owned(),
        state_dir: options.state_dir.to_string_lossy().into_owned(),
        phase: "new".into(),
        created_at_ms: now,
        updated_at_ms: now,
        max_cost: options.max_cost,
        max_time_ms: options.max_time.as_millis() as u64,
        max_rework: options.max_rework,
        max_parallel: options.max_parallel,
        assumptions: assumptions(),
        ..AutoState::default()
    }
}

fn assumptions() -> Vec<String> {
    vec![
        "未声明的命令和写路径不会执行；被拒的记在「没做」里，其他单继续。".into(),
        "同一个项目一次只跑一张单：Work 账本同时只允许一个写入者，--max-parallel 只作上限记录。"
            .into(),
        "使用隔离的临时个人档案，不读取用户自己的记忆和已登记项目。".into(),
        "网络声明只生成域名类规则；shell 命令的网络请求要等 #340 的 network_grants 接入。".into(),
        "需要向用户提问时按最合理的理解继续，并把假设写进本报告。".into(),
    ]
}

pub(super) fn ensure_dir(dir: &Path) -> Result<(), String> {
    std::fs::create_dir_all(dir).map_err(|error| error.to_string())?;
    let ignore = dir.join(".gitignore");
    if !ignore.exists() {
        write_atomic(&ignore, GITIGNORE.as_bytes(), AtomicWriteMode::Private)
            .map_err(|error| error.to_string())?;
    }
    std::fs::create_dir_all(dir.join("logs")).map_err(|error| error.to_string())?;
    Ok(())
}

pub(super) fn load(dir: &Path) -> Result<Option<AutoState>, String> {
    let path = dir.join(STATE_FILE);
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(format!("{}: {error}", path.display())),
    };
    let value = kiana_json::parse(&text).map_err(|error| format!("{}: {error}", path.display()))?;
    let mut state: AutoState =
        serde_json::from_value(value).map_err(|error| format!("{}: {error}", path.display()))?;
    match state.version {
        // V1 recorded attempts before spawn, but did not identify an in-flight
        // launch. Its portfolio claims and PM Home writer lease still apply.
        1 => {
            state.pending_take = None;
        }
        STATE_VERSION => {}
        version => return Err(format!("unsupported state version {version}")),
    }
    Ok(Some(state))
}

pub(super) fn save(dir: &Path, state: &mut AutoState) -> Result<(), String> {
    state.updated_at_ms = now_ms();
    let value = serde_json::to_value(&*state).map_err(|error| error.to_string())?;
    let text = kiana_json::js_object::stringify_pretty(&value, 2);
    write_atomic(
        &dir.join(STATE_FILE),
        text.as_bytes(),
        AtomicWriteMode::Private,
    )
    .map_err(|error| error.to_string())
}

pub(super) fn check_same(state: &AutoState, options: &args::Options) -> Result<(), String> {
    if state.goal != options.goal
        || state.project != options.project.to_string_lossy()
        || state.max_rework != options.max_rework
        || state.max_parallel != options.max_parallel
    {
        return Err(
            "This state directory belongs to another goal, project, or limit setting. Use another --state-dir."
                .into(),
        );
    }
    Ok(())
}

pub(super) fn over_limit(state: &AutoState) -> bool {
    state.cost_usd >= state.max_cost || state.elapsed_ms >= state.max_time_ms
}

pub(super) fn scan_cost(sessions: &Path) -> f64 {
    let mut total = 0.0;
    let mut stack: Vec<PathBuf> = vec![sessions.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else if path.extension().is_some_and(|ext| ext == "jsonl") {
                let Some(text) = path.to_str() else { continue };
                let Ok(entries) = kiana_session_core::session_manager::load_entries_from_file(text)
                else {
                    continue;
                };
                let entries: Vec<_> = entries
                    .iter()
                    .filter_map(|entry| entry.as_entry().cloned())
                    .collect();
                total += kiana_session_core::cost_summary::CostSummary::from_entries(&entries)
                    .total_cost_usd;
            }
        }
    }
    total
}
