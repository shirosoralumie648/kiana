//! A private, single-writer outbox. Only opaque identifiers, aggregate
//! receipts and machine codes are durable here. No prompts or approvals.
use super::*;
use kiana_config::atomic_file::{AtomicWriteMode, write_atomic};
use kiana_core::file_lock::FileLock;
use std::{fs, io::ErrorKind};

use kiana_server::mesh_client::MAX_PENDING_TASKS as MAX_TASKS;
const INVALID: &str = "无法读取执行者状态。请检查本机 executor 目录。";

#[derive(Debug, thiserror::Error)]
#[error("无法读写执行者审批回执。")]
pub(super) struct ApprovalStoreError;

fn approval_filename(owner: &str) -> Result<String, ApprovalStoreError> {
    if owner.len() != 64 || !owner.bytes().all(|c| c.is_ascii_hexdigit()) {
        return Err(ApprovalStoreError);
    }
    Ok(format!("approval-receipts-v1-{owner}.json"))
}

pub(super) struct Files(PathBuf);

/// Separate versioned outbox: older executors continue to read state.json.
#[derive(Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct ApprovalOutbox {
    pub version: u32,
    pub owner: String,
    #[serde(default)]
    pub watermark: u64,
    pub receipts: Vec<ApprovalReceipt>,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Replay {
    New,
    Repeat,
    Conflict,
}

impl ApprovalOutbox {
    pub(super) fn replay(
        &self,
        task: &str,
        request: &str,
        id: &str,
        instance: &str,
        decision: kiana_protocol::mesh_sync::relay::work::WorkDecision,
    ) -> Replay {
        match self
            .receipts
            .iter()
            .find(|r| r.task_id == task && r.request_id == request)
        {
            None => Replay::New,
            Some(r)
                if r.decision_id == id && r.instance_id == instance && r.decision == decision =>
            {
                Replay::Repeat
            }
            Some(_) => Replay::Conflict,
        }
    }
    pub(super) fn prune_expired(&mut self, now: u64) -> bool {
        let before = self.receipts.len();
        let previous = self.watermark;
        self.watermark = self.watermark.max(now);
        self.receipts.retain(|r| r.expires_at > self.watermark);
        before != self.receipts.len() || previous != self.watermark
    }
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct ApprovalReceipt {
    pub task_id: String,
    pub request_id: String,
    pub decision_id: String,
    #[serde(default)]
    pub instance_id: String,
    pub outcome: kiana_protocol::mesh_sync::relay::work::WorkApprovalOutcome,
    pub decision: kiana_protocol::mesh_sync::relay::work::WorkDecision,
    pub expires_at: u64,
    pub acknowledged: bool,
}

#[derive(Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Journal {
    pub owner: String,
    pub online: bool,
    pub updated_at: u64,
    pub projects: Vec<String>,
    pub last_error: Option<String>,
    /// 执行者当前使用的模型 `provider/model`，跟随设备默认设置。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// `false` 表示未就绪、暂不接单；旧状态文件缺省视为已就绪。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ready: Option<bool>,
    /// 未就绪的固定原因类别，对应 `kiana_pm_core::reasons`。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    pub tasks: Vec<Entry>,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Entry {
    pub task_id: String,
    pub ticket_id: Option<String>,
    pub project: Option<String>,
    pub expires_at: u64,
    pub terminal: Option<Frame>,
    pub acknowledged: bool,
    #[serde(skip)]
    pub sent_at: u64,
}

impl Entry {
    pub fn waiting(&self) -> bool {
        self.terminal.is_some() && !self.acknowledged && self.expires_at > now_ms()
    }
    pub fn label(&self, active: bool) -> &'static str {
        match &self.terminal {
            None if !active => "needs_review",
            None => "running",
            Some(Frame::TaskResult {
                status: MeshTaskStatus::Completed,
                ..
            }) => "accepted",
            Some(Frame::TaskResult {
                status: MeshTaskStatus::Cancelled,
                ..
            }) => "cancelled",
            Some(_) if self.ticket_id.is_some() => "needs_review",
            Some(_) => "rejected",
        }
    }
}

impl Journal {
    pub fn find(&mut self, task: &str) -> Option<&mut Entry> {
        self.tasks.iter_mut().find(|entry| entry.task_id == task)
    }
    // Never evict outstanding deliveries, even when under load. Successful
    // offers remain consumed in the portfolio after this display history rolls.
    pub fn room(&mut self) -> bool {
        if self.tasks.len() < MAX_TASKS {
            return true;
        }
        if let Some(i) = self
            .tasks
            .iter()
            .position(|e| e.terminal.is_some() && !e.waiting())
        {
            self.tasks.remove(i);
            return true;
        }
        false
    }
}

impl Files {
    pub fn new(agent: &Path) -> Result<Self, String> {
        let dir = agent.join("executor");
        fs::create_dir_all(&dir).map_err(|_| INVALID)?;
        if !dir.symlink_metadata().is_ok_and(|m| m.is_dir()) {
            return Err(INVALID.into());
        }
        Ok(Self(dir))
    }

    pub fn lock(&self) -> Result<Option<FileLock>, String> {
        FileLock::try_acquire_exclusive(self.0.join("supervisor.lock")).map_err(|_| INVALID.into())
    }

    fn read(&self, name: &str) -> Result<Option<Vec<u8>>, String> {
        let path = self.0.join(name);
        match path.symlink_metadata() {
            Ok(m) if m.is_file() && m.len() < 4 * 1024 * 1024 => {
                fs::read(path).map(Some).map_err(|_| INVALID.into())
            }
            Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
            _ => Err(INVALID.into()),
        }
    }
    fn write(&self, name: &str, data: &[u8]) -> Result<(), String> {
        write_atomic(&self.0.join(name), data, AtomicWriteMode::Private)
            .map_err(|_| "执行者状态保存失败，已停止接单。".into())
    }
    pub fn load(&self) -> Result<Journal, String> {
        let Some(bytes) = self.read("state.json")? else {
            return Ok(Journal::default());
        };
        serde_json::from_slice(&bytes).map_err(|_| INVALID.into())
    }
    pub fn save(&self, state: &mut Journal) -> Result<(), String> {
        state.updated_at = now_ms();
        self.write(
            "state.json",
            kiana_json::stringify_native(&json!(state)).as_bytes(),
        )
    }
    pub(super) fn load_approvals(&self, owner: &str) -> Result<ApprovalOutbox, ApprovalStoreError> {
        let name = approval_filename(owner)?;
        let Some(bytes) = self.read(&name).map_err(|_| ApprovalStoreError)? else {
            return Ok(ApprovalOutbox {
                version: 1,
                owner: owner.into(),
                ..Default::default()
            });
        };
        let outbox: ApprovalOutbox =
            serde_json::from_slice(&bytes).map_err(|_| ApprovalStoreError)?;
        if outbox.version != 1 || outbox.owner != owner {
            return Err(ApprovalStoreError);
        }
        Ok(outbox)
    }
    pub(super) fn save_approvals(&self, outbox: &ApprovalOutbox) -> Result<(), ApprovalStoreError> {
        let name = approval_filename(&outbox.owner)?;
        self.write(
            &name,
            kiana_json::stringify_native(&json!(outbox)).as_bytes(),
        )
        .map_err(|_| ApprovalStoreError)
    }
    pub fn paused(&self) -> Result<bool, String> {
        match self.read("accept")?.as_deref() {
            None | Some(b"yes") => Ok(false),
            Some(b"no") => Ok(true),
            _ => Err(INVALID.into()),
        }
    }
    pub fn stopping(&self) -> Result<bool, String> {
        Ok(self.read("stop")?.as_deref() == Some(b"yes"))
    }
    pub fn begin(&self) -> Result<(), String> {
        self.write("stop", b"no")
    }

    pub fn control(&self, action: &str) -> Result<String, String> {
        match action {
            "pause" => {
                self.write("accept", b"no")?;
                Ok("已暂停接单，现有任务继续执行。".into())
            }
            "resume" => {
                self.write("accept", b"yes")?;
                Ok("已解除接单暂停。".into())
            }
            _ => {
                if self.lock()?.is_some() {
                    return Ok("执行者未启动。".into());
                }
                self.write("stop", b"yes")?;
                Ok("已请求停止本机执行者。".into())
            }
        }
    }

    pub fn status(&self, json_output: bool) -> Result<String, String> {
        let state = self.load()?;
        let active = self.lock()?.is_none();
        let online = active && state.online && now_ms().saturating_sub(state.updated_at) < 30_000;
        let paused = self.paused()?;
        let ready = state.ready.unwrap_or(true);
        let tasks: Vec<_> = state
            .tasks
            .iter()
            .rev()
            .map(|t| {
                json!({
                    "taskId":t.task_id,"ticketId":t.ticket_id,"project":t.project,
                    "state":t.label(active),"acknowledged":t.acknowledged,"pending":t.waiting()
                })
            })
            .collect();
        if json_output {
            return Ok(kiana_json::js_object::stringify(&json!({
                "online":online,"running":active,"paused":paused,"projects":state.projects,
                "updatedAt":state.updated_at,"lastError":state.last_error,"tasks":tasks,
                "model":state.model,"ready":ready,"reason":state.reason,
            })));
        }
        let mut lines = vec![
            format!(
                "设备执行者 · {} · {}",
                if online {
                    "在线"
                } else if active {
                    "连接中"
                } else {
                    "离线"
                },
                if !ready {
                    "未就绪"
                } else if paused {
                    "暂停接单"
                } else if online {
                    "接单中"
                } else {
                    "未接单"
                }
            ),
            match &state.model {
                Some(model) => format!("执行者使用 {model} 模型"),
                None => "执行者使用 未设置 的模型".into(),
            },
            format!("登记项目  {}", state.projects.join("、")),
        ];
        if !ready {
            let label = state
                .reason
                .as_deref()
                .and_then(kiana_pm_core::reasons::label)
                .unwrap_or("原因未知");
            lines.push(format!("就绪状态  未就绪：{label}"));
        }
        lines.push(format!(
            "最近错误  {}",
            state
                .last_error
                .as_deref()
                .map(
                    |error| match kiana_pm_core::reasons::not_ready_reason(error) {
                        Some(reason) => kiana_pm_core::reasons::not_ready_message(reason),
                        None => error.to_owned(),
                    }
                )
                .unwrap_or_else(|| "无".into())
        ));
        for entry in state.tasks.iter().rev().take(20) {
            lines.push(format!(
                "{}  {}  {}  {}{}",
                entry.project.as_deref().unwrap_or("—"),
                entry.ticket_id.as_deref().unwrap_or("—"),
                entry.task_id.escape_default(),
                entry.label(active),
                if entry.waiting() { " · 待补报" } else { "" }
            ));
        }
        Ok(lines.join("\n"))
    }
}
