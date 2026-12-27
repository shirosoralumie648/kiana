//! Inline plan editing and revision-scoped approval. Keep draft edits
//! separate from chat. Only the session may approve a plan or change mode.
use super::*;
use crate::terminal_ui::{clean, style::*};
use kiana_session::agent_session::{PlanStepStatus, SessionPlanState};
use tokio_util::sync::CancellationToken;

pub(super) struct Edit {
    base: SessionPlanState,
    pub(super) text: Editor,
}
pub(super) struct Approval {
    cancel: CancellationToken,
    job: tokio::task::JoinHandle<Result<&'static str, String>>,
}

impl Approval {
    pub(super) fn next_deadline(&self, now: Instant) -> Option<Instant> {
        Some(now + Duration::from_millis(25))
    }
}

pub(super) fn unfinished_count(plan: &SessionPlanState) -> usize {
    plan.steps
        .iter()
        .filter(|step| step.status != PlanStepStatus::Completed)
        .count()
}

pub(super) fn remaining_notice(plan: &SessionPlanState) -> Option<String> {
    let remaining = unfinished_count(plan);
    (remaining > 0).then(|| format!("计划还有 {remaining} 步没完成"))
}

pub(super) fn body(plan: &SessionPlanState) -> String {
    let mut parts = Vec::new();
    if let Some(explanation) = &plan.explanation {
        parts.push(explanation.clone())
    }
    if let Some(content) = &plan.content {
        parts.push(content.clone())
    }
    for step in &plan.steps {
        parts.push(format!("[{}] {}", step.status.as_str(), step.step))
    }
    if parts.is_empty() {
        return "还没有计划正文。".into();
    }
    parts.join("\n")
}

/// A generic select cannot invent plan approval. This projection is only
/// built for the dedicated in-process request with a live plan snapshot.
pub(super) fn prompt(session: &AgentSession, source: &Value) -> Option<Value> {
    if source["type"] != "extension_ui_request" || source["method"] != "plan_approval" {
        return None;
    }
    let plan = session.plan_state();
    if !plan.plan_mode {
        return None;
    }
    let heading = if source["strict"] == true {
        "严格模式 · 计划审批"
    } else {
        "计划审批"
    };
    let mut options = vec!["keep_planning", "accept_manual"];
    let allow_auto = source["strict"] == false
        && plan
            .pre_plan_mode
            .is_none_or(|mode| mode.as_str() != "read-only");
    let note = if allow_auto {
        options.push("accept_auto");
        "批准当前版本会恢复原权限。选择「改文件不问」会将本次会话切换到该档位。"
    } else {
        "批准后退出计划模式，恢复之前的权限。"
    };
    let title = format!("{heading}  v{}\n{}\n{note}", plan.revision, body(&plan));
    Some(
        json!({"type":"extension_ui_request","id":source["id"],"method":"select",
        "title":title,"options":options}),
    )
}

impl Edit {
    pub(super) fn render(
        &self,
        t: Theme,
        cols: usize,
        rows: usize,
        notice: &str,
        hits: &mut Hits<Target>,
    ) -> String {
        let w = cols.saturating_sub(5).max(2);
        let mut lines = vec![];
        if rows > 3 {
            lines.push(format!(
                "  {}   {}",
                t.brand("Agent"),
                t.ink(Peach, &format!("编辑计划   v{}", self.base.revision))
            ));
        }
        if rows > 6 {
            lines.push(format!("  {}", t.rule(w)))
        }
        let cap = rows.saturating_sub(lines.len() + 1).max(1);
        let view = self.text.lines(w, cap);
        let cursor = (view.cursor.0 + 2, view.cursor.1 + lines.len());
        for (i, row) in view.carets.into_iter().enumerate() {
            if lines.len() + i < rows.saturating_sub(1) {
                hits.row(2, lines.len() + i, w, Target::Input(row));
            }
        }
        lines.extend(view.lines.iter().map(|s| format!("  {}", t.ink(Text, s))));
        lines.resize(rows.saturating_sub(1), String::new());
        lines.push(format!(
            "  {}",
            if self.text.rejected {
                t.ink(Peach, &clip(Editor::TOO_LONG, w))
            } else if notice.is_empty() {
                let keys = "Ctrl+S 保存   Enter 换行   Esc 放弃";
                hits.shortcuts(2, lines.len(), keys, pointer::shortcut);
                t.ink(Hint, keys)
            } else {
                t.ink(Peach, &clip(notice, w))
            }
        ));
        t.frame(&lines, cols, rows, Some(cursor))
    }
}

impl Ui {
    pub(super) fn edit_plan(&mut self) -> Result<(), String> {
        self.ensure_writable()?;
        if !self.session.plan_state().plan_mode {
            self.session.enter_plan_mode().map_err(|e| e.to_string())?
        }
        let base = self.session.plan_state();
        let content = base.content.as_deref().unwrap_or_default();
        if content.len() > Editor::LIMIT || clean(content) != content {
            return Err("计划含有特殊字符或超出编辑区容量，请用外部编辑器修改。".into());
        }
        let text = Editor::new(content);
        self.plan_editor = Some(Edit { base, text });
        Ok(())
    }
    pub(super) fn edit_key(&mut self, key: &str) -> Result<(), String> {
        let is = |s| matches_key(key, s);
        if self.plan_editor.is_none() {
            return Ok(());
        }
        if is("escape") || is("ctrl+c") {
            self.plan_editor = None;
            self.notice = "已放弃本次修改".into()
        } else if is("ctrl+s") {
            self.ensure_writable()?;
            let Some(edit) = self.plan_editor.as_ref() else {
                return Ok(());
            };
            if edit.text.rejected {
                return Err(Editor::TOO_LONG.into());
            }
            if self.session.plan_state() != edit.base {
                return Err("计划版本已变化。请按 Esc 退出后重新打开。".into());
            }
            let path = edit.base.path.clone();
            let text = edit.text.text.clone();
            let changed = self
                .session
                .save_plan_content_edit(path, text)
                .map_err(|e| e.to_string())?;
            self.plan_editor = None;
            if changed {
                self.feed.note(false, "计划已保存   /plan approve 提交审批");
            } else {
                self.notice = "计划没有变化".into();
            }
        } else if is("enter") {
            if let Some(edit) = self.plan_editor.as_mut() {
                edit.text.key("\n")
            }
        } else if let Some(edit) = self.plan_editor.as_mut() {
            edit.text.key(key)
        }
        Ok(())
    }
    pub(super) fn approve_plan(&mut self) {
        if let Err(error) = self.ensure_writable() {
            self.notice = error;
            return;
        }
        let session = self.session.clone();
        let cancel = CancellationToken::new();
        let token = cancel.clone();
        let job = tokio::task::spawn_local(async move {
            session
                .exit_plan_mode(Some(token))
                .await
                .map_err(|e| e.to_string())
        });
        self.events
            .start(&self.session.session_id(), &Uuid::new_v4().to_string());
        self.started = Instant::now();
        self.approval = Some(Approval { job, cancel });
    }
    pub(super) async fn poll_approval(&mut self) -> bool {
        if !self
            .approval
            .as_ref()
            .is_some_and(|run| run.job.is_finished())
        {
            return false;
        }
        let Some(run) = self.approval.take() else {
            return false;
        };
        let result = run.job.await.map_err(|e| e.to_string()).and_then(|r| r);
        for event in self.events.local_result(Ok(String::new())) {
            if event["method"] == "serverRequest/resolved" {
                self.dialogs
                    .retain(|d| d.id != event["params"]["requestId"]);
            }
        }
        match result {
            Err(error) => self.feed.note(true, error),
            Ok(_) if self.session.plan_state().plan_mode => {
                self.feed.note(false, "已保留计划模式。")
            }
            Ok(info) => {
                let note = if info.contains("Warning") {
                    "计划已批准，但计划文件未写入。".to_owned()
                } else {
                    format!("计划已批准。当前权限 · {}", self.permission().1)
                };
                self.feed.note(false, note);
            }
        }
        true
    }
    pub(super) fn interrupt(&self) {
        if let Some(run) = &self.approval {
            run.cancel.cancel()
        } else {
            self.session.request_abort()
        }
    }
    pub(super) async fn finish_approval(&mut self) {
        if let Some(run) = self.approval.take() {
            run.cancel.cancel();
            let _ = run.job.await;
        }
    }
}
