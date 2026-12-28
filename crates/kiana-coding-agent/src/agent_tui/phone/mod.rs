//! `/phone`：把当前对话端到端加密地送到手机浏览器，再接回手机上的操作。

use super::*;
use crate::phone_remote::wire::PhoneCommand;
use crate::phone_remote::{pairing, qr, state};
use crate::terminal_ui::mouse::Input;
use crate::terminal_ui::style::{Hint, Peach, Strong, center};
use kiana_config::cloud::load_device_session;
use kiana_session::agent_session::PlanStepStatus;
use serde_json::Value;
use std::time::Duration;
use tokio::sync::mpsc::{Receiver, Sender};
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

const PAIR_TTL_S: u64 = 120;
const MAX_MESSAGES: usize = 40;
const MAX_MESSAGE_CHARS: usize = 2000;
const MAX_TOOLS: usize = 20;
const MAX_TOOL_CHARS: usize = 200;
const RECONNECT_MS: u64 = 500;
const RECONNECT_MAX_MS: u64 = 8000;

#[derive(Default, Clone, Copy, PartialEq, Eq)]
pub(super) enum Phase {
    #[default]
    Off,
    Pairing,
    Live,
    Ended,
}

impl Phase {
    fn active(self) -> bool {
        matches!(self, Self::Pairing | Self::Live)
    }
}

#[derive(Default)]
pub(super) struct Phone {
    phase: Phase,
    to: Option<Sender<ToBridge>>,
    from: Option<Receiver<BridgeEvent>>,
    task: Option<JoinHandle<Result<(), String>>>,
    cancel: CancellationToken,
    last_doc: Value,
    link: String,
    qr: Vec<String>,
    panel: bool,
    snapshot: u64,
    pair_id: String,
    expires_at: u64,
    connected_at: u64,
    last_activity: String,
}

impl Phone {
    fn connected(&self) -> bool {
        matches!(self.phase, Phase::Live)
    }

    pub(super) fn panel_open(&self) -> bool {
        self.panel
    }

    fn emit(&mut self, kind: &str, payload: String) -> bool {
        let Some(to) = &self.to else {
            return false;
        };
        to.try_send(ToBridge::Send {
            kind: kind.to_string(),
            payload,
        })
        .is_ok()
    }

    fn stop(&mut self) {
        if let Some(to) = &self.to {
            let _ = to.try_send(ToBridge::Stop);
        }
        self.cancel.cancel();
    }

    fn clear_local(&mut self) {
        self.to = None;
        self.from = None;
        self.phase = Phase::Off;
        self.panel = false;
        self.qr.clear();
        self.link.clear();
        self.last_doc = state::empty_doc();
        self.pair_id.clear();
        self.expires_at = 0;
        self.connected_at = 0;
        self.last_activity.clear();
    }

    /// bridge 任务已经没了（超时/异常）时，直接向云端再发一次撤销。
    async fn revoke_again(&mut self) -> Result<(), String> {
        if self.pair_id.is_empty() {
            return Ok(());
        }
        let device = load_device_session()
            .map_err(|error| error.to_string())?
            .ok_or("请先运行 kiana login --device-code。")?;
        match tokio::time::timeout(
            Duration::from_secs(3),
            pairing::revoke(&device, &self.pair_id),
        )
        .await
        {
            Ok(Ok(())) => Ok(()),
            Ok(Err(error)) => Err(format!("撤销手机连接失败：{error}")),
            Err(_) => Err("撤销手机连接超时。".into()),
        }
    }

    /// 断开手机：等 bridge 在服务器上撤销这次配对。没撤销成就保留状态，好让用户重试。
    pub(super) async fn shutdown(&mut self) -> Result<(), String> {
        self.stop();
        let outcome = match self.task.take() {
            None => self.revoke_again().await,
            Some(mut task) => match tokio::time::timeout(Duration::from_secs(3), &mut task).await {
                Ok(Ok(result)) => result,
                Ok(Err(error)) => Err(format!("手机连接任务出错：{error}")),
                Err(_) => {
                    task.abort();
                    self.revoke_again().await
                }
            },
        };
        if outcome.is_ok() {
            self.clear_local();
        } else {
            self.to = None;
            self.from = None;
            self.cancel = CancellationToken::new();
        }
        outcome
    }
}

impl Drop for Phone {
    fn drop(&mut self) {
        self.cancel.cancel();
        if let Some(task) = &self.task {
            task.abort();
        }
        // 正常退出走 shutdown() 的 3 秒等待；这里只是兜底，带超时避免任务无限挂着。
        if !self.pair_id.is_empty() {
            let pair_id = self.pair_id.clone();
            tokio::task::spawn_local(async move {
                let device = match load_device_session() {
                    Ok(Some(device)) => device,
                    Ok(None) => return,
                    Err(error) => {
                        kiana_core::tracing::warn!("phone revoke on drop failed: {error}");
                        return;
                    }
                };
                match tokio::time::timeout(
                    Duration::from_secs(3),
                    pairing::revoke(&device, &pair_id),
                )
                .await
                {
                    Ok(Ok(())) => {}
                    Ok(Err(error)) => {
                        kiana_core::tracing::warn!("phone revoke on drop failed: {error}");
                    }
                    Err(_) => {
                        kiana_core::tracing::warn!("phone revoke on drop timed out");
                    }
                }
            });
        }
    }
}

mod bridge;
use bridge::{BridgeEvent, ToBridge, spawn_bridge};

impl Ui {
    pub(super) fn phone_connected(&self) -> bool {
        self.phone.connected()
    }

    /// 还有要处理的手机状态：正在配对/连接，或留着没撤销成功的旧配对。
    pub(super) fn phone_active(&self) -> bool {
        self.phone.phase.active() || !self.phone.pair_id.is_empty()
    }

    pub(super) async fn finish_open(
        &mut self,
        rpc: &mut Rpc,
        screen: &mut Screen,
        benchmark: bool,
        idle: &mut Option<IdleCpuSampler>,
    ) -> Exit {
        super::wake::record_idle_window(idle, &self.session);
        self.finish_requests(rpc).await;
        if self.phone_active()
            && let Err(error) = self.phone.shutdown().await
        {
            self.notice = error;
        }
        self.finish_screen(screen, benchmark).await;
        self.exit.take().unwrap_or(Exit::Quit)
    }

    fn phone_error(&mut self, client_id: &str, message: &str) {
        self.phone.emit(
            "error",
            kiana_json::stringify_native(&json!({
                "type": "error",
                "client_id": client_id,
                "message": message,
            })),
        );
    }

    fn phone_snapshot(&mut self) -> bool {
        let doc = build_doc(self);
        self.phone.snapshot += 1;
        let id = format!("s{}", self.phone.snapshot);
        let mut sent = true;
        for part in state::snapshot_parts(&doc, &id) {
            sent &= self
                .phone
                .emit("snapshot", kiana_json::stringify_native(&part));
        }
        if sent {
            self.phone.last_doc = doc;
        }
        sent
    }

    pub(super) async fn poll_phone(&mut self, rpc: &mut Rpc) -> bool {
        let mut dirty = false;
        let mut events = Vec::new();
        if let Some(from) = self.phone.from.as_mut() {
            while let Ok(event) = from.try_recv() {
                events.push(event);
            }
        }
        for event in events {
            dirty = true;
            match event {
                BridgeEvent::Paired {
                    link,
                    pair_id,
                    expires_at,
                } => {
                    self.phone.link = link;
                    self.phone.pair_id = pair_id;
                    self.phone.expires_at = expires_at;
                    self.phone.qr = qr::render(&self.phone.link).unwrap_or_default();
                    self.phone.phase = Phase::Pairing;
                    self.notice = "用手机浏览器扫二维码，2 分钟内有效。".into();
                }
                BridgeEvent::Claimed => {
                    self.phone.phase = Phase::Live;
                    self.phone.connected_at = kiana_config::cloud::now_ms();
                    self.phone.last_activity = "刚连上".into();
                    self.notice = "手机已连接。".into();
                    self.phone_snapshot();
                }
                BridgeEvent::Resync => {
                    self.phone.last_activity = "手机重新同步".into();
                    self.phone_snapshot();
                }
                BridgeEvent::Command { client_id, command } => {
                    self.phone.last_activity = match &command {
                        PhoneCommand::Send(text) => {
                            let preview: String = text.chars().take(24).collect();
                            format!("手机发来：{preview}")
                        }
                        PhoneCommand::Stop => "手机点了停止".into(),
                        PhoneCommand::Approve { .. } => "手机处理了审批".into(),
                    };
                    match command {
                        PhoneCommand::Send(text) => {
                            if let Err(error) = self.send(rpc, &text).await {
                                self.notice = error.clone();
                                self.phone_error(&client_id, &error);
                            }
                        }
                        PhoneCommand::Stop => {
                            self.interrupt();
                            self.notice = "已在手机上停止。".into();
                        }
                        PhoneCommand::Approve {
                            approval_id,
                            choice,
                        } => {
                            if let Err(error) = self
                                .approvals
                                .decide_from_phone(&approval_id, &choice, &mut self.notice)
                                .await
                            {
                                self.notice = error.clone();
                                self.phone_error(&client_id, &error);
                            }
                        }
                    }
                }
                BridgeEvent::Closed(text) => {
                    self.phone.phase = Phase::Ended;
                    self.phone.to = None;
                    self.phone.from = None;
                    self.phone.task = None;
                    self.phone.qr.clear();
                    self.phone.link.clear();
                    self.phone.last_doc = state::empty_doc();
                    // 保留 pair_id：撤销可能还没成功，shutdown/revoke_again 还能重试。
                    self.phone.expires_at = 0;
                    self.phone.connected_at = 0;
                    self.phone.last_activity.clear();
                    self.notice = text;
                }
            }
        }
        if matches!(self.phone.phase, Phase::Live) {
            let doc = build_doc(self);
            if doc != self.phone.last_doc {
                if let Some(patch) = state::diff(&self.phone.last_doc, &doc) {
                    let text = kiana_json::stringify_native(&patch);
                    if text.len() > state::DELTA_MAX_BYTES {
                        self.phone_snapshot();
                    } else if self.phone.emit("delta", text) {
                        self.phone.last_doc = doc;
                    }
                    dirty = true;
                } else {
                    // 字段表之外的差异也要让手机看到，不能悄悄把 last_doc 换掉。
                    self.phone_snapshot();
                }
            }
        }
        dirty
    }

    pub(super) async fn phone_keys(&mut self, keys: &mut Vec<Input>) -> bool {
        if !self.phone.panel {
            return false;
        }
        let mut dirty = false;
        let mut rest = Vec::new();
        for input in keys.drain(..) {
            if let Input::Key(key) = &input {
                if matches_key(key, "escape") {
                    self.phone.panel = false;
                    dirty = true;
                    continue;
                }
                if matches_key(key, "enter")
                    && (self.phone.phase.active() || !self.phone.pair_id.is_empty())
                {
                    match self.phone.shutdown().await {
                        Ok(()) => self.notice = "已断开手机。".into(),
                        Err(error) => self.notice = error,
                    }
                    dirty = true;
                    continue;
                }
                if matches_key(key, "ctrl+c") || matches_key(key, "ctrl+d") {
                    rest.push(input);
                    continue;
                }
            }
        }
        *keys = rest;
        dirty
    }

    pub(super) async fn phone_command(&mut self, args: &str) -> Result<(), String> {
        let arg = args.trim();
        if arg == "disconnect" {
            match self.phone.shutdown().await {
                Ok(()) => self.notice = "已断开手机。".into(),
                Err(error) => self.notice = error,
            }
            return Ok(());
        }
        if !arg.is_empty() {
            return Err("用法：/phone 或 /phone disconnect".into());
        }
        if self.phone.phase.active() {
            self.phone.panel = true;
            return Ok(());
        }
        self.ensure_writable()?;
        if !self.phone.pair_id.is_empty() {
            self.phone.revoke_again().await?;
        }
        let device = load_device_session()
            .map_err(|error| error.to_string())?
            .ok_or("请先运行 kiana login --device-code。")?;
        self.phone.qr.clear();
        self.phone.link.clear();
        self.phone.last_doc = state::empty_doc();
        self.phone.pair_id.clear();
        self.phone.expires_at = 0;
        self.phone.connected_at = 0;
        self.phone.last_activity.clear();
        let (to_bridge, from_bridge, cancel, task) = spawn_bridge(device);
        self.phone.to = Some(to_bridge);
        self.phone.from = Some(from_bridge);
        self.phone.cancel = cancel;
        self.phone.task = Some(task);
        self.phone.phase = Phase::Pairing;
        self.phone.panel = true;
        self.notice = "正在生成一次性二维码…".into();
        Ok(())
    }

    pub(super) fn phone_frame(&mut self, theme: Theme, cols: usize, rows: usize) -> Option<String> {
        if !self.phone.panel {
            return None;
        }
        let width = cols.saturating_sub(1);
        let mut lines: Vec<String> = vec![String::new()];
        lines.push(center(&theme.ink(Strong, "在手机上继续"), width));
        lines.push(String::new());
        match self.phone.phase {
            Phase::Pairing => {
                if self.phone.link.is_empty() {
                    lines.push(center(&theme.ink(Hint, "正在生成一次性二维码…"), width));
                } else {
                    if self.phone.qr.is_empty() {
                        lines.push(center(
                            &theme.ink(Hint, "二维码画不出来，直接复制这个链接："),
                            width,
                        ));
                    } else {
                        for row in &self.phone.qr {
                            lines.push(center(row, width));
                        }
                        lines.push(String::new());
                        lines.push(center(
                            &theme.ink(Hint, "扫码或在手机上打开这个链接："),
                            width,
                        ));
                    }
                    lines.push(center(&theme.ink(Peach, &self.phone.link), width));
                    let left = self
                        .phone
                        .expires_at
                        .saturating_sub(kiana_config::cloud::now_ms())
                        / 1000;
                    lines.push(center(
                        &theme.ink(
                            Hint,
                            &format!(
                                "还剩 {left} 秒 · 只能扫一次 · 手机和电脑要登录同一个 Kiana 账号"
                            ),
                        ),
                        width,
                    ));
                }
            }
            Phase::Live => {
                lines.push(center(&theme.ink(Peach, "手机已连接"), width));
                lines.push(String::new());
                let minutes = (kiana_config::cloud::now_ms() / 1000)
                    .saturating_sub(self.phone.connected_at / 1000)
                    / 60;
                lines.push(center(
                    &theme.ink(Hint, &format!("设备：手机浏览器 · 已连接 {minutes} 分钟")),
                    width,
                ));
                if !self.phone.last_activity.is_empty() {
                    lines.push(center(
                        &theme.ink(Hint, &format!("最近活动：{}", self.phone.last_activity)),
                        width,
                    ));
                }
                lines.push(center(
                    &theme.ink(Hint, "手机上可以看对话、审批和停止。"),
                    width,
                ));
                lines.push(center(&theme.ink(Hint, "按 Enter 断开手机"), width));
            }
            Phase::Ended => {
                lines.push(center(&theme.ink(Hint, &self.notice), width));
            }
            Phase::Off => {}
        }
        lines.push(String::new());
        if self.phone.phase.active() {
            lines.push(center(&theme.ink(Hint, "Esc 关闭 · Enter 断开手机"), width));
        } else if !self.phone.pair_id.is_empty() {
            lines.push(center(&theme.ink(Hint, "Esc 关闭 · Enter 重试撤销"), width));
        } else {
            lines.push(center(&theme.ink(Hint, "Esc 关闭"), width));
        }
        Some(theme.frame(&lines, cols, rows, None))
    }
}

fn build_doc(ui: &Ui) -> Value {
    let title = ui
        .session
        .session_name()
        .filter(|name| !name.trim().is_empty())
        .unwrap_or_else(|| ui.folder());
    let state = if !ui.approvals.cards.is_empty() || !ui.dialogs.is_empty() {
        "waiting"
    } else if ui.busy() {
        "busy"
    } else {
        "idle"
    };
    let model = ui.session.display_model().map(|model| model.id);
    let permission = ui
        .session
        .permission_mode()
        .map(|mode| mode.ui_label().to_string());
    let messages: Vec<Value> = {
        let all: Vec<(&str, &str)> = ui.feed.conversation().collect();
        let start = all.len().saturating_sub(MAX_MESSAGES);
        all[start..]
            .iter()
            .map(|(who, text)| {
                let role = if *who == "你" { "user" } else { "assistant" };
                let text: String = text.chars().take(MAX_MESSAGE_CHARS).collect();
                json!({ "role": role, "text": text })
            })
            .collect()
    };
    let todos: Vec<Value> = ui
        .session
        .plan_state()
        .steps
        .iter()
        .map(|step| {
            json!({
                "text": step.step,
                "done": step.status == PlanStepStatus::Completed,
            })
        })
        .collect();
    let tools: Vec<Value> = {
        let all: Vec<&Value> = ui.feed.tool_items().collect();
        let start = all.len().saturating_sub(MAX_TOOLS);
        all[start..]
            .iter()
            .map(|item| {
                let title: String = super::feed::tool_title(item, ui.locale)
                    .chars()
                    .take(MAX_TOOL_CHARS)
                    .collect();
                let state = match item["status"].as_str().unwrap_or_default() {
                    "completed" => "完成",
                    "inProgress" => "进行中",
                    "failed" => "失败",
                    "declined" => "已拒绝",
                    _ => "",
                };
                json!({ "title": title, "state": state })
            })
            .collect()
    };
    let mut approvals: Vec<Value> = ui
        .approvals
        .cards
        .iter()
        .map(|card| {
            json!({
                "id": card.request_id,
                "tool": card.tool,
                "detail": card.summary,
                "allow_once": card.allow_once,
                "allow_ticket": card.allow_ticket,
                "expires_at": card.expires_at,
            })
        })
        .collect();
    for dialog in &ui.dialogs {
        approvals.push(json!({
            "id": dialog.id,
            "tool": "本地确认",
            "detail": "这项只能在电脑上确认。",
            "allow_once": false,
            "allow_ticket": false,
            "expires_at": 0,
            "local": true,
        }));
    }
    json!({
        "title": title,
        "state": state,
        "model": model,
        "permission": permission,
        "messages": messages,
        "todos": todos,
        "tools": tools,
        "approvals": approvals,
    })
}
