//! 把项目回执和 Work 结果整理成交接卡：先说结论，再列改动、验证、风险、
//! 下一步和助手原话。UUID、run 编号、修订和原始记录只放进默认收起的“技术细节”。
mod changes;
mod details;
mod opinions;
mod text;
use super::*;
pub(super) use details::feedback_target;
use details::state;
use kiana_session::personal_home::portfolio;
use kiana_session::provenance::FileChangeKind;
use kiana_session::subagent::{WorkResult, WorkTerminal};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Default)]
pub(super) struct Extra {
    pub(super) files: Vec<ChangedFile>,
    pub(super) files_known: bool,
    pub(super) files_error: bool,
    pub(super) first_protection_failure: Option<String>,
    pub(super) patches: Vec<String>,
    pub(super) partial_files: bool,
    pub(super) assistant: Option<String>,
    pub(super) steps: Vec<Step>,
    pub(super) terminal: Option<Terminal>,
    pub(super) opinions: BTreeMap<String, String>,
}

#[derive(Clone)]
pub(super) struct ChangedFile {
    pub(super) path: String,
    pub(super) old_path: Option<String>,
    pub(super) added: u32,
    pub(super) removed: u32,
    pub(super) counted: bool,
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

fn receipt_matches(
    t: &Value,
    work_id: i64,
    uid: &str,
    revision: u64,
    lifecycle: &str,
    run: &str,
) -> bool {
    !run.is_empty()
        && t["outdated"] == false
        && t["receipt"]["workId"].as_i64() == Some(work_id)
        && t["receipt"]["workUid"].as_str() == Some(uid)
        && t["receipt"]["progress"]["revision"].as_u64() == Some(revision)
        && t["receipt"]["lifecycle"].as_str() == Some(lifecycle)
        && t["receipt"]["runId"].as_str() == Some(run)
}

fn brief_matches(t: &Value, objective: &str, checks: &[String]) -> bool {
    t["objective"].as_str() == Some(objective)
        && t["checks"].as_array().is_some_and(|rows| {
            rows.len() == checks.len()
                && rows
                    .iter()
                    .map(Value::as_str)
                    .eq(checks.iter().map(|check| Some(check.as_str())))
        })
}

/// The desk snapshot may have changed while reading the project. Validate
/// both the displayed brief and the receipt before showing any local data.
pub(super) async fn load(session: &AgentSession, id: &str, t: &Value) -> Extra {
    let mut extra = Extra::default();
    if !matches!(
        state(t),
        "accepted" | "accepted_manual" | "needs_review" | "failed"
    ) {
        return extra;
    }
    let Ok(source) = portfolio::terminal_handoff(session, id).await else {
        extra.files_error = true;
        return extra;
    };
    let result = &source.result;
    let run = result.run_id.as_ref().map_or("", |id| id.0.as_str());
    if t["id"] != id
        || t["project"] != source.project
        || t["state"] != serde_json::json!(source.state)
        || !brief_matches(t, &source.objective, &source.checks)
        || !receipt_matches(
            t,
            result.work_id.0,
            &source.work_uid,
            source.revision,
            source.lifecycle.as_str(),
            run,
        )
    {
        extra.files_error = true;
        return extra;
    }
    merge_result(&mut extra, result);
    extra.first_protection_failure = source.first_protection_failure;
    changes::merge(&mut extra, source.changes);
    if let Some(reply) = source.reply {
        if !reply.truncated && matches!(result.terminal, WorkTerminal::Success { .. }) {
            extra.opinions =
                opinions::resolve(&reply.text, result, &source.checks, state(t) == "accepted");
        }
        extra.assistant = Some(if reply.truncated {
            format!("{}\n（原文已截短）", reply.text)
        } else {
            reply.text
        });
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
                // Hunk ranges include context lines. Count only real patch operations.
                seen.insert(file.path.clone());
                extra.files.push(ChangedFile {
                    path: file.path.clone(),
                    old_path: file.old_path.clone(),
                    added: 0,
                    removed: 0,
                    counted: false,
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
                        counted: false,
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
    let mut terminal = terminal_from(&result.terminal);
    // Older strict hosts used the same failed terminal text for failed
    // and unverified checks. Prefer the structured result for this Run.
    if terminal.acceptance_failed
        && result.execution == Some(kiana_session::subagent::WorkExecutionEvidence::Completed)
        && result.acceptance.as_ref().is_some_and(|c| {
            c.report.status == kiana_session::acceptance::AcceptanceStatus::Unverified
        })
    {
        terminal.acceptance_failed = false;
    }
    extra.terminal = Some(terminal);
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
    if state(t) == "queued"
        && !details::outdated(t)
        && !details::waiting(t).is_empty()
        && let Some(details) = t["waitingDetails"].as_str()
    {
        sections.insert(1, details.to_owned());
    }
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
    if let Some(opinions) = t["opinions"].as_array().filter(|items| !items.is_empty()) {
        let lines = opinions
            .iter()
            .map(|item| {
                let before = item["before"].as_str().unwrap_or("（原条目不可用）");
                let after = item["after"].as_str().unwrap_or("（已删除）");
                let note = item["note"].as_str().unwrap_or_default();
                let note = if note.is_empty() {
                    String::new()
                } else {
                    format!("\n  意见：{note}")
                };
                let decision = item["id"]
                    .as_str()
                    .and_then(|id| extra.and_then(|extra| extra.opinions.get(id)))
                    .map(String::as_str)
                    .unwrap_or("待核：没有对应依据");
                format!("- {before} → {after}{note}\n  {decision}")
            })
            .collect::<Vec<_>>()
            .join("\n");
        sections.push(format!("你提过的意见\n{lines}"));
    }
    if details::feedback_target(t).is_some() {
        sections.push("实际使用遇到问题？按 B 反馈，需在原 Work 所属会话操作。".into());
    }
    sections.push(format!("助手说\n{}", assistant_text(t, extra)));
    if details_open
        && let Some(extra) = extra
        && !extra.patches.is_empty()
    {
        sections.push(format!(
            "本次文件差异（按操作顺序）\n{}",
            extra.patches.join("\n")
        ));
    }
    sections.push(details::technical(t, extra, details_open).join("\n"));
    sections.join("\n\n")
}

pub(super) fn offers_confirmation(t: &Value) -> bool {
    t["canReviewDelivery"] == true
        && text::manual_pending(t, None)
        && !t["assignment"].is_object()
        && t["coverage"]
            .as_array()
            .is_some_and(|rows| rows.iter().all(|row| row["omittedCount"].is_null()))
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

fn assistant_text(t: &Value, extra: Option<&Extra>) -> String {
    if let Some(text) = extra
        .and_then(|e| e.assistant.as_ref())
        .filter(|s| !s.trim().is_empty())
    {
        return text.clone();
    }
    let terminal = extra.and_then(|e| e.terminal.as_ref());
    let reason = match state(t) {
        "running" => "助手还在执行，暂时没有最终答复。",
        "queued" => "尚未开始执行。",
        "cancelled" => "工单已取消，没有最终答复。",
        "failed" if !t["receipt"]["runId"].is_string() => "没有可核对的执行记录，未取得助手答复。",
        _ if text::completed_pending(t, extra) && terminal.is_some() => {
            "本次执行已结束，没有保存可核对的最终答复。"
        }
        _ if extra.is_none() => "打开详情或记录，核对项目答复。",
        _ if terminal.is_none() => {
            "暂时无法核对原项目记录，请检查项目登记或等执行进程退出后再打开。"
        }
        _ if terminal.is_some_and(|t| t.status != "success" && !t.acceptance_failed) => {
            "助手未正常结束，没有保存完整结论。"
        }
        _ => "本次执行没有保存可核对的最终答复。",
    };
    if let Some(step) = extra.and_then(|e| e.steps.last()) {
        let result = if step.ok { "成功" } else { "未成功" };
        return format!("{reason}\n最后记录的一步是{}（{result}）。", step.label);
    }
    reason.to_owned()
}

type Loading = tokio::task::JoinHandle<(String, Value, Extra)>;

/// 工单交接卡的缓存、异步加载任务和“技术细节”开关，放在独立状态里避免撑大 `Ui`。
#[derive(Default)]
pub(super) struct Desk {
    pub(super) details: bool,
    pub(super) usage_feedback_drafts: BTreeMap<String, Form>,
    pub(super) usage_review_gate: usage_feedback::ReviewGate,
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
        // Cursor movement alone must never read local project data.
        let ticket = match &self.page {
            Page::Ticket(id) => Some(id.clone()),
            Page::ProgressPreview(key) => key.strip_prefix("ticket/").map(str::to_owned),
            _ => None,
        };
        if let Some(id) = ticket {
            self.ensure_handoff(&id);
        } else {
            self.handoff.stop();
            self.handoff.cache.clear();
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
