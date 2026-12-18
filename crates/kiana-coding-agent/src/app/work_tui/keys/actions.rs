use super::*;

impl Ui {
    pub(super) async fn action(&mut self, k: &str) -> Result<()> {
        let id = self.selected.clone();
        let open = k == "open";
        if k == "q" {
            self.quit = true;
            return Ok(());
        }
        if k == "d" && matches!(self.page, Page::Teams | Page::Flows | Page::People) {
            self.go(Page::Design(
                self.team.is_empty() || self.page == Page::Teams,
            ));
            return Ok(());
        }
        if k == "a" && matches!(self.page, Page::Tasks | Page::People | Page::Flows) {
            self.form = Some(Form::assign(self.team()?, &id, "")?);
            return Ok(());
        }
        match self.page.clone() {
            Page::Teams if k == "p" => self.go(Page::Staff(PlanningScope::Create)),
            Page::Teams if k == "m" => self.form = Some(Form::flat()),
            Page::Tasks | Page::People if k == "b" => self.root(Page::Owners(String::new())),
            Page::Owners(_) if open => {
                let (run, step) = id.split_once('/').ok_or("当前没有待交付的分工。")?;
                let r = self.board.run(run)?;
                self.team = r.team.clone();
                self.go(Page::Run(run.into()));
                self.selected = step.into();
            }
            Page::Teams => self.team_action(k, &id)?,
            Page::People => self.role_action(k, &id)?,
            Page::Flows | Page::Flow(_) => self.flow_action(k, &id)?,
            Page::Tasks if k == "f" => {
                self.filter = (self.filter + 1) % 5;
                self.sync_selection();
            }
            Page::Tasks if open && !id.is_empty() => {
                let team = &self.board.run(&id)?.team;
                if self.board.team(team).is_ok() {
                    self.team = team.clone();
                }
                self.go(Page::Run(id.clone()));
                if let Some(s) = self.board.run(&id)?.stages.iter().find(|s| {
                    matches!(
                        s.phase,
                        Phase::Review | Phase::Failed | Phase::Project | Phase::Working
                    )
                }) {
                    self.selected = s.id.clone();
                }
            }
            Page::Run(id) if k == "i" => {
                let source = self
                    .board
                    .run(&id)?
                    .source
                    .as_ref()
                    .ok_or("本次任务没有引用其他产物。")?;
                self.go(Page::Document(
                    format!(
                        "引用 · {} · {} · v{}",
                        source.title, source.author, source.attempt
                    ),
                    source.text.clone(),
                ));
            }
            Page::Run(run) => self.run_action(k, &run)?,
            Page::Files if open || k == "c" => {
                let (r, i, d) = self
                    .artifacts()
                    .into_iter()
                    .find(|(r, i, d)| pages::artifact_key(r, *i, d) == id)
                    .ok_or("暂无产物。")?;
                if k == "c" {
                    self.form = Some(Form::follow_up(self.board.team(&r.team)?, r, i, d)?);
                    return Ok(());
                }
                let title = format!(
                    "{}  ·  {}   /   v{}",
                    r.flow.steps[i].name, d.author, d.attempt
                );
                let mut text = format!("{}\n\n{}", r.goal, d.content());
                if d.edited.is_some() {
                    text.push_str(&format!("\n\n── 原稿 ──\n\n{}", d.text));
                }
                self.go(Page::Document(title, text));
            }
            Page::Projects if open => self.show_ticket(&id).await?,
            Page::Projects if k == "a" || k == "v" => self.request_project(k == "v")?,
            Page::Site(review) => self.site_action(k, *review)?,
            Page::Browser if k == "x" => self.web("stop").await?,
            Page::Browser if k == "c" => self.copy_web_link().await?,
            Page::Browser if open => self.previous(),
            Page::Effort if open => {
                self.effort_command(&id)?;
                self.previous();
            }
            Page::Models if k == "v" => self.model_info(&id)?,
            Page::Models if k == "r" => self.refresh_models(true, "")?,
            Page::Models if open => {
                if id.is_empty() {
                    return Err("当前没有可选模型。按 R 刷新。".into());
                }
                self.select_model(&id).await?;
                self.previous();
            }
            Page::Help | Page::Document(..) if open => self.previous(),
            _ => {}
        }
        Ok(())
    }

    async fn show_ticket(&mut self, id: &str) -> Result<()> {
        let ticket = self.project().ok_or("请先选择派工。")?;
        let body =
            kiana_session::panel_commands::execute_work(&self.session, &format!("portfolio {id}"))
                .await?;
        let args = ticket["assignment"]["tools"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect::<Vec<_>>()
            .join(", ");
        let member = ticket["assignment"]["member"].as_str().unwrap_or_default();
        let extra = if member.is_empty() {
            String::new()
        } else {
            format!("\n成员 {member} · 工具上限 {args}")
        };
        self.go(Page::Document(
            "项目派工".into(),
            format!(
                "{body}{extra}\n\n{}",
                ticket["takeHint"].as_str().unwrap_or_default()
            ),
        ));
        Ok(())
    }

    fn team_action(&mut self, k: &str, id: &str) -> Result<()> {
        match k {
            "open" if id == "+delivery" => {
                // The project may just have been registered from a second terminal.
                self.portfolio = self.session.desk_overview()?;
                let projects = self.portfolio["projects"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                    .map(|p| (p.to_owned(), p.to_owned()))
                    .collect::<Vec<_>>();
                if projects.is_empty() {
                    return Err("请先在项目目录运行 kiana work link 别名，再回到这里。".into());
                }
                self.form = Some(Form::delivery(projects));
            }
            "open" if id.starts_with('+') => {
                let team = templates()
                    .into_iter()
                    .find(|t| t.id == id[1..])
                    .ok_or("未找到模板。")?;
                let mut template = team;
                template.id = uid("t");
                let name = template.name.clone();
                for n in 2..=25 {
                    if !self.board.teams.iter().any(|t| t.name == template.name) {
                        break;
                    }
                    template.name = format!("{name} {n}");
                }
                let preview = template
                    .roles
                    .iter()
                    .map(|p| p.name.as_str())
                    .collect::<Vec<_>>()
                    .join("、");
                self.form = Some(Form::confirm(
                    self,
                    &format!("创建{}", template.name),
                    format!(
                        "{preview}。附带流程「{}」。创建后可编辑，不启动任务。",
                        template.flows[0].name
                    ),
                    Action::SaveTeam { team: template },
                ));
            }
            "open" => {
                self.board.team(id)?;
                self.choose_team(id.into());
            }
            "n" | "e" => {
                let t = if k == "e" {
                    Some(self.board.team(id)?)
                } else {
                    None
                };
                let aliases = self.portfolio["projects"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                    .collect::<Vec<_>>()
                    .join("、");
                self.form = Some(Form::team(t, &aliases));
            }
            "x" => {
                let t = self.board.team(id)?;
                self.form = Some(Form::confirm(
                    self,
                    &format!("删除{}", t.name),
                    "将删除配置与成员对话。已结束的任务历史仍保留。",
                    Action::DeleteTeam {
                        team: id.to_owned(),
                    },
                ));
            }
            _ => {}
        }
        Ok(())
    }

    fn role_action(&mut self, k: &str, id: &str) -> Result<()> {
        let t = self.team()?;
        match k {
            "open" if !id.is_empty() => self.go(Page::Thread(id.to_owned())),
            "n" => self.form = Some(Form::member(t, None)),
            "e" => self.form = Some(Form::member(t, Some(t.role(id)?))),
            "k" => self.form = Some(Form::knowledge(t, id)?),
            "t" => self.go(Page::Teach(t.role(id)?.id.clone())),
            "v" => {
                let p = t.role(id)?;
                let info = format!(
                    "{}\n\n交付标准\n{}\n\n带教人  {}\n工具  {}\n\n{}",
                    p.duty,
                    p.standard,
                    p.mentor,
                    p.tools.join("、"),
                    p.knowledge
                        .iter()
                        .map(|r| format!("{}\n{}", r.name, r.text))
                        .collect::<Vec<_>>()
                        .join("\n\n")
                );
                self.go(Page::Document(p.name.clone(), info));
            }
            "x" => {
                let name = t.role(id)?.name.clone();
                let mut updated = t.clone();
                updated.roles.retain(|p| p.id != id);
                updated.validate()?;
                self.form = Some(Form::confirm(
                    self,
                    &format!("移除{name}"),
                    "将清除该成员的配置、资料和单聊记录。",
                    Action::SaveTeam { team: updated },
                ));
            }
            _ => {}
        }
        Ok(())
    }

    fn flow_action(&mut self, k: &str, id: &str) -> Result<()> {
        let t = self.team()?;
        let parent = match &self.page {
            Page::Flow(fid) => Some(t.flow(fid)?),
            _ => None,
        };
        let step = parent.and_then(|f| f.steps.iter().find(|s| s.id == id));
        match k {
            "s" => {
                let f = parent.ok_or("请先按 Enter 进入流程并选择工作包。")?;
                t.check_staffing_target(&f.id, id)?;
                self.go(Page::Staff(PlanningScope::Package {
                    flow: f.id.clone(),
                    step: id.into(),
                }));
            }
            "u" => {
                let flow = parent.map(|f| f.id.as_str()).unwrap_or(id);
                let alert = self
                    .board
                    .trigger_alert(&t.id, flow)
                    .ok_or("没有停用的触发器。")?;
                self.form = Some(Form::confirm(
                    self,
                    "重新启用触发器",
                    format!(
                        "{} · {alert} 使用当前项目与约定，只跟进后续事件。",
                        t.flow(flow)?.name
                    ),
                    Action::Rearm {
                        team: t.id.clone(),
                        flow: flow.into(),
                    },
                ));
            }
            "open" if parent.is_none() => {
                t.flow(id)?;
                self.go(Page::Flow(id.to_owned()));
            }
            "open" => {
                let f = parent.ok_or("请先选择流程。")?;
                let s = step.ok_or("请先选择步骤。")?;
                let info = pages::step_details(t, f, s)?;
                self.go(Page::Document(s.name.clone(), info));
            }
            "e" | "n" => {
                self.form = Some(if let Some(f) = parent {
                    Form::step(t, f, if k == "n" { None } else { step })?
                } else {
                    Form::flow(t, if k == "n" { None } else { Some(t.flow(id)?) })?
                });
            }
            "r" => {
                self.form = Some(Form::start(
                    t,
                    parent.map(|f| f.id.as_str()).unwrap_or(id),
                    "",
                )?)
            }
            "x" => {
                let mut updated = t.clone();
                let what = if let Some(f) = parent {
                    let m = updated
                        .flows
                        .iter_mut()
                        .find(|p| p.id == f.id)
                        .ok_or("未找到流程。")?;
                    m.steps.retain(|s| s.id != id);
                    "移除步骤"
                } else {
                    updated.flows.retain(|f| f.id != id);
                    "移除流程"
                };
                updated.validate()?;
                self.form = Some(Form::confirm(
                    self,
                    what,
                    "已有任务继续使用原配置。",
                    Action::SaveTeam { team: updated },
                ));
            }
            _ => {}
        }
        Ok(())
    }

    fn run_action(&mut self, k: &str, id: &str) -> Result<()> {
        let (r, i) = self.run_step(id)?;
        let s = &r.stages[i];
        let f = &r.flow.steps[i];
        let run = id.to_owned();
        match k {
            "s" => {
                let step = f.id.clone();
                self.board.team(&r.team)?;
                self.team = r.team.clone();
                self.go(Page::Staff(PlanningScope::Checkpoint { run, step }));
            }
            "open" => {
                let mut text = format!(
                    "{}\n\n{}\n前置  {}\n{}",
                    r.goal,
                    f.instruction,
                    pages::chain(&r.flow, f),
                    s.problem
                );
                let checks = r.input_checks(f);
                if !checks.is_empty() {
                    text.push_str(&format!("\n验收清单\n• {}\n", checks.join("\n• ")));
                }
                if let Some(ticket) = &s.ticket {
                    text.push_str(&format!(
                        "\n项目 {}  ·  {ticket}\n{}\nF6 查看接单与核对详情",
                        f.project,
                        f.checks.join("\n")
                    ));
                }
                if let Some(d) = s.output() {
                    text.push_str(&format!(
                        "\n\n{}  ·  v{}  ·  {} tokens\n\n{}",
                        d.author,
                        d.attempt,
                        d.tokens,
                        d.content()
                    ));
                }
                text.push_str("\n\n── 动态 ──\n");
                for e in r.events.iter().filter(|e| e.step == s.id) {
                    text.push_str(&format!("• {}\n", e.note));
                }
                self.go(Page::Document(f.name.clone(), text));
            }
            "y" => {
                if s.phase != Phase::Review {
                    return Err("当前步骤无需确认。".into());
                }
                if s.output().is_some_and(|d| d.decision == "revise") {
                    return Err("评审提出修改意见。按 b 退回，或 e 写入定稿。".into());
                }
                let checks = r.input_checks(f);
                let mut note = "按 Enter 确认当前版本并允许下游继续。".to_owned();
                if !checks.is_empty() {
                    note.push_str(&format!(
                        "验收清单共 {} 项，Esc 后按 Enter 可查看全文。\n{}",
                        checks.len(),
                        checks.join("\n")
                    ));
                }
                self.form = Some(Form::confirm(
                    self,
                    &format!("通过「{}」", f.name),
                    note,
                    Action::Review {
                        run,
                        step: s.id.clone(),
                        approve: true,
                        feedback: String::new(),
                        target: String::new(),
                        edited: None,
                    },
                ));
            }
            "e" | "b" => self.form = Some(Form::review(r, i, k == "e")?),
            "r" => self.form = Some(Form::retry(r, i)?),
            "p" => {
                self.apply(Action::Pause {
                    run,
                    paused: !r.paused,
                })?;
            }
            "x" => {
                self.form = Some(
                    if matches!(r.status(), Status::Cancelled | Status::Completed) {
                        Form::confirm(
                            self,
                            "删除任务及所有版本",
                            "项目现场的 Work 与验收记录不受影响。",
                            Action::DeleteRun { run },
                        )
                    } else {
                        Form::confirm(
                            self,
                            "停止后续工作",
                            "取消待接单的派工。已接单的任务须在现场停止。",
                            Action::Cancel { run },
                        )
                    },
                );
            }
            _ => {}
        }
        Ok(())
    }
}

impl Ui {
    pub(super) async fn model_command(&mut self, args: &str) -> Result<()> {
        let (action, arg) = args.split_once(' ').unwrap_or((args, ""));
        match action {
            "info" => self.model_info(arg.trim()),
            "" | "refresh" => {
                self.refresh_models(action == "refresh", arg.trim())?;
                if self.page != Page::Models {
                    self.go(Page::Models);
                    if let Some(active) = self.session.model() {
                        self.selected = format!("{}/{}", active.provider, active.id);
                        self.sync_selection();
                    }
                }
                Ok(())
            }
            _ => self.select_model(args).await,
        }
    }

    pub(super) fn effort_command(&mut self, key: &str) -> Result<()> {
        if self.client.busy() {
            return Err("请等当前对话完成后再调整推理强度。".into());
        }
        if !self.session.supports_thinking() {
            return Err("当前模型不支持调整推理强度。".into());
        }
        if key.is_empty() {
            self.go(Page::Effort);
            if let Some((level, _)) = model_catalog::effort_options(&self.session)
                .into_iter()
                .find(|(_, current)| *current)
            {
                self.selected = level;
            }
        } else {
            self.message = model_catalog::set_effort(&self.session, key)?;
        }
        Ok(())
    }

    fn refresh_models(&mut self, force: bool, provider: &str) -> Result<()> {
        if force && self.client.busy() {
            return Err("请等当前对话完成后再刷新模型配置。".into());
        }
        self.catalog
            .start(self.session.model_runtime(), force, provider)?;
        if force {
            self.message = "正在刷新模型目录…".into();
        }
        Ok(())
    }

    fn model_info(&mut self, id: &str) -> Result<()> {
        let text = model_catalog::details(&self.session, id)?;
        self.go(Page::Document("模型详情".into(), text));
        Ok(())
    }

    async fn select_model(&mut self, id: &str) -> Result<()> {
        if self.client.busy() {
            return Err("请等当前对话完成后再切换。".into());
        }
        let model = model_catalog::lookup(&self.session, id)?;
        let key = format!("{}/{}", model.provider, model.id);
        self.session
            .set_model(model, Default::default())
            .await
            .map_err(|e| e.to_string())?;
        self.message = format!("已切换至 {key}");
        Ok(())
    }
}
