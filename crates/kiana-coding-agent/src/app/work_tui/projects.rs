//! F6 only addresses an existing ticket. The directory list comes from the
//! original command line. The same receiver as the web desk pins the actual
//! brief, project identity and versions again when it starts the child.
use super::*;
mod reply;
use kiana_server::daemon::DeskExecutor;
use kiana_session::personal_home::portfolio::BatchStep;
pub(super) use reply::Running;

const STALE: &str = "派工、项目或对话已更新。请返回 F6 重新核对。";
const DISABLED: &str = "未授权这个项目。可在已登记目录运行 kiana work --project-dir .";
const BUSY: &str = "请等当前对话或项目请求完成。";
const UNAVAILABLE: &str = "暂不能接单。请检查工单状态、项目约定和上游版本。";

#[derive(Clone, PartialEq, Eq)]
pub(super) struct Ticket {
    id: String,
    alias: String,
    row: Value,
    charter: Value,
    revision: u64,
}

#[derive(Clone, PartialEq, Eq)]
enum Request {
    Take(Vec<BatchStep>),
    Answer {
        key: String,
        question: String,
        text: String,
    },
}

#[derive(Clone, PartialEq, Eq)]
pub(super) struct Preview {
    ticket: Ticket,
    at: Instant,
    request: Request,
}

/// The view styles labels it owns, never a project-supplied heading.
pub(super) enum ReviewPart {
    Warning(String),
    Field(&'static str, String),
    Section(&'static str, String),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Lookup {
    Project,
    Reply,
    Preview,
    Answer,
}

pub(super) fn has_question(row: &Value) -> bool {
    row["state"] == "needs_review"
        && row["outdated"] == false
        && row["receipt"]["progress"]["escalated"] == true
        && row["receipt"]["runId"].is_null()
        && row["waitingFor"].as_array().is_some_and(Vec::is_empty)
}

enum Update {
    Preview(Preview, Lookup),
    Reply(Ticket, String),
    Finished(bool),
    FollowUp { id: String, ack: bool },
}

pub(super) struct Local {
    pub(super) executor: Option<Rc<dyn DeskExecutor>>,
    task: Option<tokio::task::JoinHandle<Result<Update>>>,
    pub(super) status: String,
}

fn list(value: &Value) -> String {
    value
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect::<Vec<_>>()
        .join("、")
}

impl Ticket {
    fn capture(ui: &Ui, row: &Value) -> Result<Self> {
        let alias = row["project"].as_str().ok_or(STALE)?.to_owned();
        let id = row["id"].as_str().ok_or(STALE)?.to_owned();
        Ok(Self {
            charter: ui.portfolio["charters"][&alias].clone(),
            alias,
            id,
            row: row.clone(),
            revision: ui.client.revision(),
        })
    }

    fn current(&self, ui: &Ui) -> bool {
        if ui.client.busy() || self.revision != ui.client.revision() || !ui.session.on_pm_home() {
            return false;
        }
        ui.session.desk_overview().is_ok_and(|view| {
            view["charters"][&self.alias] == self.charter
                && view["tickets"]
                    .as_array()
                    .is_some_and(|rows| rows.iter().any(|row| self.same_task(row)))
        })
    }

    fn check(&self, ui: &Ui) -> Result<Rc<dyn DeskExecutor>> {
        let local = &ui.local;
        if local.task.is_some() || ui.client.busy() {
            return Err(BUSY.into());
        }
        let exec = local
            .executor
            .as_ref()
            .filter(|e| e.projects().contains(&self.alias))
            .ok_or(DISABLED)?;
        if !self.current(ui) || self.row["outdated"] != false {
            return Err(STALE.into());
        }
        Ok(exec.clone())
    }

    fn plan(&self, exec: &dyn DeskExecutor) -> Result<Vec<BatchStep>> {
        exec.review(std::slice::from_ref(&self.id))
            .filter(|p| p.len() == 1 && p[0].project == self.alias)
            .ok_or_else(|| UNAVAILABLE.into())
    }

    async fn read(self, exec: Rc<dyn DeskExecutor>, lookup: Lookup) -> Result<Update> {
        if lookup == Lookup::Reply {
            let p = exec
                .project_reply(&self.id, &self.alias)
                .await
                .ok_or("项目答复不可用。请核对当前验收版本。")?;
            let prior = &self.row["receipt"];
            if p.id != self.id
                || p.project != self.alias
                || prior["runId"] != p.run_id
                || prior["workId"] != p.work_id
                || prior["workUid"] != p.work_uid
                || prior["progress"]["revision"] != p.revision
            {
                return Err(STALE.into());
            }
            let prefix = if p.truncated {
                "项目原文已截短。"
            } else {
                ""
            };
            let text = format!(
                "{}  ·  {}\n仅在本页查看。{}不会自动带入管家对话。\n\n{}",
                self.alias, self.id, prefix, p.text
            );
            Ok(Update::Reply(self, text))
        } else {
            let q = exec
                .question(&self.id, &self.alias)
                .await
                .ok_or("现场问题已变化，或当前没有需要答复的问题。")?;
            if q.id != self.id || q.project != self.alias {
                return Err(STALE.into());
            }
            Ok(Update::Preview(
                Preview {
                    ticket: self,
                    at: Instant::now(),
                    request: Request::Answer {
                        key: q.key,
                        question: q.question,
                        text: String::new(),
                    },
                },
                lookup,
            ))
        }
    }
}

impl Preview {
    pub(super) fn title(&self) -> String {
        let kind = match self.request {
            Request::Take(_) => "核对接单",
            Request::Answer { .. } => "现场问题",
        };
        format!("{kind}  /  {}", self.ticket.alias)
    }

    pub(super) fn hints(&self) -> &'static str {
        match &self.request {
            Request::Take(_) => "Y 确认接单   ↑↓ 滚动   Esc 放弃",
            Request::Answer { text, .. } if text.is_empty() => "E 填写答复   ↑↓ 滚动   Esc 放弃",
            Request::Answer { .. } => "Y 确认答复   E 编辑   ↑↓ 滚动   Esc 放弃",
        }
    }
    pub(super) fn parts(&self) -> Vec<ReviewPart> {
        use ReviewPart::*;
        let ticket = &self.ticket;
        let row = &ticket.row;
        let mut lines = vec![
            Warning("确认后可能启动项目 Agent，使用现场模型和权限。两分钟内有效。".into()),
            Field("派工", ticket.id.clone()),
        ];
        if let Some(member) = row["assignment"]["member"].as_str() {
            lines.push(Field("成员", member.into()));
            lines.push(Field("工具上限", list(&row["assignment"]["tools"])));
        }
        if let Request::Answer { question, text, .. } = &self.request {
            lines.push(Section("现场提问", question.clone()));
            if !text.is_empty() {
                lines.push(Section("你的答复", text.clone()));
            }
        }
        lines.push(Section(
            "工作目标",
            row["objective"].as_str().unwrap_or_default().into(),
        ));
        let checks = row["checks"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .map(|c| format!("· {c}"))
            .collect::<Vec<_>>();
        lines.push(Section("验收条件", checks.join("\n")));
        if let Some(goal) = ticket.charter["goal"].as_str() {
            lines.push(Section("项目约定", goal.into()));
        }
        for (key, name) in [("constraints", "要求"), ("mustNot", "禁止事项")] {
            let items = list(&ticket.charter[key]);
            if !items.is_empty() {
                lines.push(Field(name, items))
            }
        }
        let sources = list(&row["sourceProjects"]);
        if !sources.is_empty() {
            lines.push(Field("核对上游", sources))
        }
        lines
    }
}

impl Local {
    pub(super) fn next_deadline(&self, now: Instant) -> Option<Instant> {
        self.task.as_ref().map(|_| now + Duration::from_millis(25))
    }
    pub(super) fn busy(&self) -> bool {
        self.task.is_some()
    }
    pub(super) fn new(executor: Option<Rc<dyn DeskExecutor>>) -> Self {
        Self {
            executor,
            task: None,
            status: String::new(),
        }
    }
    pub(super) fn projects(&self) -> Option<String> {
        self.executor
            .as_ref()
            .map(|e| e.projects().join("、"))
            .filter(|s| !s.is_empty())
    }
    pub(super) async fn stop(&mut self) {
        if let Some(task) = self.task.take() {
            task.abort();
            let _ = task.await;
        }
    }
}

impl Ui {
    pub(super) fn request_project(&mut self, reply: bool) -> Result<()> {
        let t = Ticket::capture(self, self.project().ok_or("请先选择工单。")?)?;
        self.request_ticket(
            t,
            if reply {
                Lookup::Reply
            } else {
                Lookup::Project
            },
        )
    }

    pub(super) fn progress_question(&self) -> Option<&Value> {
        if self.page != Page::Progress {
            return None;
        }
        self.ticket(self.selected.strip_prefix("ticket/")?)
            .filter(|t| has_question(t))
    }

    pub(super) fn request_question(&mut self, edit: bool) -> Result<()> {
        let t = Ticket::capture(self, self.progress_question().ok_or(STALE)?)?;
        self.request_ticket(
            t,
            if edit {
                Lookup::Answer
            } else {
                Lookup::Preview
            },
        )
    }

    fn request_ticket(&mut self, t: Ticket, lookup: Lookup) -> Result<()> {
        let exec = t.check(self)?;
        if lookup == Lookup::Reply {
            if t.row["state"] != "accepted" || !t.row["receipt"]["runId"].is_string() {
                return Err("仅能查看当前已验收的现场答复。".into());
            }
        } else if lookup == Lookup::Project && t.row["state"] == "queued" {
            let plan = t.plan(exec.as_ref())?;
            if !t.current(self) {
                return Err(STALE.into());
            }
            self.go(Page::Site(Box::new(Preview {
                request: Request::Take(plan),
                ticket: t,
                at: Instant::now(),
            })));
            return Ok(());
        } else if !has_question(&t.row) {
            return Err(UNAVAILABLE.into());
        }
        self.local.status = format!(
            "正在向 {} 读取{}…",
            t.alias,
            if lookup == Lookup::Reply {
                "答复"
            } else {
                "问题"
            }
        );
        self.local.task = Some(tokio::task::spawn_local(async move {
            tokio::time::timeout(Duration::from_secs(30), t.read(exec, lookup))
                .await
                .map_err(|_| "现场读取超时，请刷新后重试。")?
        }));
        Ok(())
    }

    pub(super) fn edit_answer(&mut self, text: String) -> Result<()> {
        let Page::Site(plan) = &mut self.page else {
            return Err(STALE.into());
        };
        let Request::Answer { text: answer, .. } = &mut plan.request else {
            return Err(STALE.into());
        };
        if text.is_empty() || text.len() > 768 || text.chars().any(char::is_control) {
            return Err("答复须为一行，最多 768 字节。".into());
        }
        *answer = text;
        self.form = None;
        self.offset = 0;
        self.message = "答复尚未发出，请核对后按 Y 确认。".into();
        Ok(())
    }

    pub(super) fn site_action(&mut self, key: &str, review: Preview) -> Result<()> {
        let t = review.ticket;
        if let Request::Answer { question, text, .. } = &review.request
            && matches!(key, "open" | "e" | "r")
        {
            self.form = Some(Form::site_answer(question, text));
            return Ok(());
        }
        if key != "y" {
            return Ok(());
        }
        if review.at.elapsed() > Duration::from_secs(120) {
            return Err("预览已过期。请回到 F6 重新核对。".into());
        }
        let exec = t.check(self)?;
        if let Request::Take(plan) = &review.request
            && t.plan(exec.as_ref())?.as_slice() != plan.as_slice()
        {
            return Err(STALE.into());
        }
        if matches!(&review.request, Request::Answer{text,..} if text.is_empty()) {
            return Err("请先按 E 填写答复。".into());
        }
        self.previous();
        self.local.status = format!("项目 {} 正在处理，请保持终端开启。", t.alias);
        self.local.task = Some(tokio::task::spawn_local(async move {
            let ok = match review.request {
                Request::Take(plan) => exec.execute(std::slice::from_ref(&t.id), &plan).await,
                Request::Answer { key, text, .. } => {
                    exec.answer(&t.id, &t.alias, &key, &text).await
                }
            };
            Ok(Update::Finished(ok))
        }));
        Ok(())
    }

    pub(super) async fn poll_project(&mut self) -> Result<bool> {
        if !self
            .local
            .task
            .as_ref()
            .is_some_and(|task| task.is_finished())
        {
            return Ok(false);
        }
        let Some(task) = self.local.task.take() else {
            return Ok(false);
        };
        self.local.status.clear();
        let update = task
            .await
            .map_err(|_| "项目请求中断。请回到 F6 核对结果。")??;
        if let Update::FollowUp { id, ack } = update {
            self.refresh()?;
            self.finish_running_reply(&id, ack);
            return Ok(true);
        }
        if let Update::Finished(ok) = update {
            self.refresh()?;
            self.message = if ok {
                "项目验收通过。按 V 可查看现场答复。"
            } else {
                "请在 F6 核对现场回执。若需答复问题，按 A 查看。"
            }
            .into();
            return Ok(true);
        }
        // Avoid surfacing a private reply after the user switches context.
        let current = |t: &Ticket, lookup| {
            let selected = match lookup {
                Lookup::Project | Lookup::Reply => {
                    self.page == Page::Projects && self.selected == t.id
                }
                Lookup::Preview | Lookup::Answer => self.progress_question() == Some(&t.row),
            };
            selected
                && self.form.is_none()
                && self.cmd.is_none()
                && self.find.is_none()
                && self.help.is_none()
                && self.controls.is_none()
                && !self.approvals.active()
                && !self.ultra.visible()
                && t.current(self)
        };
        match update {
            Update::Preview(p, lookup) if current(&p.ticket, lookup) => {
                let form = match &p.request {
                    Request::Answer { question, text, .. } if lookup == Lookup::Answer => {
                        Some(Form::site_answer(question, text))
                    }
                    _ => None,
                };
                self.go(Page::Site(Box::new(p)));
                self.form = form;
            }
            Update::Reply(t, text) if current(&t, Lookup::Reply) => {
                self.go(Page::Document("项目答复".into(), text))
            }
            _ => return Err(STALE.into()),
        }
        Ok(true)
    }
}

#[cfg(test)]
mod tests;
