//! Responsive Work desk. Reserve navigation and editing rows first. Use
//! the rest for one focused surface or a list and its live preview.
use super::*;
use crate::terminal_ui::{
    footer::{self, Shortcut, StatusItem},
    menu::{self, Composer},
    prose,
    style::*,
};
use kiana_tui::text::visible_width;
mod body;
mod chrome;
mod dispatch;
mod home;
mod preview;

pub(super) type ReportTarget = (usize, usize, usize, Target);

impl Ui {
    pub(super) fn draw_screen(&mut self, screen: &mut Screen) {
        let (cols, rows) = screen.size();
        let old = std::mem::replace(&mut self.hits, Hits::new(0, 0));
        let pending = self.progress.action
            + self.approvals.cards.len()
            + usize::from(self.session.has_dispatch_card() || self.session.has_private_brief());
        let working = self.pending.is_some()
            || self.client.busy()
            || self.local.busy()
            || self.progress.working > 0;
        if working {
            self.busy_since.get_or_insert_with(Instant::now);
        } else {
            self.busy_since = None;
        }
        let minutes = self
            .busy_since
            .map_or(0, |since| since.elapsed().as_secs() / 60);
        let enabled = self
            .session
            .settings_manager()
            .get_terminal_title_settings()
            .enabled;
        let title = self.locale.work_title(enabled, pending, working, minutes);
        self.sync_session_status(screen, pending, working, minutes, title.as_deref());
        screen.set_title(title.as_deref());
        let changed = self.show_usage_review_frame(screen, cols, rows);
        if changed {
            self.after_brief_paint(cols, rows);
        }
        if changed
            && (old != self.hits
                || self.pending.is_none()
                || self.page != Page::Home
                || self.form.is_some()
                || self.cmd.is_some()
                || self.search.is_some())
        {
            screen.cancel_press();
        }
    }

    fn hints(&self) -> &str {
        if self.form.is_some() {
            return self.form_hints();
        }
        if self.cmd.is_some() {
            return "Enter 执行   ↑↓ 选择   Tab 补全   Esc 取消";
        }
        let editing = self.page.chat()
            && self
                .drafts
                .get(&self.draft_key())
                .is_some_and(|e| !e.text.is_empty());
        match &self.page {
            Page::Home if self.pending.is_some() => {
                "Enter 追加   Tab 排队   Ctrl+S 暂存   Ctrl+R 历史   Esc 停止"
            }
            Page::Home if editing => {
                "Enter 发送   Ctrl+J 换行   Ctrl+S 暂存   Ctrl+R 历史   Ctrl+G 对话   ? 帮助"
            }
            Page::Home => "Enter 发送   Ctrl+J 换行   @ 成员   Ctrl+G 对话   Ctrl+R 历史   ? 帮助",
            Page::Thread(_) | Page::Design(_) | Page::Teach(_) if editing => {
                "Enter 发送   Ctrl+S 暂存   Ctrl+R 历史   /stop 停止   Esc 返回"
            }
            Page::Thread(_) | Page::Design(_) | Page::Teach(_) => {
                "Enter 发送   /stop 停止   Ctrl+R 历史   Esc 返回   F8 帮助"
            }
            Page::Staff(PlanningScope::Checkpoint { .. }) => {
                "Enter 追问   /stop 停止   Esc 回到任务"
            }
            Page::Staff(_) => {
                "Enter 新请求   /refine 补充   /adopt 保存分工   /stop 停止   Esc 返回"
            }
            Page::Owners(_) => "Enter 定位任务步骤   ↑↓ 选择   Esc 返回",
            Page::Dispatch => self.card_hints(),
            Page::Ticket(id) => self.ticket_hints(id),
            Page::Progress => "Enter 详情   R 重试   S 换人   D 完成   L 记录   B 分工   Esc 返回",
            Page::Tasks => "Enter 详情   B 分工与阻塞   F 筛选   A 委派   ↑↓ 选择",
            Page::Teams => {
                "P 按交付组队   M 手动分工   Enter 选择   N 新建   D 设计   E 配置   X 删除"
            }
            Page::Files => "Enter 阅读   C 用产物继续   F7 切换团队",
            Page::Flows => "Enter 步骤   R 运行   N 新建   E 编辑   D 助理设计   X 删除",
            Page::Flow(_) => "S Sub-PM 分工   Enter 详情   R 运行   N 加步骤   E 编辑   X 删除",
            Page::Run(id) => match self.run_step(id).map(|(r, i)| &r.stages[i]) {
                Ok(s) if s.phase == Phase::Project => {
                    "F6 定位工单   S 简报   Enter 详情   P 暂停或恢复   X 停止   Esc 返回"
                }
                Ok(s) if s.phase == Phase::Review && s.ticket.is_some() => {
                    "Y 确认   B 退回   Enter 回执   F6 查看工单   Esc 返回"
                }
                Ok(s)
                    if s.phase == Phase::Review
                        && s.output().is_some_and(|d| d.decision == "revise") =>
                {
                    "Enter 评审意见   B 退回   E 写入定稿   Esc 返回"
                }
                Ok(s) if s.phase == Phase::Review => {
                    "Y 确认   B 退回   Enter 查看   E 编辑后通过   S 简报   Esc 返回"
                }
                Ok(s) if s.phase == Phase::Failed => {
                    "Enter 原因   S 简报   R 重试   X 停止   Esc 返回"
                }
                _ => "Enter 查看   S 简报   ↑↓ 选择   P 暂停或恢复   X 停止或删除   Esc 返回",
            },
            Page::People => {
                "Enter 单聊   T 带教   B 分工   A 委派   N 新建   V 详情   E 配置   K 资料   X 删除"
            }
            Page::Projects if self.local.projects().is_some() => {
                "Enter 详情   A 核对接单或问题   V 现场答复   Esc 返回"
            }
            Page::Projects => "Enter 查看工单与接单命令   ↑↓ 选择   Esc 返回",
            Page::Site(review) => review.hints(),
            Page::Browser => "C 复制链接   X 关闭网页   Esc 隐藏链接",
            _ => "↑↓ 滚动   PgUp/PgDn 翻页   Esc 返回",
        }
    }

    fn placeholder(&self, w: usize) -> String {
        if w < 56 {
            return match &self.page {
                Page::Teach(_) => "补充要求或范例…",
                Page::Staff(PlanningScope::Checkpoint { .. }) => "向 Sub-PM 提问…",
                Page::Staff(_) => "说明交付与验收条件…",
                Page::Design(_) => "描述团队目标…",
                Page::Thread(_) => "发送消息…",
                _ => return self.locale.text("native.work.composer_short"),
            }
            .into();
        }
        match &self.page {
            Page::Teach(_) => "说明需要调整的标准，或提供要记住的范例…",
            Page::Staff(PlanningScope::Checkpoint { .. }) => {
                "问 Sub-PM，谁还在等这项交付，需要我做什么决定？"
            }
            Page::Staff(PlanningScope::Create) => "例如，准备发布简报，列出用户变化和上线风险…",
            Page::Staff(_) => "说明这个工作包还需要哪些独立交付和验收条件…",
            Page::Design(_) => "例如，帮我组建一个负责产品发布的三人团队…",
            Page::Thread(id) if id == "pm" => "交代一件事，或询问团队进展…",
            Page::Thread(_) => "单聊只使用这位成员的资料与近期消息…",
            _ => return self.locale.text("native.work.composer"),
        }
        .into()
    }

    fn compose(&self, w: usize, rows: usize) -> Option<Composer> {
        let t = self.theme;
        let cap = (rows / 4).clamp(1, 7);
        if let Some(search) = &self.search {
            return Some(menu::compose(
                t,
                &search.query,
                "?",
                if search.targets.is_empty() {
                    "查找当前对话的输入"
                } else {
                    "查找管家或成员"
                },
                w,
                cap,
                false,
            ));
        }
        if let Some((e, _)) = &self.find {
            return Some(menu::compose(
                t,
                e,
                "?",
                "搜索标题、说明和状态",
                w,
                cap,
                false,
            ));
        }
        if let Some(e) = &self.cmd {
            return Some(menu::compose(t, e, "›", "输入命令", w, cap, false));
        }
        if let Some(f) = &self.form {
            if f.usage_reviewing() {
                return None;
            }
            let field = &f.fields[f.at];
            if !field.choices.is_empty() {
                let label = format!(
                    "  {}    {}",
                    clip(&field.name, w / 3),
                    clip(&field.label(), w)
                );
                return Some(Composer {
                    wrap: None,
                    placeholder: None,
                    carets: vec![],
                    lines: vec![t.paper(Sheet, &t.ink(Mint, &fill(&label, w)))],
                    cursor: (w, 0),
                });
            }
            return Some(menu::compose(
                t,
                &field.input,
                "›",
                &format!("输入{}", field.name),
                w,
                cap,
                rows >= 22,
            ));
        }
        if self.page.chat() {
            let blank = Editor::default();
            let e = self.drafts.get(&self.draft_key()).unwrap_or(&blank);
            return Some(menu::compose_accented(menu::AccentedCompose {
                theme: t,
                editor: e,
                prompt: "›",
                placeholder: &self.placeholder(w),
                width: w,
                height: cap,
                padded: rows >= 18,
                accent: permission_badge(self.session.permission_mode()).1,
            }));
        }
        None
    }
    fn key_line(
        &self,
        w: usize,
        mention: bool,
        hits: &mut Hits<Target>,
        y: usize,
        mouse_enabled: bool,
    ) -> String {
        let t = self.theme;
        let keys = if self.search.as_ref().is_some_and(|s| !s.targets.is_empty()) {
            "Enter 打开   ↑↓ 选择   Ctrl+G 下一条   Esc 返回"
        } else if self.search.is_some() {
            "Enter 填回   ↑↓ 选择   Ctrl+R 下一条   Esc 返回"
        } else if self.form.is_some() && w < 67 {
            if w < 44 {
                "Enter 确认   Esc 取消"
            } else {
                "Enter 下一项或保存   Ctrl+S 保存   Esc 放弃"
            }
        } else if self.cmd.is_some() && w < 41 {
            "Enter 执行   Esc 取消"
        } else if self.form.is_none()
            && self.cmd.is_none()
            && self.page != Page::Home
            && self.page.chat()
            && w < 55
        {
            "Enter 发送   Esc 返回"
        } else if self.shortcut.is_some() {
            "↑↓ 选择   Enter 打开   Esc 取消   直接输入开始对话"
        } else if self.find.is_some() {
            "↑↓ 选择   Enter 定位   Esc 取消"
        } else if self.home_ready() && self.cmd.is_none() && self.form.is_none() {
            if w < 62 {
                "↑↓ 选择   Enter 打开   / 命令"
            } else {
                "↑↓ 选择   Enter 打开   @ 成员   / 命令   ? 帮助"
            }
        } else if mention {
            "Tab 补全收件人   ↑↓ 选择   Enter 按原文发送"
        } else {
            self.hints()
        };
        let editing = self.search.is_some()
            || self.form.is_some()
            || self.cmd.is_some()
            || self.find.is_some()
            || mention
            || self.shortcut.is_some();
        let mut hints = if editing {
            Shortcut::from_row(keys)
        } else {
            self.primary_shortcuts(mouse_enabled)
                .unwrap_or_else(|| Shortcut::from_row(keys))
        };
        if let Some(i) = hints.iter().position(Shortcut::is_escape) {
            let escape = hints.remove(i);
            hints.insert(0, escape);
        }
        if !editing
            && !self.page.chat()
            && !matches!(
                self.page,
                Page::Document(..)
                    | Page::Browser
                    | Page::Site(_)
                    | Page::Dispatch
                    | Page::Run(_)
                    | Page::Ticket(_)
            )
        {
            hints.insert(
                hints.len().min(3),
                Shortcut::new("Ctrl+F", self.locale.text("native.key.find")),
            );
        }
        let display_status = !editing
            && !matches!(
                self.page,
                Page::Dispatch | Page::Ticket(_) | Page::Run(_) | Page::Site(_)
            );
        let status = if display_status {
            self.footer_status()
        } else {
            vec![]
        };
        footer::draw(t, (w, y), hits, &hints, status, pointer::shortcut, |cmd| {
            Some(Target::Command(cmd))
        })
    }

    fn primary_shortcuts(&self, mouse_enabled: bool) -> Option<Vec<Shortcut<'static>>> {
        let keys: &[(&str, &str)] = match self.page {
            Page::Home if self.pending.is_some() => &[
                ("Esc", "native.key.stop"),
                ("Enter", "native.key.append"),
                ("Tab", "native.key.queue"),
            ],
            Page::Home if self.home_ready() => &[
                ("Enter", "native.key.open"),
                ("?", "native.key.help"),
                ("↑↓", "native.key.choose"),
            ],
            Page::Home => &[
                ("Enter", "native.key.send"),
                ("?", "native.key.help"),
                ("Ctrl+G", "native.key.conversations"),
            ],
            Page::Progress => &[
                ("Enter", "native.key.details"),
                ("F9", "native.key.next"),
                ("Esc", "native.key.back"),
            ],
            Page::Teams => &[
                ("P", "native.work.pmp"),
                ("M", "native.work.assign_manually"),
                ("Enter", "native.key.choose"),
            ],
            _ => return None,
        };
        let mut shortcuts = keys
            .iter()
            .map(|(key, label)| Shortcut::new(key, self.locale.text(label)))
            .collect::<Vec<_>>();
        if self.page == Page::Home {
            let label = if mouse_enabled {
                "native.key.select_text"
            } else {
                "native.key.mouse"
            };
            shortcuts.insert(1, Shortcut::new("Ctrl+\\", self.locale.text(label)));
        }
        Some(shortcuts)
    }

    fn footer_status(&self) -> Vec<StatusItem> {
        let mut status = footer::session_status(self.locale, &self.session);
        let pending = self.progress.action
            + self.approvals.cards.len()
            + usize::from(self.session.has_dispatch_card() || self.session.has_private_brief());
        // 进行中页的“需要你”计数已经放在页面标题里，底部不再重复一份。
        if self.page == Page::Home || (pending > 0 && self.page != Page::Progress) {
            status.push(StatusItem::new(
                self.locale
                    .format("native.needs", &[("count", &pending.to_string())]),
                if pending > 0 { Peach } else { Hint },
                "next",
            ));
        }
        status
    }

    fn alert(&self, w: usize) -> Option<String> {
        let diagnostic = self.office.diagnostic();
        // A timer tick can coincide with a keypress, before the first paint
        // of its result. Keep that result visible until the next user action.
        // Reply completion and project updates can replace `message`.
        // The confirmation must remain visible for as long as Ctrl+C exits.
        let text = if self.quit_confirmation.is_some() {
            "再按一次 Ctrl+C 退出"
        } else if !self.message.is_empty() {
            &self.message
        } else if let Some(reason) = &self.refresh_error {
            reason
        } else {
            diagnostic.as_deref().unwrap_or(&self.local.status)
        };
        (!text.is_empty()).then(|| self.theme.ink(Peach, &clip(&format!("· {text}"), w)))
    }
    fn before_input(
        &self,
        w: usize,
        rows: usize,
        modal: bool,
        prompt_rows: usize,
        header: usize,
    ) -> (Vec<String>, Hits<Target>, bool) {
        let t = self.theme;
        let mut before = Vec::new();
        let choices = if let Some(search) = &self.search {
            search.choices()
        } else if self.cmd.is_some() {
            self.commands()
        } else {
            self.recipients()
        };
        let mention = !modal && !choices.is_empty();
        let mut composer_hits = Hits::new(w, rows);
        if let Some(search) = &self.search
            && rows >= 8
        {
            before.push(t.ink(
                Hint,
                &format!(
                    "{}  ·  {} 条",
                    if search.targets.is_empty() {
                        "输入历史  ·  当前对话"
                    } else {
                        "对话列表  ·  管家和成员"
                    },
                    choices.len()
                ),
            ));
        }
        if rows > 8 && !modal {
            for text in self.reminders.banners() {
                before.push(t.ink(Peach, &clip(&text, w)));
            }
        }
        if rows >= 12 && !modal && self.form.is_none() && self.page == Page::Home {
            self.unlocks.lines(t, w, &mut before, &mut composer_hits);
            self.pr_watches.lines(t, w, &mut before, &mut composer_hits);
        }
        if rows >= 15 && w >= 35 && !modal && self.form.is_none() && self.cmd.is_none() {
            self.brief_prompt
                .lines(t, w, &mut before, &mut composer_hits);
        }
        let start = before.len();
        if !choices.is_empty() || self.search.is_some() {
            let cap = (rows / 4).clamp(1, 7);
            before.extend(menu::choices(t, &choices, self.pick, w, cap));
        } else if self.cmd.is_none()
            && let Some(alert) = self.alert(w)
        {
            before.push(alert)
        } else if prompt_rows == 0 && rows > 10 {
            before.push(t.rule(w))
        }
        if !modal && !mention && self.form.is_none() && self.page.chat() && rows >= 10 {
            let empty = Queue::default();
            let queue = if self.page == Page::Home {
                &self.queue
            } else {
                &empty
            };
            queue.paint(
                self.stashes.get(&self.draft_key()),
                t,
                &mut composer_hits,
                &mut before,
                rows.saturating_sub(header + prompt_rows + 3),
                Target::Compose,
            );
        }
        if !choices.is_empty() {
            composer_hits.choices(
                start,
                self.pick,
                choices.len(),
                before.len() - start,
                Target::Menu,
            );
            composer_hits.wheel(0, 0, w, before.len(), Target::ScrollMenu);
        }
        (before, composer_hits, mention)
    }
    pub(super) fn render(&mut self, cols: usize, rows: usize, mouse_enabled: bool) -> String {
        let t = self.theme;
        if let Some(frame) = self.exit_or_approval_frame(cols, rows) {
            return frame;
        }
        if let Some(help) = &self.help {
            return t.frame(
                &help.render(t, cols.saturating_sub(1), rows),
                cols,
                rows,
                None,
            );
        }
        if let Some(controls) = self.controls.as_mut() {
            return controls.render(cols, rows, mouse_enabled);
        }
        if let Some(frame) = self.ultra.frame(t, cols, rows, &mut self.hits, Target::Key) {
            return frame;
        }
        let inset = if cols < 33 {
            0
        } else if cols < 78 {
            1
        } else {
            2
        };
        let w = cols.saturating_sub(2 * inset + 1).max(2);
        let mut hits = Hits::new(w, rows);
        let mut lines = vec![];
        if rows > 5 {
            lines.push(self.masthead(w, &mut hits));
        }
        if rows > 8 {
            lines.push(self.tabs(w, &mut hits, lines.len()))
        }
        if rows >= 13 {
            lines.push(t.rule(w))
        }
        let modal = self.cmd.is_some() || self.search.is_some();
        if modal || self.form.is_some() || self.find.is_some() {
            hits = Hits::new(w, rows);
        }
        let input = self.compose(w, rows);
        if !modal && self.form.is_none() && self.page.chat() {
            self.wrap = input.as_ref().and_then(|i| i.wrap);
        }
        let prompt_rows = input.as_ref().map_or(0, |v| v.lines.len());
        let (before, composer_hits, mention) =
            self.before_input(w, rows, modal, prompt_rows, lines.len());
        let height =
            rows.saturating_sub(lines.len() + before.len() + prompt_rows + usize::from(rows > 2));
        self.prepare_usage_review(w, height);
        let mut body_hits = Hits::new(w, height);
        let mut body = if let Some(f) = &self.form {
            self.form_body(f, w, height, &mut body_hits)
        } else if self.page.chat() {
            self.chat_layout(w, height, &mut body_hits)
        } else {
            self.page_body(w, height, &mut body_hits)
        };
        if !modal {
            hits.place(0, lines.len(), body_hits);
        }
        body.resize(height, String::new());
        lines.extend(body);
        if modal {
            hits.wheel(0, 0, w, rows, Target::ScrollMenu);
        }
        hits.place(0, lines.len(), composer_hits);
        lines.extend(before);
        let mut cursor = None;
        if let Some(composer) = input {
            if self
                .form
                .as_ref()
                .is_some_and(|f| !f.fields[f.at].choices.is_empty())
            {
                hits.row(0, lines.len(), w, Target::Key("\x1b[C"));
                hits.wheel(0, lines.len(), w, 1, Target::ScrollOptions);
            }
            composer.targets(&mut hits, lines.len(), w, Target::Input);
            if self.page == Page::Home && !modal && self.form.is_none() {
                composer.link(&mut hits, lines.len(), "@成员名", Target::Key("@"));
            }
            if self.shortcut.is_none() && composer.cursor.0 < w {
                cursor = Some((composer.cursor.0 + inset, composer.cursor.1 + lines.len()))
            }
            lines.extend(composer.lines);
        }
        if rows > 2 {
            lines.push(self.key_line(w, mention, &mut hits, lines.len(), mouse_enabled))
        }
        let space = " ".repeat(inset);
        for line in &mut lines {
            line.insert_str(0, &space)
        }
        self.hits = Hits::new(cols.saturating_sub(1), rows);
        self.hits.place(inset, 0, hits);
        t.frame(&lines, cols, rows, cursor)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::terminal_ui::locale::Locale;

    #[test]
    fn work_title_prefers_pending_and_can_be_disabled() {
        assert_eq!(
            Locale::Chinese.work_title(true, 2, true, 3).as_deref(),
            Some("Kiana · 需要你 2")
        );
        assert_eq!(
            Locale::Chinese.work_title(true, 0, true, 2).as_deref(),
            Some("Kiana · 在做 · 2 分钟")
        );
        assert_eq!(
            Locale::Chinese.work_title(true, 0, false, 0).as_deref(),
            Some("Kiana · 做完了")
        );
        assert_eq!(Locale::Chinese.work_title(false, 2, true, 3), None);
        assert_eq!(
            Locale::English.work_title(true, 1, false, 0).as_deref(),
            Some("Kiana · Needs you 1")
        );
    }
}
