//! 把项目回执和 Work 结果整理成交接卡：先说结论，再列改动、验证、风险、
//! 下一步和助手原话。UUID、run 编号、修订和原始记录只放进默认收起的“技术细节”。
mod details;
mod text;
use super::*;
use details::state;
use kiana_session::personal_home::portfolio;
use kiana_session::provenance::FileChangeKind;
use kiana_session::subagent::{WorkId, WorkResult, WorkTerminal};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Default)]
pub(super) struct Extra {
    pub(super) files: Vec<ChangedFile>,
    pub(super) files_known: bool,
    pub(super) files_error: bool,
    pub(super) assistant: Option<String>,
    pub(super) steps: Vec<Step>,
    pub(super) terminal: Option<Terminal>,
}

#[derive(Clone)]
pub(super) struct ChangedFile {
    pub(super) path: String,
    pub(super) old_path: Option<String>,
    pub(super) added: u32,
    pub(super) removed: u32,
    pub(super) kind: FileKind,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum FileKind {
    Added,
    Modified,
    Deleted,
    Renamed,
    Changed,
}

impl FileKind {
    fn from_kind(kind: FileChangeKind) -> Self {
        match kind {
            FileChangeKind::Create => Self::Added,
            FileChangeKind::Modify => Self::Modified,
            FileChangeKind::Delete => Self::Deleted,
            FileChangeKind::Rename => Self::Renamed,
            FileChangeKind::Read => Self::Changed,
        }
    }

    fn as_str(self) -> &'static str {
        match self {
            Self::Added => "create",
            Self::Modified => "modify",
            Self::Deleted => "delete",
            Self::Renamed => "rename",
            Self::Changed => "change",
        }
    }
}

#[derive(Clone)]
pub(super) struct Step {
    pub(super) tool: String,
    pub(super) label: &'static str,
    pub(super) ok: bool,
    pub(super) status: String,
    pub(super) tool_call_id: Option<String>,
    pub(super) args_sha256: String,
    pub(super) output_sha256: String,
}

#[derive(Clone)]
pub(super) struct Terminal {
    pub(super) status: String,
    pub(super) stop_reason: Option<String>,
    pub(super) error: Option<String>,
    pub(super) reason: Option<String>,
    pub(super) acceptance_failed: bool,
}

/// 异步读取项目侧 Work 结果和已验收工单的助手答复；读不到就保持未知，不伪造。
pub(super) async fn load(session: &AgentSession, id: &str, t: &Value) -> Extra {
    let mut extra = Extra::default();
    let work_id = t["receipt"]["workId"]
        .as_i64()
        .or_else(|| t["receipt"]["workId"].as_u64().map(|value| value as i64));
    if let Some(work_id) = work_id {
        match session.work_engine().status(WorkId::new(work_id)).await {
            Ok(header) => {
                if let Some(result) = header.tip_run().and_then(|run| run.terminal_result()) {
                    merge_result(&mut extra, result);
                }
            }
            Err(_) => extra.files_error = true,
        }
    }
    if state(t) == "accepted"
        && let Ok(reply) = portfolio::project_reply(session, id).await
        && !reply.text.trim().is_empty()
    {
        extra.assistant = Some(reply.text);
    }
    extra
}

fn merge_result(extra: &mut Extra, result: &WorkResult) {
    if let Some(isolation) = &result.isolation {
        if let Some(delta) = &isolation.delta {
            extra.files_known = true;
            let mut seen = BTreeSet::new();
            for file in &delta.file_deltas {
                if !file.kind.is_mutation() {
                    continue;
                }
                let added: u32 = file.hunks.iter().map(|hunk| hunk.new_lines).sum();
                let removed: u32 = file.hunks.iter().map(|hunk| hunk.old_lines).sum();
                let (added, removed) = match file.kind {
                    FileChangeKind::Create => (added, 0),
                    FileChangeKind::Delete => (0, removed),
                    _ => (added, removed),
                };
                seen.insert(file.path.clone());
                extra.files.push(ChangedFile {
                    path: file.path.clone(),
                    old_path: file.old_path.clone(),
                    added,
                    removed,
                    kind: FileKind::from_kind(file.kind),
                });
            }
            for path in &delta.changed_files {
                if seen.insert(path.clone()) {
                    extra.files.push(ChangedFile {
                        path: path.clone(),
                        old_path: None,
                        added: 0,
                        removed: 0,
                        kind: FileKind::Changed,
                    });
                }
            }
        } else if isolation.delta_error.is_some() {
            extra.files_error = true;
        }
    }
    for evidence in &result.evidence {
        extra.steps.push(Step {
            tool: evidence.tool.clone(),
            label: tool_label(&evidence.tool, evidence.host_builtin),
            ok: evidence.status.as_str() == "succeeded",
            status: evidence.status.clone(),
            tool_call_id: evidence.tool_call_id.clone(),
            args_sha256: evidence.args_sha256.clone(),
            output_sha256: evidence.output_sha256.clone(),
        });
    }
    extra.terminal = Some(terminal_from(&result.terminal));
    if let WorkTerminal::Success { output } = &result.terminal
        && let Some(output) = output.as_ref().and_then(Value::as_str)
        && !output.trim().is_empty()
        && !looks_like_json(output)
    {
        extra.assistant = Some(output.to_owned());
    }
}

fn terminal_from(terminal: &WorkTerminal) -> Terminal {
    let mut out = Terminal {
        status: terminal.status().to_owned(),
        stop_reason: None,
        error: None,
        reason: None,
        acceptance_failed: false,
    };
    match terminal {
        WorkTerminal::Success { .. } => {}
        WorkTerminal::Failed { error, stop_reason } => {
            out.stop_reason = stop_reason.clone();
            out.error = Some(error.clone());
            out.acceptance_failed = error.as_str() == "acceptance criteria failed";
        }
        WorkTerminal::Suspended { reason } | WorkTerminal::Skipped { reason } => {
            out.reason = Some(reason.clone());
        }
        WorkTerminal::Cancelled { reason } | WorkTerminal::TimedOut { reason } => {
            out.reason = reason.clone();
        }
    }
    out
}

fn looks_like_json(text: &str) -> bool {
    let text = text.trim();
    (text.starts_with('{') && text.ends_with('}')) || (text.starts_with('[') && text.ends_with(']'))
}

fn tool_label(tool: &str, host_builtin: Option<bool>) -> &'static str {
    match tool {
        "write" => "写入文件",
        "edit" | "apply_patch" => "编辑文件",
        "bash" => "运行命令",
        _ if host_builtin == Some(false) || tool.starts_with("mcp__") => "调用外部工具",
        _ => "调用工具",
    }
}

pub(super) fn card(t: &Value, extra: Option<&Extra>, details_open: bool) -> String {
    let mut sections = vec![
        format!("结论\n{}", text::conclusion(t, extra)),
        format!("改了什么\n{}", text::changed_text(t, extra).join("\n")),
        format!("怎么验证的\n{}", text::verified_lines(t).join("\n")),
    ];
    let risks = text::risks(t, extra);
    if !risks.is_empty() {
        let lines = risks
            .iter()
            .map(|risk| format!("- {risk}"))
            .collect::<Vec<_>>()
            .join("\n");
        sections.push(format!("风险\n{lines}"));
    }
    sections.push(format!("要你做什么\n{}", text::next_text(t, extra, &risks)));
    sections.push(format!("助手说\n{}", assistant_text(extra)));
    sections.push(details::technical(t, extra, details_open).join("\n"));
    sections.join("\n\n")
}

pub(super) fn record(t: &Value, extra: Option<&Extra>, raw: &str) -> String {
    let mut text = card(t, extra, true);
    text.push_str("\n\n原始 JSON\n");
    if raw.is_empty() {
        text.push_str("（没有原始记录）");
    } else {
        text.push_str(raw);
    }
    text
}

fn assistant_text(extra: Option<&Extra>) -> String {
    extra
        .and_then(|extra| extra.assistant.as_deref())
        .filter(|text| !text.trim().is_empty())
        .unwrap_or("（没有留下可保存的答复）")
        .to_owned()
}

type Loading = tokio::task::JoinHandle<(String, Value, Extra)>;

/// 工单交接卡的缓存、异步加载任务和“技术细节”开关，放在独立状态里避免撑大 `Ui`。
#[derive(Default)]
pub(super) struct Desk {
    pub(super) details: bool,
    pub(super) cache: BTreeMap<String, (Value, Extra)>,
    tasks: BTreeMap<String, (Value, Loading)>,
}

impl Desk {
    pub(super) fn next_deadline(&self, now: Instant) -> Option<Instant> {
        (!self.tasks.is_empty()).then(|| now + Duration::from_millis(25))
    }

    fn stop(&mut self) {
        for (_, task) in std::mem::take(&mut self.tasks).into_values() {
            task.abort();
        }
    }
}

impl Ui {
    /// 只返回与当前工单快照一致的交接补充数据，避免刷新后展示旧结论。
    pub(super) fn handoff_extra(&self, id: &str) -> Option<&Extra> {
        let row = self.ticket(id)?;
        let (snapshot, extra) = self.handoff.cache.get(id)?;
        (snapshot == row).then_some(extra)
    }

    /// 为当前工单异步读取 Work 结果和助手答复；同一快照只加载一次。
    pub(super) fn ensure_handoff(&mut self, id: &str) {
        let Some(t) = self.ticket(id).cloned() else {
            return;
        };
        if self
            .handoff
            .cache
            .get(id)
            .is_some_and(|(snapshot, _)| *snapshot == t)
        {
            return;
        }
        if self
            .handoff
            .tasks
            .get(id)
            .is_some_and(|(snapshot, _)| *snapshot == t)
        {
            return;
        }
        if let Some((_, old)) = self.handoff.tasks.remove(id) {
            old.abort();
        }
        let snapshot = t.clone();
        let stored = t.clone();
        let session = self.session.clone();
        let ticket_id = id.to_owned();
        let load_id = ticket_id.clone();
        let handle = tokio::task::spawn_local(async move {
            let extra = load(&session, &load_id, &t).await;
            (load_id, snapshot, extra)
        });
        self.handoff.tasks.insert(ticket_id, (stored, handle));
    }

    async fn poll_handoff(&mut self) -> bool {
        let mut changed = false;
        let ids: Vec<String> = self
            .handoff
            .tasks
            .iter()
            .filter(|(_, (_, task))| task.is_finished())
            .map(|(id, _)| id.clone())
            .collect();
        for id in ids {
            let Some((_, task)) = self.handoff.tasks.remove(&id) else {
                continue;
            };
            if let Ok((ticket_id, snapshot, extra)) = task.await {
                self.handoff.cache.insert(ticket_id, (snapshot, extra));
                changed = true;
            }
        }
        changed
    }

    pub(super) async fn sync_handoff(&mut self) -> bool {
        let page = self.page.clone();
        match page {
            Page::Ticket(id) => self.ensure_handoff(&id),
            Page::Progress => {
                if let Some(id) = self.selected.strip_prefix("ticket/") {
                    let id = id.to_owned();
                    self.ensure_handoff(&id);
                }
            }
            _ => {}
        }
        self.poll_handoff().await
    }
}

impl Drop for Ui {
    fn drop(&mut self) {
        self.handoff.stop();
    }
}

#[cfg(test)]
mod tests;
