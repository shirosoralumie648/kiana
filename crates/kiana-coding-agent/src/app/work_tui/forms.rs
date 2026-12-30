//! Build one revision-aware action at the end of an edit. Arrow keys
//! choose option values, text fields support ordinary Chinese input.
use super::*;
mod agenda;
mod build;
mod dispatch_edit;
mod usage_feedback;

#[derive(Clone)]
pub(super) struct Field {
    pub name: String,
    pub input: Editor,
    pub choices: Vec<(String, String)>,
}
impl Field {
    fn text(name: &str, initial: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            input: Editor::new(initial),
            choices: vec![],
        }
    }
    fn choices(name: &str, initial: &str, choices: Vec<(String, String)>) -> Self {
        let first = choices.first().map(|p| p.0.as_str()).unwrap_or_default();
        let id = if choices.iter().any(|p| p.0 == initial) {
            initial
        } else {
            first
        };
        Self {
            name: name.into(),
            input: Editor::new(id),
            choices,
        }
    }
    fn toggle(name: &str, value: bool) -> Self {
        Self::choices(
            name,
            if value { "yes" } else { "no" },
            vec![("yes".into(), "是".into()), ("no".into(), "否".into())],
        )
    }
    fn cycle(&mut self, forward: bool) {
        let n = self.choices.len();
        if n == 0 {
            return;
        }
        let at = self
            .choices
            .iter()
            .position(|v| v.0 == self.input.text)
            .unwrap_or(0);
        self.input = Editor::new(&self.choices[(at + if forward { 1 } else { n - 1 }) % n].0);
    }
    pub fn label(&self) -> String {
        self.choices
            .iter()
            .find(|v| v.0 == self.input.text)
            .map(|v| format!("‹ {} ›", v.1))
            .unwrap_or_else(|| self.input.text.replace('\n', " ↵ "))
    }
}

#[derive(Clone)]
enum Edit {
    Team(String),
    Flat,
    Project,
    Member(String),
    Knowledge(String),
    Flow(String),
    Step(Box<Flow>, String),
    Start(String),
    Assign,
    FollowUp(String, String, u32),
    Review {
        run: String,
        step: String,
        attempt: u32,
        edit: bool,
    },
    Retry(String, String),
    SiteAnswer,
    RunningReply(Box<projects::Ticket>),
    Dispatch,
    Reissue(String),
    DeskConfirmation(Box<kiana_session::personal_home::portfolio::DeskConfirmation>),
    Confirm(Box<Action>),
    Agenda(Box<agenda::Confirmation>),
    SourceText(String, String, String),
    UsageFeedback {
        ticket: String,
        uid: String,
        run: String,
        digest: String,
        base_digest: String,
        review_delivery: String,
        newer: Option<String>,
        review: bool,
    },
}

#[derive(Clone)]
pub(super) struct Form {
    pub title: String,
    pub help: String,
    pub fields: Vec<Field>,
    pub at: usize,
    edit: Edit,
    base: Option<Team>,
    revision: Option<u64>,
}

fn split(value: &str) -> Vec<String> {
    value
        .split([',', '，', '\n'])
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .collect()
}
fn checks(value: &str) -> Vec<String> {
    value
        .lines()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .collect()
}

impl Form {
    fn new(
        name: &str,
        help: impl Into<String>,
        fields: Vec<Field>,
        edit: Edit,
        base: Option<&Team>,
    ) -> Self {
        Self {
            title: name.into(),
            help: help.into(),
            fields,
            at: 0,
            edit,
            base: base.cloned(),
            revision: None,
        }
    }
    pub fn confirm(ui: &Ui, title: &str, detail: impl Into<String>, action: Action) -> Self {
        let mut result = Self::new(
            title,
            detail,
            vec![Field::choices(
                "确认操作",
                "yes",
                vec![("yes".into(), "确认".into()), ("no".into(), "取消".into())],
            )],
            Edit::Confirm(Box::new(action)),
            None,
        );
        result.revision = Some(ui.board.revision);
        result
    }
    pub(super) fn source_text(run: &str, step: &str, point: Option<&str>, text: &str) -> Self {
        Self::new(
            if point.is_some() {
                "改写要点"
            } else {
                "新增无出处观点"
            },
            "改写只改这条要点的文字，不改它的来源和引文；确认后会要求重新确认。",
            vec![Field::text("要点文字", text)],
            Edit::SourceText(run.into(), step.into(), point.unwrap_or_default().into()),
            None,
        )
    }
    fn get(&self, i: usize) -> String {
        self.fields[i].input.text.trim().to_owned()
    }

    fn action(&self, ui: &Ui) -> Result<Action> {
        let get = |i| self.get(i);
        if let Some(v) = self.revision
            && ui.board.revision != v
        {
            return Err("工作状态有变化，请按 Esc 退出后重新核对。".into());
        }
        let mut team = self.base.clone();
        if let Some(t) = &team
            && ui.board.team(&t.id)? != t
        {
            return Err("该团队已经修改，请按 Esc 退出后重新打开。".into());
        }
        match &self.edit {
            Edit::DeskConfirmation(_) => Err("请先核对禁止事项。".into()),
            Edit::UsageFeedback { .. } => Err("请先核对反馈。".into()),
            Edit::Flat => self.flat_command(),
            Edit::Agenda(_) => Err("个人安排只能在本机确认。".into()),
            Edit::Confirm(cmd) => Ok(*cmd.clone()),
            Edit::Team(id) => {
                let mut team = team.unwrap_or(Team {
                    id: id.clone(),
                    name: String::new(),
                    brief: String::new(),
                    projects: vec![],
                    roles: vec![],
                    flows: vec![],
                });
                team.name = get(0);
                team.brief = get(1);
                team.projects = split(&get(2));
                Ok(Action::SaveTeam { team })
            }
            Edit::Project => Ok(Action::CreateDelivery {
                setup: ProjectSetup {
                    project: get(0),
                    name: get(1),
                    goal: get(2),
                    checks: checks(&get(3)),
                    write: get(4) == "yes",
                    shell: get(5) == "yes",
                },
            }),
            Edit::Start(id) => Ok(Action::Start {
                team: ui.team.clone(),
                flow: id.clone(),
                goal: get(0),
            }),
            Edit::Assign => Ok(Action::Assign {
                team: ui.team.clone(),
                role: get(0),
                goal: get(1),
                review: get(2) == "yes",
                project: get(3),
                checks: checks(&get(4)),
            }),
            Edit::FollowUp(run, step, attempt) => {
                let target = get(0);
                Ok(Action::FollowUp {
                    run: run.clone(),
                    step: step.clone(),
                    attempt: *attempt,
                    role: target.strip_prefix("role/").unwrap_or_default().into(),
                    flow: target.strip_prefix("flow/").unwrap_or_default().into(),
                    goal: get(1),
                })
            }
            Edit::Review {
                run,
                step,
                attempt,
                edit,
            } => {
                if !ui
                    .board
                    .run(run)?
                    .stages
                    .iter()
                    .any(|s| s.id == *step && s.phase == Phase::Review && s.attempt == *attempt)
                {
                    return Err("已不是同一版交付，请重新核对。".into());
                }
                Ok(Action::Review {
                    run: run.clone(),
                    step: step.clone(),
                    approve: *edit,
                    feedback: if *edit { String::new() } else { get(1) },
                    target: if *edit { String::new() } else { get(0) },
                    edited: edit.then(|| get(0)),
                })
            }
            Edit::Retry(run, step) => Ok(Action::Retry {
                run: run.clone(),
                step: step.clone(),
                feedback: get(0),
            }),
            Edit::SourceText(run, step, point) => Ok(if point.is_empty() {
                Action::SourceAdd {
                    run: run.clone(),
                    step: step.clone(),
                    text: get(0),
                }
            } else {
                Action::SourceRewrite {
                    run: run.clone(),
                    step: step.clone(),
                    point: point.clone(),
                    text: get(0),
                }
            }),
            _ => {
                let mut t = team.take().ok_or("请先选择团队。")?;
                self.modify(&mut t)?;
                Ok(Action::SaveTeam { team: t })
            }
        }
    }

    pub fn flat() -> Self {
        Self::new(
            "手动分工 · 无需模型",
            "每行填写 负责人 | 交付物 | 验收标准。Shift+Enter 换行，最多六行。留空汇总人时由首位成员负责。保存后再运行。",
            vec![
                Field::text("团队名称", ""),
                Field::text("交付目标", ""),
                Field::text("分工", ""),
                Field::text("汇总人（可选）", ""),
            ],
            Edit::Flat,
            None,
        )
    }

    fn flat_command(&self) -> Result<Action> {
        let mut packages = vec![];
        for line in self.get(2).lines().filter(|l| !l.trim().is_empty()) {
            let fields = line
                .splitn(3, ['|', '｜'])
                .map(str::trim)
                .collect::<Vec<_>>();
            let [owner, output, check] = fields.as_slice() else {
                return Err("每行都需要 负责人 | 交付物 | 验收标准。".into());
            };
            packages.push(Package {
                owner: owner.to_string(),
                output: output.to_string(),
                check: check.to_string(),
                brief: String::new(),
            });
        }
        let mut lead = self.get(3);
        if lead.is_empty() {
            lead = packages
                .first()
                .ok_or("请至少填写一份交付。")?
                .owner
                .clone();
        }
        Ok(Action::CreateFlat {
            plan: FlatTeam {
                name: self.get(0),
                goal: self.get(1),
                lead,
                packages,
            },
        })
    }

    fn modify(&self, t: &mut Team) -> Result<()> {
        let get = |i| self.get(i);
        match &self.edit {
            Edit::Member(id) => {
                let knowledge = t.role(id).map(|r| r.knowledge.clone()).unwrap_or_default();
                let role = Role {
                    id: id.clone(),
                    name: get(0),
                    duty: get(1),
                    standard: get(2),
                    mentor: get(3),
                    tools: split(&get(4)),
                    knowledge,
                };
                if let Some(p) = t.roles.iter_mut().find(|p| p.id == *id) {
                    *p = role;
                } else {
                    t.roles.push(role);
                }
            }
            Edit::Knowledge(id) => {
                let role = t
                    .roles
                    .iter_mut()
                    .find(|p| p.id == *id)
                    .ok_or("成员已删除。")?;
                let entry = Resource {
                    name: get(0),
                    text: get(1),
                };
                if let Some(e) = role.knowledge.iter_mut().find(|e| e.name == entry.name) {
                    *e = entry;
                } else {
                    role.knowledge.push(entry);
                }
            }
            Edit::Flow(id) => {
                let f = t
                    .flows
                    .iter_mut()
                    .find(|f| f.id == *id)
                    .ok_or("找不到流程。")?;
                f.name = get(0);
                f.goal = get(1);
                f.trigger = self.trigger()?;
            }
            Edit::Step(flow, id) => {
                let mut f = *flow.clone();
                let mut after = vec![];
                for raw in split(&get(3)) {
                    let step = raw
                        .parse::<usize>()
                        .ok()
                        .and_then(|i| i.checked_sub(1))
                        .and_then(|i| f.steps.get(i))
                        .ok_or("请输入用逗号分隔的前置步骤序号。")?;
                    after.push(step.id.clone());
                }
                let step = Step {
                    id: id.clone(),
                    name: get(0),
                    role: get(1),
                    instruction: get(2),
                    after,
                    review: get(4) == "yes",
                    project: get(5),
                    checks: checks(&get(6)),
                    return_to: get(7),
                };
                if let Some(s) = f.steps.iter_mut().find(|s| s.id == *id) {
                    *s = step;
                } else {
                    f.steps.push(step);
                }
                if let Some(old) = t.flows.iter_mut().find(|x| x.id == f.id) {
                    *old = f;
                } else {
                    t.flows.push(f);
                }
            }
            _ => return Err("无法保存，请重新打开编辑器。".into()),
        }
        Ok(())
    }

    fn trigger(&self) -> Result<Trigger> {
        let s = self.get(2);
        if s.is_empty() {
            Ok(Trigger::Manual)
        } else if s.contains(':') {
            Ok(Trigger::Daily { at: s })
        } else if self.base.as_ref().is_some_and(|t| t.projects.contains(&s)) {
            Ok(Trigger::Accepted { project: s })
        } else {
            Err("触发条件请填 HH:MM 或已关联的项目别名。".into())
        }
    }

    pub(super) fn reissue(id: &str, retry: bool, note: &str) -> Self {
        Self::new(
            if retry {
                "重试要求"
            } else {
                "返工要求"
            },
            format!(
                "关联原工单 {id}。提交后核对新派工卡，原工单保持不变。重试会新开一张派工卡，从原目标重新执行，已经做好的部分也会重做；项目工作区里已有的改动会保留，不会自动撤销。"
            ),
            vec![Field::text("要求", note)],
            Edit::Reissue(id.into()),
            None,
        )
    }

    pub(super) fn reassign(id: &str, note: &str) -> Self {
        Self::new(
            "换人重做",
            format!(
                "关联原工单 {id}。提交后核对新派工卡，原工单保持不变。换人重做会从原目标重新执行，已经做好的部分也会重做；项目工作区里已有的改动会保留，不会自动撤销。"
            ),
            vec![Field::text("换人要求", note)],
            Edit::Reissue(id.into()),
            None,
        )
    }

    pub(super) fn site_answer(question: &str, text: &str) -> Self {
        Self::new(
            "答复现场问题",
            question,
            vec![Field::text("答复", text)],
            Edit::SiteAnswer,
            None,
        )
    }

    fn submit(&self, ui: &mut Ui) -> Result<()> {
        if let Edit::Agenda(confirmation) = &self.edit {
            return confirmation.submit(ui, self.get(0) == "yes");
        }
        if matches!(self.edit, Edit::Dispatch) {
            return self.submit_dispatch_edit(ui);
        }
        if let Edit::Reissue(id) = &self.edit {
            return ui.open_card(Some(id), Some(&self.get(0)));
        }
        if let Edit::RunningReply(ticket) = &self.edit {
            return ticket.review_running_reply(ui, &self.get(0));
        }
        if matches!(self.edit, Edit::SiteAnswer) {
            return ui.edit_answer(self.get(0));
        }
        if let Edit::Flow(id) = &self.edit
            && let Some(t) = self.base.as_ref()
            && t.flow(id).is_err()
        {
            let f = Flow {
                id: id.clone(),
                name: self.get(0),
                goal: self.get(1),
                trigger: self.trigger()?,
                steps: vec![],
            };
            if f.name.is_empty()
                || f.name.len() > 128
                || f.name.contains(['\n', '\t'])
                || f.goal.is_empty()
                || f.goal.len() > 4096
                || t.flows.iter().any(|x| x.name == f.name)
            {
                return Err("请提供不同的流程名称（128 字节以内）和目标（4 KiB 以内）。".into());
            }
            ui.form = Some(Self::step(t, &f, None)?);
            return Ok(());
        }
        if matches!(self.edit, Edit::Confirm(_)) && self.get(0) == "no" {
            ui.form = None;
            return Ok(());
        }
        let cmd = self.action(ui)?;
        let open_task = matches!(
            cmd,
            Action::Assign { .. } | Action::Start { .. } | Action::FollowUp { .. }
        );
        let open_team = self.base.is_none()
            && matches!(
                cmd,
                Action::ApplyProposal { .. }
                    | Action::SaveTeam { .. }
                    | Action::CreateDelivery { .. }
                    | Action::CreateFlat { .. }
            );
        let id = ui.apply(cmd).map_err(|e| format!("未能保存 · {e}"))?;
        ui.form = None;
        ui.message = "已保存".into();
        if open_task {
            ui.go(Page::Run(id));
            ui.message = "任务已入队".into();
        } else if open_team && let Page::Teach(role) = &ui.page {
            let role = role.clone();
            ui.root(Page::People);
            ui.selected = role.clone();
            ui.go(Page::Thread(role));
            ui.message = "成员能力已更新".into();
        } else if open_team {
            ui.choose_team(id);
            if ui.team()?.roles.is_empty() {
                ui.root(Page::People);
            }
        } else if let Edit::Step(f, step) = &self.edit {
            if !matches!(ui.page, Page::Flow(_)) {
                ui.go(Page::Flow(f.id.clone()));
            }
            ui.selected = step.clone();
        } else if let Edit::Member(role) = &self.edit {
            ui.selected = role.clone();
        }
        Ok(())
    }
}

impl Ui {
    pub(super) fn form_key_plain(&mut self, k: &str) -> Result<()> {
        let Some(form) = self.form.as_mut() else {
            return Ok(());
        };
        let is = |name| matches_key(k, name);
        let total = form.fields.len();
        if is("escape") {
            self.form = None;
        } else if is("ctrl+s") || is("enter") && form.at + 1 == total {
            let edit = form.clone();
            edit.submit(self)?;
        } else if is("enter") || is("down") || is("tab") {
            form.at = (form.at + 1) % total;
        } else if is("up") || is("shift+tab") {
            form.at = (form.at + total - 1) % total;
        } else {
            let field = &mut form.fields[form.at];
            if field.choices.is_empty() {
                field.input.key(k);
            } else if is("right") || is("space") {
                field.cycle(true);
            } else if is("left") {
                field.cycle(false);
            }
        }
        Ok(())
    }
}
