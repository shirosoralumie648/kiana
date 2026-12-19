use super::*;
mod actions;

impl Ui {
    pub(super) async fn key(&mut self, k: &str) -> Result<()> {
        let is = |name| matches_key(k, name);
        if is("ctrl+d") {
            self.quit = true;
            return Ok(());
        }
        if self.search.is_some() {
            return self.history_key(k);
        }
        if is("ctrl+c") {
            if !self.stop_reply() {
                self.quit = true;
            }
            return Ok(());
        }
        if (is("enter") || is("tab") || is("ctrl+s")) && self.rejected_input() {
            return Err(Editor::TOO_LONG.into());
        }
        if self.form.is_some() {
            return self.form_key(k);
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
        if is("ctrl+p") || is("alt+k") {
            self.pick = 0;
            self.cmd = Some(Editor::new("/"));
            return Ok(());
        }
        if is("ctrl+g") || is("f9") {
            return self.focus_next();
        }
        if is("ctrl+f") && !self.page.chat() && !self.items().is_empty() {
            self.find = Some((Editor::default(), self.selected.clone()));
            return Ok(());
        }
        if self.page.chat() && (is("tab") || is("down") || is("up")) && self.complete_recipient(k) {
            return Ok(());
        }
        if is("escape") {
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
            self.go(Page::Help);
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
            if is("enter") {
                return self.send().await;
            }
            self.edit_chat(k);
            return Ok(());
        }
        self.list_key(k).await
    }

    fn navigate(&mut self, k: &str) -> bool {
        let is = |name| matches_key(k, name);
        if is("tab") || is("shift+tab") {
            let delta = if is("tab") { 1 } else { ROOTS.len() - 1 };
            self.root(ROOTS[(self.page.group() + delta) % ROOTS.len()].clone());
            return true;
        }
        for (i, page) in ROOTS.iter().enumerate() {
            if matches_key(k, &format!("f{}", i + 1)) {
                if *page == Page::Projects
                    && let Page::Ticket(id) = &self.page
                {
                    let id = id.clone();
                    self.go(Page::Projects);
                    self.selected = id;
                    return true;
                }
                if *page == Page::Projects
                    && let Page::Run(id) = &self.page
                    && let Ok((r, i)) = self.run_step(id)
                    && let Some(ticket) = r.stages[i].ticket.clone()
                {
                    self.go(Page::Projects);
                    self.selected = ticket;
                    return true;
                }
                self.root(page.clone());
                return true;
            }
        }
        if is("f8") {
            self.go(Page::Help);
            return true;
        }
        false
    }

    async fn list_key(&mut self, k: &str) -> Result<()> {
        let is = |name| matches_key(k, name);
        if is("up") || is("down") || is("home") || is("end") {
            let list = self.items();
            if list.is_empty() {
                self.offset = if is("home") {
                    0
                } else if is("end") {
                    self.max_offset
                } else if is("down") {
                    self.offset.saturating_add(1).min(self.max_offset)
                } else {
                    self.offset.saturating_sub(1)
                };
                return Ok(());
            }
            let n = list.len();
            let old = list
                .iter()
                .position(|i| i.key == self.selected)
                .unwrap_or_default();
            let pos = if is("home") {
                0
            } else if is("end") {
                n - 1
            } else if is("up") {
                (old + n - 1) % n
            } else {
                (old + 1) % n
            };
            self.offset = 0;
            self.max_offset = usize::MAX;
            self.selected = list[pos].key.clone();
            return Ok(());
        }
        if is("left") {
            self.previous();
            return Ok(());
        }
        let key = if is("enter") || is("right") {
            "open".into()
        } else {
            kiana_tui::keys::decode_printable_key(k)
                .unwrap_or_else(|| k.to_owned())
                .to_ascii_lowercase()
        };
        self.action(&key).await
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

    fn mention(&self, name: &str) -> Result<Page> {
        if matches!(name, "管家" | "Kiana") {
            return Ok(Page::Home);
        }
        let t = self.team()?;
        if name == "团队助理" || name == "pm" {
            return Ok(Page::Thread("pm".into()));
        }
        let p = t
            .roles
            .iter()
            .find(|p| p.name == name || p.id == name)
            .ok_or("没有这位成员。请在 F5 查看当前团队。")?;
        Ok(Page::Thread(p.id.clone()))
    }

    fn address<'a>(&self, raw: &'a str) -> Result<(Page, &'a str)> {
        // A display name may contain spaces. Prefer the longest exact recipient.
        if let Ok(t) = self.team()
            && let Some(member) = t
                .roles
                .iter()
                .filter(|p| {
                    raw.strip_prefix(&p.name).is_some_and(|tail| {
                        tail.is_empty() || tail.starts_with(char::is_whitespace)
                    })
                })
                .max_by_key(|p| p.name.len())
        {
            return Ok((
                Page::Thread(member.id.clone()),
                raw[member.name.len()..].trim(),
            ));
        }
        let (name, text) = raw.split_once(char::is_whitespace).unwrap_or((raw, ""));
        Ok((self.mention(name)?, text.trim()))
    }
    async fn send(&mut self) -> Result<()> {
        let key = self.draft_key();
        let input = self.draft().text.trim().to_owned();
        if input.is_empty() {
            return Ok(());
        }
        if self.route_team(&input)? {
            self.drafts.remove(&key);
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
            self.send_home(text, input.starts_with('@'))?;
        }
        self.drafts.remove(&key);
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
            return Err("请先打开 PMP 组队或 Sub-PM 分工。".into());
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

    fn settings_command(&mut self, args: &str) -> Result<()> {
        let text = crate::product::settings(&self.session.settings_manager(), args)?;
        self.go(Page::Document("设置".into(), text));
        Ok(())
    }

    pub(super) async fn command(&mut self, raw: &str) -> Result<()> {
        let line = raw.trim_start_matches(['/', ':']).trim();
        let (cmd, args) = line.split_once(char::is_whitespace).unwrap_or((line, ""));
        let args = args.trim();
        crate::product::slash(&self.session.settings_manager(), cmd);
        match cmd {
            "home" | "pm" => self.root(Page::Home),
            "next" => self.focus_next()?,
            "approvals" => self.approvals.open(args)?,
            "progress" => self.root(Page::Progress),
            "dispatch" => self.open_card(None, None)?,
            "board" | "tasks" => self.root(Page::Tasks),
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
            "help" | "" => self.go(Page::Help),
            "model" => self.model_command(args).await?,
            "settings" => self.settings_command(args)?,
            "effort" => self.effort_command(args)?,
            "web" => self.web(args).await?,
            "runtime" if args.is_empty() || args == "--json" => {
                let flags = if args.is_empty() {
                    "--runtime"
                } else {
                    "--runtime --json"
                };
                let text = readonly_commands::execute_named(&self.session, "status", flags)
                    .ok_or("暂时无法读取运行配置。")??;
                self.go(Page::Document("运行配置".into(), text));
            }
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
                if !matches!(
                    op,
                    "team"
                        | "agenda"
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
                        | "runs"
                ) {
                    return Err(
                        "当前为个人 Work 首页。其他会话命令请用 kiana work --classic。".into(),
                    );
                }
                let text = Box::pin(kiana_session::panel_commands::execute_work(
                    &self.session,
                    args,
                ))
                .await?;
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
