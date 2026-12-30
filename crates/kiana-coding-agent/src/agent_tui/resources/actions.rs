//! All commands run on the session's LocalSet. Keep polling RPC while the
//! browser callback or the MCP redirect prompt is pending.
use super::*;

fn transport(input: &str) -> Result<Value, String> {
    if input.starts_with("http://") || input.starts_with("https://") {
        let url = url::Url::parse(input).map_err(|e| e.to_string())?;
        if !url.username().is_empty()
            || url.password().is_some()
            || url.query().is_some()
            || url.fragment().is_some()
        {
            return Err("URL 不接受凭据、查询参数或片段，请用独立认证配置。".into());
        }
        return Ok(json!({"url":input,"exposure":"direct"}));
    }
    let words = if input.starts_with('[') {
        serde_json::from_str::<Vec<String>>(input).map_err(|e| format!("参数数组无效 · {e}"))?
    } else {
        if input.contains(['\'', '"']) || input.contains("://") {
            return Err("只接受 HTTP(S) 或本地程序。含引号的参数请用 JSON 数组。".into());
        }
        input.split_whitespace().map(str::to_owned).collect()
    };
    let (cmd, args) = words
        .split_first()
        .filter(|(s, _)| !s.is_empty())
        .ok_or("请输入启动程序。")?;
    Ok(json!({"command":cmd,"args":args,"exposure":"direct"}))
}

impl Ui {
    pub(in crate::agent_tui) fn selected_skill(
        &self,
        choice: &Choice,
    ) -> Result<&SkillRow, String> {
        choice
            .id
            .parse::<usize>()
            .ok()
            .and_then(|i| self.manager.data.skills.get(i))
            .ok_or_else(|| "请选择一个技能。".into())
    }

    fn resource_page(&mut self, page: Page) {
        self.manager.page = page;
        self.pick(Picker::Resources);
    }

    fn mcp_menu(&mut self) {
        if let Some(panel) = host::mcp_panel(&self.session) {
            let ctx = self.session.extension_runner().create_command_context();
            if let Err(error) = panel.refresh_project_configuration(ctx.as_ref()) {
                self.notice = kiana_core::redact::redact(&error, &[]);
            }
        }
        self.manager.data = host::inventory(&self.session);
        self.resource_page(Page::Servers);
    }

    pub(in crate::agent_tui) fn mcp_command(&mut self, args: &str) -> Result<(), String> {
        let mut parts = args.split_whitespace();
        let Some(action) = parts.next() else {
            self.mcp_menu();
            return Ok(());
        };
        let name = match (action, parts.next(), parts.next()) {
            ("reconnect" | "login", Some(name), None) => name,
            _ => return Err("用法：/mcp、/mcp reconnect 服务器名、/mcp login 服务器名。".into()),
        };
        self.idle()?;
        let data = host::mcp_status(&self.session);
        if !data.available {
            return Err("MCP 未启用。".into());
        }
        let server = data
            .servers
            .iter()
            .find(|server| server.name == name)
            .ok_or("找不到指定的 MCP 服务器。")?;
        let choice = Manager::server_actions(server)
            .into_iter()
            .find(|choice| choice.id == action)
            .ok_or("此服务器当前无法执行该操作。")?;
        self.manager.data.mcp = data;
        self.manager.server = name.into();
        self.resource_page(Page::Server);
        self.resource_action(&choice)
    }

    fn review_project_mcp(&mut self, name: &str, automatic: bool) -> Result<(), String> {
        let panel = host::mcp_panel(&self.session).ok_or("MCP 未启用。")?;
        let review = panel
            .approval_details(name)
            .ok_or("此服务器无法批准或已经变化。")?;
        self.manager.reviewed.insert(review.review_id.clone());
        self.manager.server = name.to_owned();
        self.manager.review = Some(review);
        self.manager.review_offset = 0;
        self.manager.review_history.clear();
        self.manager.review_visible.set(0);
        self.manager.automatic = automatic;
        self.resource_page(Page::Approval);
        Ok(())
    }

    fn auto_review_project_mcp(&mut self) -> bool {
        if self.work
            || self.overlay_open()
            || self.idle().is_err()
            || self.account.pending()
            || !self.query.text.is_empty()
            || !self.draft.text.is_empty()
            || self.draft.rejected
            || !self.images.is_empty()
            || !self.references.is_empty()
            || !self.queue.is_empty()
            || self.pending_key.is_some()
            || self.manager.job.is_some()
            || !self.session.settings_manager().is_project_trusted()
        {
            return false;
        }
        let Some(panel) = host::mcp_panel(&self.session) else {
            return false;
        };
        let name = self
            .manager
            .data
            .mcp
            .servers
            .iter()
            .filter(|s| s.state == "pending-approval")
            .find_map(|s| {
                panel
                    .approval_details(&s.name)
                    .filter(|d| d.auto_prompt && !self.manager.reviewed.contains(&d.review_id))
                    .map(|_| s.name.clone())
            });
        name.is_some_and(|name| self.review_project_mcp(&name, true).is_ok())
    }

    fn refresh_mcp(&mut self) -> bool {
        let next = host::mcp_status(&self.session);
        let failures =
            next.errors.len() + next.servers.iter().filter(|s| s.state == "failed").count();
        let mut changed = self.manager.failures != failures;
        if self.manager.data.mcp == next && !changed {
            return false;
        }
        self.manager.failures = failures;
        self.manager.data.mcp = next;
        if self.picker == Some(Picker::Resources)
            && matches!(self.manager.page, Page::Servers | Page::Server)
        {
            let selected = self.choices().get(self.selected).map(|c| c.id.clone());
            self.picker_rows = self.manager.rows();
            self.selected = self
                .choices()
                .iter()
                .position(|c| Some(&c.id) == selected.as_ref())
                .unwrap_or(0);
            changed = true;
        }
        changed
    }

    pub(in crate::agent_tui) async fn poll_resources(&mut self, rpc: &mut Rpc) -> bool {
        if let Some(login) = &mut self.manager.login
            && login.poll()
        {
            return true;
        }
        if !self
            .manager
            .job
            .as_ref()
            .is_some_and(|job| job.is_finished())
        {
            let interval = if self.manager.job.is_some()
                || matches!(self.picker, Some(Picker::Resources | Picker::Skills))
            {
                Duration::from_millis(300)
            } else {
                Duration::from_secs(3)
            };
            if self.manager.last.is_some_and(|at| at.elapsed() < interval) {
                return false;
            }
            self.manager.last = Some(Instant::now());
            let changed = self.refresh_mcp();
            return self.auto_review_project_mcp() || changed;
        }
        self.manager.login = None;
        self.account.key = None;
        self.query = Editor::default();
        let result = self
            .manager
            .job
            .take()
            .unwrap()
            .await
            .unwrap_or_else(|e| Err(e.to_string()));
        let skills =
            self.picker == Some(Picker::Skills) || self.manager.page == Page::ConfirmInstall;
        let succeeded = result.is_ok();
        self.notice = match result {
            Ok(text) => text,
            Err(e) => {
                let msg = kiana_core::redact::redact(&e, &[]);
                self.feed.note(true, &msg);
                msg
            }
        };
        if skills {
            self.context_percent.take();
            match rpc.call(json!({"type":"get_commands"})).await {
                Ok(data) => self.resources = commands::resources(&data),
                Err(e) => self.notice = e.to_string(),
            }
            self.manager.source.clear();
            self.pick(Picker::Skills);
        } else {
            self.refresh_mcp();
            self.manager.address.clear();
            if std::mem::take(&mut self.manager.login_after_approval)
                && succeeded
                && self
                    .manager
                    .current()
                    .is_some_and(|s| s.state == "needs_auth")
            {
                self.resource_page(Page::Server);
                if let Err(error) = self.resource_action(&Choice::new("login", "登录", "")) {
                    self.notice = error;
                }
                return true;
            }
            if std::mem::take(&mut self.manager.automatic) {
                self.close_picker();
                return true;
            }
            self.resource_page(if self.manager.current().is_some() {
                Page::Server
            } else {
                Page::Servers
            });
        }
        true
    }

    fn skill_key(&mut self, choice: &Choice, key: &str) -> Result<bool, String> {
        match choice.id.as_str() {
            "install" => {
                self.idle()?;
                host::can_edit(&self.session)?;
                self.resource_page(Page::Install);
            }
            "error" => {
                self.feed.note(true, &choice.label);
                self.close_picker();
            }
            _ => {
                let row = self.selected_skill(choice)?.clone();
                if matches_key(key, "ctrl+o") {
                    let path = std::path::Path::new(&row.path)
                        .canonicalize()
                        .map_err(|e| e.to_string())?;
                    let dir = if path.is_file() {
                        path.parent().ok_or("找不到技能目录。")?
                    } else {
                        &path
                    };
                    if !dir.is_dir() {
                        return Err("此技能没有本地目录。".into());
                    }
                    self.notice = format!("技能位置 · {}", dir.display());
                    kiana_core::clipboard::open_browser(&dir.to_string_lossy());
                } else if matches_key(key, "ctrl+t") {
                    self.idle()?;
                    let session = self.session.clone();
                    self.manager.job = Some(tokio::task::spawn_local(async move {
                        host::toggle_skill(&session, &row).await?;
                        Ok(format!(
                            "{} · {}",
                            row.name,
                            if row.enabled {
                                "已停用"
                            } else {
                                "已启用"
                            }
                        ))
                    }));
                } else if !row.loaded {
                    return Err("技能未加载，请用 Ctrl+T 切换或检查诊断。".into());
                } else {
                    return Ok(false);
                }
            }
        }
        Ok(true)
    }

    fn form_submit(&mut self) -> Result<(), String> {
        let text = self.query.text.trim().to_owned();
        if text.is_empty() || text.chars().any(char::is_control) || text.len() > 4096 {
            return Err("请输入非空单行，最多 4096 字节。".into());
        }
        match self.manager.page {
            Page::Name => {
                if self.manager.data.mcp.servers.iter().any(|s| s.name == text) {
                    return Err("同名服务器已经存在。".into());
                }
                self.manager.server = text;
                self.resource_page(Page::Transport)
            }
            Page::Transport => {
                transport(&text)?;
                self.manager.address = text;
                self.resource_page(Page::Scope)
            }
            Page::Install => {
                self.manager.source = text;
                self.resource_page(Page::ConfirmInstall)
            }
            _ => {}
        }
        Ok(())
    }

    fn resource_back(&mut self) {
        match self.manager.page {
            Page::Servers => self.close_picker(),
            Page::Approval => {
                self.manager.review = None;
                if std::mem::take(&mut self.manager.automatic) {
                    self.close_picker();
                } else {
                    self.resource_page(Page::Server);
                }
            }
            Page::Install | Page::ConfirmInstall => {
                self.manager.source.clear();
                self.pick(Picker::Skills);
            }
            _ => {
                self.manager.address.clear();
                self.mcp_menu();
            }
        }
    }

    fn resource_action(&mut self, choice: &Choice) -> Result<(), String> {
        if let Some(name) = choice.id.strip_prefix("server:") {
            self.manager.server = name.into();
            self.resource_page(Page::Server);
            return Ok(());
        }
        let action = match choice.id.as_str() {
            "info" => {
                self.notice = choice.label.clone();
                return Ok(());
            }
            "error" => {
                let err = self
                    .manager
                    .current()
                    .and_then(|s| s.error.as_ref())
                    .filter(|_| self.manager.page == Page::Server)
                    .unwrap_or(&choice.label);
                self.feed.note(true, err);
                self.close_picker();
                return Ok(());
            }
            "back" => {
                self.resource_back();
                return Ok(());
            }
            "add" => {
                self.idle()?;
                host::can_edit(&self.session)?;
                self.resource_page(Page::Name);
                return Ok(());
            }
            "project" | "user" => {
                self.manager.project = choice.id == "project";
                if self.manager.project && !self.session.settings_manager().is_project_trusted() {
                    return Err("项目未信任，请先使用 /trust。".into());
                }
                self.resource_page(Page::Confirm);
                return Ok(());
            }
            "review" => {
                let name = self.manager.server.clone();
                self.review_project_mcp(&name, false)?;
                return Ok(());
            }
            "later" => {
                self.resource_back();
                return Ok(());
            }
            "previous" | "next" => {
                if choice.id == "previous" {
                    if let Some(offset) = self.manager.review_history.pop() {
                        self.manager.review_offset = offset;
                    }
                } else {
                    let visible = self.manager.review_visible.get();
                    let total = self.manager.review_text().chars().count();
                    if visible > 0 && self.manager.review_offset + visible < total {
                        self.manager.review_history.push(self.manager.review_offset);
                        self.manager.review_offset += visible;
                    }
                }
                self.manager.review_visible.set(0);
                return Ok(());
            }
            "allow" | "deny" => {
                let visible = self.manager.review_visible.get();
                if choice.id == "allow"
                    && (visible == 0
                        || self.manager.review_offset + visible
                            < self.manager.review_text().chars().count())
                {
                    return Err("请放大窗口并查看完整连接内容后再决定。".into());
                }
                self.idle()?;
                host::can_edit(&self.session)?;
                let review = self
                    .manager
                    .review
                    .take()
                    .ok_or("审批内容已失效，请重新核对。")?;
                self.manager.login_after_approval = choice.id == "allow";
                Some(Action::ProjectApproval {
                    review,
                    allow: choice.id == "allow",
                })
            }
            "revoke" => {
                self.idle()?;
                host::can_edit(&self.session)?;
                Some(Action::RevokeProjectApproval)
            }
            "pause" => Some(Action::Pause),
            "resume" => Some(Action::Resume),
            "reconnect" => Some(Action::Reconnect),
            "login" => {
                self.idle()?;
                host::can_edit(&self.session)?;
                let (login, action) = login::Login::start();
                self.manager.login = Some(login);
                self.query = Editor::default();
                Some(action)
            }
            "logout" => Some(Action::Logout),
            "confirm" => None,
            _ => return Err("选择已失效。".into()),
        };
        self.run_resource_action(action)
    }

    fn run_resource_action(&mut self, action: Option<Action>) -> Result<(), String> {
        self.idle()?;
        let session = self.session.clone();
        if self.manager.page == Page::ConfirmInstall {
            let source = self.manager.source.clone();
            self.manager.job = Some(tokio::task::spawn_local(async move {
                host::install(&session, &source).await?;
                Ok("技能包已安装，已刷新当前会话。".into())
            }));
            return Ok(());
        }
        let panel = host::mcp_panel(&session).ok_or("MCP 未启用。")?;
        let name = self.manager.server.clone();
        let address = self.manager.address.clone();
        let project = self.manager.project;
        self.manager.job = Some(tokio::task::spawn_local(async move {
            let ctx = session.extension_runner().create_command_context();
            if let Some(action) = action {
                panel.act(ctx, &name, action).await?;
                Ok(format!("{name} · 操作完成"))
            } else {
                host::can_edit(&session)?;
                panel
                    .add(
                        ctx,
                        &name,
                        transport(&address)?,
                        project,
                        &session.settings_manager().agent_dir(),
                    )
                    .await?;
                Ok(format!("{name} · 已保存"))
            }
        }));
        Ok(())
    }

    pub(in crate::agent_tui) fn resource_key(
        &mut self,
        kind: Picker,
        key: &str,
    ) -> Result<bool, String> {
        let is = |s| matches_key(key, s);
        if let Some(login) = &mut self.manager.login {
            login.key(key, &mut self.account, &mut self.notice)?;
            return Ok(true);
        }
        if self.manager.job.is_some() {
            if is("escape") || is("ctrl+c") {
                self.notice = "正在处理，授权可在弹窗取消。".into()
            }
            return Ok(true);
        }
        if kind == Picker::Resources {
            if is("escape")
                || is("ctrl+c")
                || is("ctrl+p")
                || is("alt+k")
                || is("backspace") && self.query.text.is_empty()
            {
                self.resource_back();
                return Ok(true);
            }
            if self.manager.form() {
                if is("enter") {
                    self.form_submit()?
                } else {
                    self.query.key(key);
                }
                return Ok(true);
            }
        }
        if is("enter") || is("tab") || kind == Picker::Skills && (is("ctrl+t") || is("ctrl+o")) {
            let choice = self
                .choices()
                .get(self.selected)
                .cloned()
                .ok_or("没有匹配项。")?;
            if kind == Picker::Skills {
                return self.skill_key(&choice, key);
            }
            if is("enter") {
                self.resource_action(&choice)?
            }
            return Ok(true);
        }
        Ok(false)
    }
}
