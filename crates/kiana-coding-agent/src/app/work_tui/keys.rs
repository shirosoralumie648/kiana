use super::*;
use crate::terminal_ui::shortcuts::{self, Action as Chat};
mod actions;
mod navigate;

impl Ui {
    fn show_help(&mut self) {
        self.help = Some(crate::terminal_ui::help::Help::localized(true, self.locale));
    }

    pub(super) async fn key(&mut self, k: &str) -> Result<()> {
        let previous = self.quit_confirmation.take();
        if let Some(help) = &mut self.help {
            if help.key(k) {
                self.help = None;
            }
            return Ok(());
        }
        let is = |name| matches_key(k, name);
        if self.nav.link.as_ref().is_some_and(|link| link.confirm(k)) {
            return Ok(());
        }
        if self.ultra.visible() {
            Box::pin(self.ultra.key(k)).await;
            return Ok(());
        }
        if is("ctrl+d") {
            self.request_exit();
            return Ok(());
        }
        if self.search.is_some() {
            return self.history_key(k);
        }
        if shortcuts::resolve(k) == Some(Chat::ClearOrQuit) {
            if self.form.is_some() || self.find.is_some() || self.cmd.is_some() {
                self.form = None;
                self.find = None;
                self.cmd = None;
            } else if self.page.chat() && !self.draft().text.is_empty() {
                self.clear_home_draft();
                self.offset = 0;
                self.pick = 0;
            } else if previous.is_some_and(|at| at.elapsed() < Duration::from_secs(2)) {
                self.quit = true;
            } else {
                self.quit_confirmation = Some(Instant::now());
            }
            return Ok(());
        }
        if (is("enter") || is("tab") || is("ctrl+s")) && self.rejected_input() {
            return Err(Editor::TOO_LONG.into());
        }
        if self.form.is_some() {
            return self.form_key(k).await;
        }
        if self.find.is_some() {
            self.find_key(k);
            return Ok(());
        }
        if self.cmd.is_some() {
            if let Some(text) = self.palette_key(k) {
                self.command(&text).await?
            }
            return Ok(());
        }
        if !self.page.chat()
            && self.page != Page::Dispatch
            && let Some(pasted) = Editor::paste_body(k)
            && pasted.starts_with(['/', ':'])
            && !pasted.contains(['\r', '\n'])
        {
            let mut cmd = Editor::default();
            cmd.key(k);
            self.pick = 0;
            self.cmd = Some(cmd);
            return Ok(());
        }
        if let Some(result) = self.brief_answer_key(k) {
            return result;
        }
        self.page_key(k).await
    }

    pub(super) async fn page_key_default(&mut self, k: &str) -> Result<()> {
        let is = |name| matches_key(k, name);
        let action = shortcuts::resolve(k);
        if action == Some(Chat::Conversations) {
            self.conversations();
            return Ok(());
        }
        if action == Some(Chat::Permissions) {
            return self.cycle_permission();
        }
        if self.change_section(k) {
            return Ok(());
        }
        if self.page == Page::Dispatch
            && !(is("up")
                || is("down")
                || is("pageUp")
                || is("pageDown")
                || is("home")
                || is("end"))
        {
            if self.navigate(k) {
                return Ok(());
            }
            return self.card_key(k).await;
        }
        if self.page.chat()
            && let Some(outcome) = self.chat_shortcut(k)
        {
            return outcome;
        }
        if self.home_ready() && self.form.is_none() {
            if is("down") || is("up") {
                self.step_shortcut(is("down"));
                return Ok(());
            }
            if let Some(command) = self.shortcut.take() {
                if is("escape") {
                    return Ok(());
                }
                if is("enter") {
                    if self.shortcuts().iter().any(|item| item.command == command) {
                        return self.command(command).await;
                    }
                    return Err("工作台已更新，请重新选择。".into());
                }
            }
        }
        if action == Some(Chat::Commands) {
            self.pick = 0;
            self.cmd = Some(Editor::new("/"));
            return Ok(());
        }
        if is("f9") {
            return self.focus_next();
        }
        if is("ctrl+f") && !self.page.chat() && !self.items().is_empty() {
            self.find = Some((Editor::default(), self.selected.clone()));
            return Ok(());
        }
        if self.page.chat() && (is("tab") || is("down") || is("up")) && self.complete_recipient(k) {
            return Ok(());
        }
        if action == Some(Chat::CompleteOrQueue)
            && self.page == Page::Home
            && self.pending.is_some()
        {
            let text = self.draft().text.trim().to_owned();
            if !text.is_empty() {
                self.send_home(&text, text.starts_with('@'), true)?;
                self.clear_home_draft();
                self.offset = 0;
            }
            return Ok(());
        }
        if action == Some(Chat::Cancel) {
            self.previous();
            return Ok(());
        }
        if self.navigate(k) {
            return Ok(());
        }
        if is("pageUp") || is("pageDown") {
            let back = is("pageUp") == self.page.chat();
            self.offset = if back {
                self.offset.saturating_add(6).min(self.max_offset)
            } else {
                self.offset.saturating_sub(6)
            };
            return Ok(());
        }
        if k == "?" && (!self.page.chat() || self.draft().text.is_empty()) {
            self.show_help();
            return Ok(());
        }
        if matches!(k, "/" | ":") && (!self.page.chat() || self.draft().text.is_empty()) {
            self.pick = 0;
            self.cmd = Some(Editor::new(k));
            return Ok(());
        }
        if is("ctrl+n") {
            self.go(Page::Design(true));
            return Ok(());
        }
        if self.page.chat() {
            if is("enter") && self.draft().expand_paste() {
                self.offset = 0;
                return Ok(());
            }
            if action == Some(Chat::Send) {
                return self.send().await;
            }
            self.edit_chat(k);
            return Ok(());
        }
        self.list_key(k).await
    }

    fn talk(&mut self, p: Page, input: &str) -> Result<()> {
        if self.model().is_none() {
            return Err("请先用 /model 选择模型。".into());
        }
        let (team, role, configure) = self.thread_for(&p);
        if role.is_empty() {
            return Err("请选择成员。".into());
        }
        let command = match &p {
            Page::Staff(scope) => Action::Staff {
                team,
                scope: scope.clone(),
                input: input.into(),
            },
            _ => Action::Talk {
                team,
                role,
                input: input.into(),
                configure,
            },
        };
        self.apply(command)?;
        if self.page != p {
            self.go(p);
        }
        self.offset = 0;
        Ok(())
    }

    // A qualified mention is an explicit context switch. Resolve both
    // names against one board revision. Never fall through to the PM on
    // an unknown or ambiguous recipient, even when the text begins with /.
    fn route_team(&mut self, input: &str) -> Result<bool> {
        let Some(recipient) = input.strip_prefix('@') else {
            return Ok(false);
        };
        let mut candidates = vec![];
        let mut qualified = false;
        for t in &self.board.teams {
            let Some(rest) = recipient
                .strip_prefix(&t.name)
                .and_then(|x| x.strip_prefix('/'))
            else {
                continue;
            };
            qualified = true;
            for (name, id) in t
                .roles
                .iter()
                .map(|r| (r.name.as_str(), r.id.as_str()))
                .chain([("团队助理", "pm"), ("pm", "pm")])
            {
                if let Some(tail) = rest.strip_prefix(name)
                    && (tail.is_empty() || tail.starts_with(char::is_whitespace))
                {
                    candidates.push((t.id.clone(), id.to_owned(), tail.trim()));
                }
            }
        }
        let Some((team, role, text)) = candidates.pop() else {
            if qualified {
                return Err("该团队没有这位成员。请检查团队和成员名称。".into());
            }
            return Ok(false);
        };
        if !candidates.is_empty() || self.address(recipient).is_ok() {
            return Err("有多个匹配的收件人。请用 F7 选择团队，再在 F5 选择成员。".into());
        }
        if !text.is_empty() {
            if self.model().is_none() {
                return Err("请先用 /model 选择模型。".into());
            }
            self.apply(Action::Talk {
                team: team.clone(),
                role: role.clone(),
                input: text.into(),
                configure: false,
            })?;
        }
        if team != self.team {
            self.team = team;
            self.root(Page::Home);
        }
        let page = Page::Thread(role);
        if self.page != page {
            self.go(page)
        }
        Ok(true)
    }

    async fn send(&mut self) -> Result<()> {
        let key = self.draft_key();
        let Some((input, editing)) = self.edit_send_input(&key) else {
            return Ok(());
        };
        if editing {
            return self.save_queued_edit(&key, &input);
        }
        if self.route_team(&input)? {
            self.finish_send_draft(&key, editing);
            self.offset = 0;
            return Ok(());
        }
        let (page, text) = if let Some(address) = input.strip_prefix('@') {
            self.address(address)?
        } else {
            (self.page.clone(), input.as_str())
        };
        if text.is_empty() {
            self.go(page);
        } else if !input.starts_with('@') && text.starts_with(['/', ':']) {
            self.command(text).await?;
        } else if page != Page::Home {
            self.talk(page, text)?;
        } else if PMP_REQUESTS.iter().any(|s| text.starts_with(s)) {
            self.talk(Page::Staff(PlanningScope::Create), text)?;
        } else if ["组建团队", "帮我组建", "新建团队", "创建团队", "帮我组个"]
            .iter()
            .any(|k| text.starts_with(k))
        {
            self.talk(Page::Design(true), text)?;
        } else if ["请团队", "让团队", "交给团队", "请团队助理"]
            .iter()
            .any(|prefix| text.starts_with(prefix))
            || self.team().is_ok_and(|t| {
                text.starts_with(&format!("请{}", t.name))
                    || text.starts_with(&format!("让{}", t.name))
            })
        {
            let target = if self.team.is_empty() {
                Page::Design(true)
            } else {
                Page::Thread("pm".into())
            };
            self.talk(target, text)?;
        } else {
            self.send_home(text, input.starts_with('@'), false)?;
        }
        self.finish_send_draft(&key, editing);
        self.offset = 0;
        Ok(())
    }

    fn use_suggestion(&mut self, cmd: &str) -> Result<()> {
        let t = self
            .active_turns()
            .last()
            .copied()
            .ok_or("此会话中暂无建议。")?;
        if cmd == "adopt" {
            let plan = t.proposal.as_ref().ok_or("暂无待确认的团队建议。")?;
            if t.planning.is_some() {
                self.board.staffing_preview(t)?;
            }
            self.form = Some(Form::confirm(
                self,
                if t.planning.is_some() {
                    "保存 PMP 分工"
                } else if t.role == "pm" {
                    "采用团队方案"
                } else {
                    "采用成员带教建议"
                },
                format!(
                    "{} · {} 位成员 · {} 个流程。只更新配置，不启动任务。",
                    plan.name,
                    plan.roles.len(),
                    plan.flows.len()
                ),
                Action::ApplyProposal {
                    turn: t.id.clone(),
                    flow: String::new(),
                    goal: String::new(),
                },
            ));
        } else {
            let s = t.suggestion.as_ref().ok_or("暂无待运行的建议。")?;
            self.form = Some(if s.flow.is_empty() {
                Form::assign(self.team()?, &s.role, &s.goal)?
            } else {
                Form::start(self.team()?, &s.flow, &s.goal)?
            });
        }
        Ok(())
    }
    fn refine_staffing(&mut self, args: &str) -> Result<()> {
        if !matches!(
            self.page,
            Page::Staff(PlanningScope::Create | PlanningScope::Package { .. })
        ) {
            return Err("请先打开按交付组队或 Sub-PM 分工。".into());
        }
        if args.is_empty() {
            return Err("例如 /refine 由编辑汇总，保留原验收标准。".into());
        }
        if self.model().is_none() {
            return Err("请先用 /model 选择模型。".into());
        }
        let turn = self
            .active_turns()
            .last()
            .filter(|t| t.state == TurnState::Done)
            .ok_or("最新一轮没有可补充的分工，请先发送完整要求。")?
            .id
            .clone();
        self.apply(Action::RefineStaff {
            turn,
            input: args.into(),
        })?;
        self.offset = 0;
        Ok(())
    }

    fn open_staffing(&mut self, args: &str) -> Result<()> {
        let page = Page::Staff(PlanningScope::Create);
        match args {
            "skills" => self.go(Page::Document("管理技能".into(), pmp_guide())),
            "" => self.go(page),
            _ if self.model().is_none() => {
                self.go(page);
                if self.draft().text.is_empty() {
                    *self.draft() = Editor::new(args);
                }
                return Err("请先用 /model 选择模型，或输入 /flat 手动分工。".into());
            }
            _ => self.talk(page, args)?,
        }
        Ok(())
    }

    fn show_runtime(&mut self, args: &str) -> Result<()> {
        let flags = if args.is_empty() {
            "--runtime"
        } else {
            "--runtime --json"
        };
        let text = readonly_commands::execute_named(&self.session, "status", flags)
            .ok_or("暂时无法读取运行配置。")??;
        self.go(Page::Document("运行配置".into(), text));
        Ok(())
    }

    fn settings_command(&mut self, args: &str) -> Result<()> {
        let text = crate::product::settings(&self.session.settings_manager(), args)?;
        self.go(Page::Document("设置".into(), text));
        Ok(())
    }

    pub(super) async fn command(&mut self, raw: &str) -> Result<()> {
        let line = raw.trim_start_matches(['/', ':']).trim();
        let (cmd, args) = line.split_once(char::is_whitespace).unwrap_or((line, ""));
        let args = args.trim();
        if self.route(cmd, args, raw) {
            return Ok(());
        }
        crate::product::slash(&self.session.settings_manager(), cmd);
        match cmd {
            "home" | "pm" => self.root(Page::Home),
            "answer" => self.open_answer_excerpt(args)?,
            "next" => self.focus_next()?,
            "approvals" => self.approvals.open(args)?,
            "progress" => self.root(Page::Progress),
            "ultra" => Box::pin(self.compare(args, None)).await?,
            "dispatch" => self.open_card(None, None)?,
            "board" | "tasks" => self.tasks_command(cmd, args).await?,
            "files" | "artifacts" => self.root(Page::Files),
            "people" | "members" => self.root(Page::People),
            "flows" => self.root(Page::Flows),
            "teams" | "team" => self.root(Page::Teams),
            "projects" => self.root(Page::Projects),
            "owners" => {
                self.board.responsibilities(args)?;
                self.root(Page::Owners(args.into()));
            }
            "flat" => self.form = Some(Form::flat()),
            "pmp" => self.open_staffing(args)?,
            "refine" => self.refine_staffing(args)?,
            "help" | "hotkeys" | "?" | "" => self.show_help(),
            "model" if args.split_whitespace().next() == Some("info") => {
                let text = model_catalog::details(
                    &self.session,
                    args.strip_prefix("info").unwrap_or("").trim(),
                )?;
                self.go(Page::Document("模型详情".into(), text));
            }
            "model" | "permissions" | "effort" => Box::pin(self.preferences(cmd, args)).await?,
            "settings" if args.is_empty() => Box::pin(self.preferences(cmd, args)).await?,
            "settings" => self.settings_command(args)?,
            "web" => self.web(args).await?,
            "runtime" if args.is_empty() || args == "--json" => self.show_runtime(args)?,
            "quit" | "exit" => self.quit = true,
            "new" | "design" => {
                let p = Page::Design(cmd == "new" || self.team.is_empty());
                if args.is_empty() {
                    self.go(p);
                } else {
                    self.talk(p, args)?;
                }
            }
            "ask" | "teach" => {
                let (mut p, text) = self.address(args)?;
                if cmd == "teach" {
                    p = match p {
                        Page::Thread(id) if id != "pm" => Page::Teach(id),
                        _ => return Err("请在 /teach 后指定成员名。".into()),
                    };
                }
                if text.is_empty() {
                    self.go(p);
                } else {
                    self.talk(p, text)?;
                }
            }
            "adopt" | "launch" => self.use_suggestion(cmd)?,
            "history" => return self.open_history(args),
            "stop" => {
                if let Some(t) = self.active_turns().last().copied() {
                    self.apply(Action::CancelTurn { turn: t.id.clone() })?;
                } else if self.page == Page::Home {
                    self.stop_reply();
                }
            }
            "work" => {
                if self.client.busy() {
                    return Err("管家正在回复，请稍候。".into());
                }
                let op = args.split_whitespace().next().unwrap_or_default();
                if !desk_work_operation(op) {
                    return Err(
                        "当前为个人 Work 首页。其他会话命令请用 kiana work --classic。".into(),
                    );
                }
                let words: Vec<_> = args.split_whitespace().collect();
                match words.as_slice() {
                    ["pr-open" | "pr-dismiss" | "pr-notices", args @ ..] => {
                        return self.pr_notice_command(op, args);
                    }
                    ["unlock", ticket] => return self.open_named_unlock(ticket),
                    ["unlock", ..] => return Err("用法 /work unlock <工单编号>".into()),
                    ["portfolio"] => return self.open_project_brief(None),
                    ["portfolio", target] => return self.open_project_brief(Some(target)),
                    ["profile", "answer", selection] => return self.answer_brief(selection),
                    _ => {}
                }
                let text = Box::pin(kiana_session::panel_commands::execute_work(
                    &self.session,
                    args,
                ))
                .await?;
                self.after_work_operation(op);
                self.go(Page::Document(format!("Work   /   {op}"), text));
                self.refresh()?;
            }
            _ => {
                let text = readonly_commands::execute_named(&self.session, cmd, args)
                    .ok_or("没有这条指令。按 F8 查看帮助。")??;
                self.go(Page::Document(cmd.to_owned(), text));
            }
        }
        Ok(())
    }
}

fn desk_work_operation(op: &str) -> bool {
    pr_watches::is_operation(op)
        || matches!(
            op,
            "team"
                | "agenda"
                | "unlock"
                | "watch"
                | "unwatch"
                | "watches"
                | "observe"
                | "paired"
                | "plan-note"
                | "requirement"
                | "profile"
                | "personal"
                | "portfolio"
                | "incoming"
                | "outbox"
                | "timeline"
                | "brief"
                | "share"
                | "share-result"
                | "receive"
                | "offer"
                | "list"
                | "bench"
                | "status"
                | "approvals"
                | "memory"
                | "skills"
                | "set-budget"
                | "unprotect"
                | "runs"
        )
}
