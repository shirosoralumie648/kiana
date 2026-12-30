//! Action pickers share filtering, keyboard navigation and hit testing.
//! Every mutation is revalidated by the component that owns the resource.
use super::*;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Panel {
    Rewind,
    Restore,
    Login,
    LoginMethod,
    Authorize,
    AccountSelect,
    Logout,
    Remove,
    Key,
    Memory,
    Trust,
    Hooks,
    Scopes,
    Theme,
    Tree,
    Settings,
}

impl Panel {
    pub(super) fn title(self) -> &'static str {
        match self {
            Self::Hooks => "钩子  ·  Enter 切换总开关 / 同意待批准的钩子",
            Self::Scopes => "本会话模型范围  ·  Enter 切换",
            Self::Theme => "主题  ·  ↑↓ 预览  Enter 保存  Esc 取消",
            Self::Settings => "设置  ·  ↑↓ 选择  ←→ / Enter 修改  Esc 关闭",
            Self::Tree => "会话树  ·  选择问题切回对应分支  ·  不修改磁盘文件",
            Self::Trust => "选择项目信任范围  ·  信任后可执行项目扩展",
            Self::Memory => "检查其他记忆",
            Self::Login => "登录渠道",
            Self::LoginMethod => "登录方式",
            Self::Authorize => "账号授权",
            Self::AccountSelect => "选择要授权的账号",
            Self::Logout => "退出渠道",
            Self::Remove => "移除凭据",
            Self::Key => "输入 API 密钥  ·  内容隐藏",
            Self::Rewind => "回退到问题之前  ·  最近的在前",
            Self::Restore => "选择回退范围  ·  保留手动修改",
        }
    }
}

impl Ui {
    pub(super) fn open_panel(&mut self, panel: Panel, rows: Vec<Choice>) {
        self.pick(Picker::Panel(panel));
        self.picker_rows = rows;
    }

    pub(super) async fn panel_item(&mut self, rpc: &mut Rpc, panel: Panel) -> Result<(), String> {
        let id = self
            .choices()
            .get(self.selected)
            .ok_or("没有匹配项。按 Esc 返回。")?
            .id
            .clone();
        if id == "cancel" && matches!(panel, Panel::Remove | Panel::Trust) {
            self.close_picker();
            return Ok(());
        }
        match panel {
            Panel::Theme => self.set_theme(&id).await,
            Panel::Tree => self.tree_point(id).await,
            Panel::Hooks => {
                self.notice = self.toggle_hook(&id).await?;
                self.picker_rows = self.hook_rows();
                Ok(())
            }
            Panel::Scopes => {
                self.notice = self.toggle_scope(&id).await?;
                self.picker_rows = self.scope_rows();
                Ok(())
            }
            Panel::Trust => self.trust_choice(rpc, &id).await,
            Panel::Login | Panel::Logout => self.provider_choice(panel == Panel::Logout, &id),
            Panel::Remove => self.logout_provider().await,
            Panel::LoginMethod => self.login_choice(&id),
            Panel::AccountSelect => self.choose_account(&id),
            Panel::Authorize => Ok(()),
            Panel::Key | Panel::Settings | Panel::Memory => Ok(()),
            Panel::Rewind => self.choose_point(rpc, &id).await,
            Panel::Restore => self.restore_point(rpc, &id).await,
        }
    }
}

impl Ui {
    pub(super) async fn theme_menu(&mut self, name: &str) -> Result<(), String> {
        let settings = self.local_settings()?;
        if !name.is_empty() {
            return self.set_theme(name).await;
        }
        let current = settings.get_theme().unwrap_or_else(|| "system".into());
        let rows: Vec<_> = kiana_tui::theme::theme::get_available_themes()
            .into_iter()
            .map(|id| Choice::new(&id, &id, if id == current { "✓ 当前" } else { "" }))
            .collect();
        let selected = rows.iter().position(|r| r.id == current).unwrap_or(0);
        self.open_panel(Panel::Theme, rows);
        self.selected = selected;
        Ok(())
    }

    async fn set_theme(&mut self, id: &str) -> Result<(), String> {
        let settings = self.local_settings()?;
        if !kiana_tui::theme::theme::get_available_themes()
            .iter()
            .any(|name| name == id)
        {
            return Err("主题不存在，请用 /theme 选择。".into());
        }
        let result = kiana_tui::theme::theme::set_theme(id, false);
        if !result.success {
            return Err(result.error.unwrap_or_else(|| "加载主题失败。".into()));
        }
        settings.set_theme(id.to_owned());
        settings.flush().await;
        self.theme = Theme::from_setting(Some(id));
        self.close_picker();
        self.notice = format!("已保存主题 · {id}");
        Ok(())
    }

    pub(super) fn tree_menu(&mut self, args: &str) -> Result<(), String> {
        self.can_switch()?;
        let manager = self.session.session_manager();
        let active: HashSet<_> = manager
            .get_branch(None)
            .iter()
            .map(|e| e.id().to_owned())
            .collect();
        let rows = self
            .session
            .get_user_messages_for_forking()
            .into_iter()
            .rev()
            .map(|(id, text)| {
                let branch = if active.contains(&id) {
                    "当前分支"
                } else {
                    "其他分支"
                };
                Choice::new(&id, &text, &format!("{branch}  ·  {id}"))
            })
            .collect();
        self.open_panel(Panel::Tree, rows);
        self.query = Editor::new(args);
        Ok(())
    }

    async fn tree_point(&mut self, id: String) -> Result<(), String> {
        self.can_switch()?;
        if !self.draft.text.is_empty() || !self.queue.is_empty() || !self.images.is_empty() {
            return Err("请先暂存草稿、处理队列和附件，再切换分支。".into());
        }
        let old = self.scope();
        let result = self
            .session
            .navigate_tree(id, Default::default())
            .await
            .map_err(|e| e.to_string())?;
        if result.cancelled || result.aborted == Some(true) {
            return Err("已取消分支切换。".into());
        }
        self.close_picker();
        self.reset_conversation(old);
        if let Some(text) = result.editor_text {
            self.draft = Editor::new(text);
        }
        self.context_percent.take();
        self.notice = "已切换分支，项目文件保持原状。".into();
        Ok(())
    }
}
