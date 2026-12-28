use super::*;
use crate::terminal_ui::{
    footer::{self, StatusItem},
    style::*,
};
use kiana_tui::text::visible_width;

mod context;

impl Ui {
    fn head(&self, w: usize) -> String {
        let t = self.theme;
        let mut brand = self.brand();
        if self.work {
            if let Some(id) = self.session.work_engine().active_work() {
                brand.push_str(&t.ink(Peach, &format!("  #{}", id.0)));
            } else if w > 46 {
                brand.push_str(&t.ink(Hint, &format!("  {}", self.session.work_pm_label())))
            }
        }
        let label = self
            .session
            .session_name()
            .filter(|v| !v.trim().is_empty())
            .unwrap_or_else(|| {
                if w > 74 {
                    format!("v{}", env!("CARGO_PKG_VERSION"))
                } else {
                    self.folder()
                }
            });
        let label = t.ink(Text, &clip(&label, (w / 3).max(8)));
        let path = if w > 74 {
            let home = std::env::var("HOME").unwrap_or_default();
            let path = self
                .cwd
                .strip_prefix(&home)
                .filter(|s| !home.is_empty() && s.starts_with('/'))
                .map(|s| format!("~{s}"))
                .unwrap_or_else(|| self.cwd.clone());
            t.ink(Hint, &clip(&path, w / 3))
        } else {
            String::new()
        };
        if w > 38 {
            brand.push_str(&format!("  {}  {label}", t.ink(Rule, "/")))
        }
        pair(&brand, &path, w)
    }
    fn splash(&self, w: usize, h: usize, hits: &mut Hits<Target>) -> Vec<String> {
        let t = self.theme;
        let mut out = vec![];
        let mut controls = Hits::new(w, h);
        if w >= 52 && h >= 12 {
            let word = [
                "██   ▟█▀  ▀▀                          ",
                "██ ▟█▀    ██   ▄███▄   ██▄██▄   ▄███▄ ",
                "████▄     ██   ▄▄▄██   ██▀ ██   ▄▄▄██ ",
                "██ ▀██▄   ██  ██  ██   ██  ██  ██  ██ ",
                "██   ▀██  ██  ▀███▀█   ██  ██  ▀███▀█ ",
            ];
            let star = [
                "    ▄    ",
                "   ▟█▙   ",
                "◀███████▶",
                "   ▜█▛   ",
                "    ▀    ",
            ];
            for (i, line) in word.iter().enumerate() {
                let icon = if i == 0 {
                    format!("{}{}", t.ink(Mint, "    ▄   "), t.ink(Peach, "●"))
                } else {
                    t.ink(Mint, star[i])
                };
                out.push(center(&format!("{icon}   {}", t.ink(Strong, line)), w));
            }
            out.push(String::new());
        }
        let no_model = readonly_commands::selected_model_id(&self.session).is_none();
        let title = if self.work {
            "native.agent.prompt_work"
        } else if no_model {
            "native.agent.prompt_no_model"
        } else {
            "native.agent.prompt_project"
        };
        out.push(center(&t.ink(Strong, &self.locale.text(title)), w));
        if h > 4 {
            out.push(String::new());
            let mut actions = if no_model {
                vec![("/model", "选择模型"), ("/runtime", "检查配置")]
            } else if self.work {
                vec![("/work", "列出工作"), ("/work home", "回到管家")]
            } else {
                vec![
                    ("/plan", "native.agent.plan"),
                    ("/model", "native.agent.model"),
                    ("/status", "native.agent.status"),
                ]
            };
            if !self.work && w >= 76 && self.session.session_file().is_some() {
                actions.push(("/resume", "native.agent.sessions"));
            }
            if self.local_project && w >= 95 {
                actions.push(("/diff", "native.agent.diff"));
            }
            let items = actions
                .iter()
                .map(|(key, label)| {
                    let text = if label.starts_with("native.") {
                        self.locale.text(label)
                    } else {
                        (*label).to_owned()
                    };
                    t.key(key, &text)
                })
                .collect::<Vec<_>>();
            if w >= 56 {
                let line = items.join("     ");
                let mut x = w.saturating_sub(visible_width(&line)) / 2;
                for (item, (cmd, _)) in items.iter().zip(actions) {
                    let n = visible_width(item);
                    controls.row(x, out.len(), n, Target::Command(cmd));
                    x += n + 5;
                }
                out.push(center(&line, w))
            } else {
                for (item, (cmd, _)) in items.iter().zip(actions) {
                    let n = visible_width(item);
                    controls.row(w.saturating_sub(n) / 2, out.len(), n, Target::Command(cmd));
                    out.push(center(item, w))
                }
            }
        }
        if no_model && h >= 11 {
            out.push(String::new());
            out.push(center(
                &t.ink(Hint, "用 /model 添加上游，或用 /login 配置已有渠道"),
                w,
            ));
        }
        if let Some(source) = self.environment_source() {
            out.push(center(&t.ink(Hint, &source), w));
        }
        let start = h.saturating_sub(out.len()) / 2;
        hits.place(0, start, controls);
        let mut lines = vec![String::new(); start];
        lines.extend(out.into_iter().take(h));
        lines
    }
    fn compact_shell(&self, cols: usize, rows: usize) -> bool {
        let Some(link) = &self.nav.link else {
            return false;
        };
        let compact = rows <= 25 && crate::terminal_ui::shell::chrome_enabled((cols, rows + 1));
        let caption = if compact {
            format!(
                "Kiana Agent · {} · v{}",
                self.folder(),
                env!("CARGO_PKG_VERSION")
            )
        } else {
            String::new()
        };
        link.agent_caption(caption);
        compact
    }

    pub(super) fn footer_status(&self) -> Vec<StatusItem> {
        let mut status = footer::session_status(self.locale, &self.session);
        if self.ultra_mode {
            status.push(StatusItem::new(
                self.locale.text("native.ultra_on"),
                Peach,
                "/ultra",
            ));
        }
        if let Some(item) = self.goal_status_item() {
            status.push(item);
        }
        if self.phone_connected() {
            status.push(StatusItem::new("手机已连接".into(), Peach, "/phone"));
        }
        let pending = self.approvals.cards.len() + self.dialogs.len();
        if pending > 0 {
            status.push(StatusItem::new(
                self.locale
                    .format("native.needs", &[("count", &pending.to_string())]),
                Peach,
                "/approvals",
            ));
        }
        if self.manager.failures > 0 {
            status.push(StatusItem::new(
                self.locale.format(
                    "native.mcp_failed",
                    &[("count", &self.manager.failures.to_string())],
                ),
                Peach,
                "/mcp",
            ));
        } else if let Some((caption, warn)) = self.context_caption() {
            status.push(StatusItem::new(
                caption.clone(),
                if *warn { Peach } else { Hint },
                "/context",
            ));
        }
        status
    }

    fn hint(&self, w: usize, hits: &mut Hits<Target>, y: usize, mouse_enabled: bool) -> String {
        let t = self.theme;
        if let Some(picker) = self.picker {
            let keys = match picker {
                _ if w < 21 => "Enter  Esc",
                Picker::Panel(super::Panel::Memory) => self.review.hint(),
                Picker::Panel(super::Panel::Authorize) => self.authorization_hint(),
                Picker::Resources if self.manager.form() => "Enter 下一步   Esc 取消",
                Picker::Resources => "↑↓ 选择   Enter 确认   Esc 返回",
                Picker::Skills => "Ctrl+T 开关   Ctrl+O 位置   Enter 选择   Esc 返回",
                Picker::Permissions if w >= 49 => "↑↓ 选择   Tab 保存范围   Enter 确认   Esc 返回",
                Picker::Models if !self.work => self.model_hint(w),
                Picker::Permissions => "↑↓ 选择  Enter 确认",
                Picker::Sessions | Picker::Fork if w >= 37 && self.events.active() => {
                    "↑↓ 浏览   本轮结束后可切换   Esc 返回"
                }
                Picker::Sessions if self.sessions.renaming.is_some() => "Enter 保存名称   Esc 取消",
                Picker::Sessions if w >= 43 => "↑↓ 选择后 r 改名   Enter 恢复会话   Esc 返回",
                Picker::Sessions if w >= 32 => "r 改名  Enter 恢复会话  Esc 返回",
                Picker::Fork if w >= 37 => "↑↓ 选择   Enter 创建分支   Esc 返回",
                Picker::Sessions | Picker::Fork => "Enter 确认  Esc 返回",
                Picker::Files if self.preview_active() => {
                    "↑↓ 定位  Shift+↑↓ 选行  Enter 引用  Tab 列表  Esc 返回"
                }
                Picker::Files if w >= 56 => {
                    "↑↓ 选择   Tab 预览   Enter 插入或打开   退格 上级   Esc 返回"
                }
                Picker::Files => "Tab 预览  Enter 选择  Esc 返回",
                _ if w >= 45 => "↑↓ 选择   Tab 补全   Enter 确认   Esc 返回",
                _ if w < 30 => "Enter 确认  Esc 返回",
                _ => "↑↓ 选择  Enter 确认  Esc 返回",
            };
            let localized = match (picker, self.locale) {
                (Picker::Models, Locale::English) => Some("native.agent.model_keys"),
                (Picker::Sessions, Locale::English) => Some("native.agent.session_keys"),
                (Picker::Panel(super::Panel::Settings), _) => Some("native.agent.settings_keys"),
                _ => None,
            }
            .map(|key| self.locale.text(key));
            let mut shortcuts = footer::Shortcut::from_row(localized.as_deref().unwrap_or(keys));
            if shortcuts.is_empty() || (picker == Picker::Models && w < 38 && localized.is_none()) {
                hits.shortcuts(0, y, keys, pointer::shortcut);
                return t.ink(Hint, keys);
            }
            if let Some(i) = shortcuts.iter().position(footer::Shortcut::is_escape) {
                let back = shortcuts.remove(i);
                shortcuts.insert(0, back);
            }
            let status = if picker == Picker::Permissions {
                let mode = self.session.permission_mode();
                let (symbol, ink) = permission_badge(mode);
                vec![StatusItem::new(
                    format!("{symbol} {}", self.locale.permission(mode)),
                    ink,
                    "permissions",
                )]
            } else {
                vec![]
            };
            return footer::draw(
                t,
                (w, y),
                hits,
                &shortcuts,
                status,
                pointer::shortcut,
                |_| None,
            );
        }
        if self.bash.running.is_some() {
            return self.bash_running_hint(w, hits, y);
        }
        if self.bash.mode {
            return self.bash_hint(w, hits, y);
        }
        if self.feed.focused() || self.scroll > 0 {
            return self.reading_hint(w, hits, y);
        }
        if self.local_project && self.draft.reference().is_some() {
            return self.path_hint(w, hits, y);
        }
        if self.events.active() {
            return self.running_hint(w, hits, y);
        }
        self.composer_shortcuts(w, hits, y, mouse_enabled)
    }
    fn compose(&self, w: usize, rows: usize) -> menu::Composer {
        let t = self.theme;
        let bash_placeholder = self.bash.mode.then(|| self.bash_placeholder());
        let (editor, prompt, placeholder) = match self.picker {
            Some(Picker::Panel(super::Panel::Memory)) => {
                (&self.query, "›", self.review.placeholder())
            }
            Some(Picker::Panel(super::Panel::Authorize)) => (&self.query, "›", "授权输入已隐藏"),
            Some(Picker::Panel(super::Panel::Key)) => (&self.query, "›", "粘贴密钥，Enter 保存"),
            Some(Picker::Resources) if self.manager.form() => {
                (&self.query, "›", self.manager.title())
            }
            Some(Picker::Sessions) if self.sessions.renaming.is_some() => {
                (&self.query, "›", "输入会话名称")
            }
            Some(Picker::Actions) => (&self.query, "/", "native.agent.actions"),
            Some(_) => (&self.query, "›", "native.agent.filter"),
            None if self.bash.mode => (
                &self.draft,
                "!",
                bash_placeholder.as_deref().unwrap_or_default(),
            ),
            None => (
                &self.draft,
                "›",
                if self.events.active() {
                    if w < 42 {
                        "Enter 追加，Tab 排队…"
                    } else {
                        "补充要求按 Enter，下一轮再做按 Tab…"
                    }
                } else if self.work {
                    if w < 29 {
                        "告诉管家你的目标…"
                    } else {
                        "告诉管家你想完成什么…"
                    }
                } else if !self.local_project || w < 34 {
                    "native.agent.prompt"
                } else if w < 56 {
                    "native.agent.prompt_file"
                } else {
                    "native.agent.prompt_full"
                },
            ),
        };
        let localized = placeholder
            .starts_with("native.")
            .then(|| self.locale.text(placeholder));
        let accent = if self.picker.is_none() && !self.bash.mode {
            permission_badge(self.session.permission_mode()).1
        } else {
            Mint
        };
        menu::compose_accented(
            t,
            editor,
            prompt,
            localized.as_deref().unwrap_or(placeholder),
            w,
            if rows < 15 && (!self.queue.is_empty() || self.stash.is_some()) {
                (rows / 4).max(1)
            } else {
                rows.saturating_sub(6).clamp(1, rows.max(1) / 3 + 1)
            },
            rows > 25 && self.picker.is_none(),
            accent,
        )
    }

    fn context_rows(&self, w: usize, rows: usize, room: usize) -> (Vec<String>, Hits<Target>) {
        let t = self.theme;
        let mut before = vec![];
        before.extend(self.follower_banner(w));
        let mut menu_hits = Hits::new(w, rows);
        // Keep controls in place while a notice is visible.
        if let Some(prompt) = &self.image_prompt {
            before.push(t.ink(Peach, &clip(&prompt.hint(), w)));
        } else if !self.notice.is_empty() && rows >= 6 {
            before.push(t.ink(Peach, &clip(&self.notice, w)));
        }
        if self.interruption.is_some() && self.picker.is_none() && rows >= 7 {
            self.recovery_actions(w, &mut before, &mut menu_hits);
        } else if self.picker.is_none() && rows >= 7 {
            self.idle_actions(w, &mut before, &mut menu_hits);
        }
        if rows >= 14
            && self.picker.is_none()
            && let Some(line) = self.feed.extension_lines().next()
        {
            if w >= 10 {
                menu_hits.row(w - 7, before.len(), 7, Target::Command("/status"));
            }
            before.push(pair(
                &t.ink(Blue, &clip(&line, w.saturating_sub(10))),
                &t.ink(Hint, "/status"),
                w,
            ));
        }
        if !self.images.is_empty() && rows > 9 {
            let label = self.image_label();
            if self.picker.is_none() {
                let x = visible_width(&label);
                if x + 12 <= w {
                    menu_hits.row(x, before.len(), 12, Target::Command("/detach"));
                }
            }
            before.push(t.ink(Blue, &format!("{label}/detach 移除")));
        }
        if self.picker.is_none() && rows >= 9 && self.interruption.is_none() {
            let pending = self.events.pending_questions();
            for (index, question) in pending.iter().enumerate() {
                if before.len() + 1 >= room {
                    break;
                }
                let text = format!(
                    "待回答 {} 个问题：{} · {} · 点击回答",
                    pending.len(),
                    question.header,
                    question.question
                );
                menu_hits.row(0, before.len(), w, Target::PendingQuestion(index));
                before.push(t.ink(Peach, &clip(&text, w)));
            }
            let candidates = self.path_cap(rows);
            self.queue.paint(
                self.stash.as_ref(),
                t,
                &mut menu_hits,
                &mut before,
                room.saturating_sub(2 + candidates),
                Target::Compose,
            );
            let cap = candidates.min(room.saturating_sub(before.len() + 1).max(1));
            self.path_rows(w, cap, &mut before, &mut menu_hits);
        }
        (before, menu_hits)
    }

    pub(super) fn render(&mut self, cols: usize, rows: usize, mouse_enabled: bool) -> String {
        self.feed.model_text_only = self.session.model().is_some_and(|m| {
            !m.input
                .contains(&kiana_ai::types::ModelInputModality::Image)
        });
        let t = self.theme;
        if self.exit_prompt.is_some() {
            return self.exit_prompt_frame(cols, rows);
        }
        if let Some(frame) = self.approvals.frame(t, cols, rows) {
            return frame;
        }
        let pending = self.dialogs.len();
        if let Some(req) = self.dialogs.front_mut() {
            let context =
                self.feed
                    .approval_context(t, cols.saturating_sub(1), rows.saturating_sub(12));
            return req.render_into(t, cols, rows, pending, &mut self.hits, context);
        }
        if let Some(help) = &self.help {
            return t.frame(
                &help.render(t, cols.saturating_sub(1), rows),
                cols,
                rows,
                None,
            );
        }
        if let Some(frame) = self.ultra.frame(t, cols, rows, &mut self.hits, Target::Key) {
            return frame;
        }
        if let Some(wizard) = &self.upstream {
            return wizard.frame(t, cols, rows, &mut self.hits);
        }
        if let Some(draft) = self.init.as_mut() {
            return draft.frame(t, cols, rows, &self.notice, &mut self.hits);
        }
        if let Some(draft) = self.setup_github.as_mut() {
            return draft.frame(t, cols, rows, &self.notice, &mut self.hits);
        }
        if self.model_quote_pending() {
            return self.model_quote_frame(cols, rows);
        }
        if self.selection.confirming() {
            return self.bypass_frame(cols, rows);
        }
        if self.picker != Some(Picker::Files)
            && let Some(frame) = self.render_diff(cols, rows, mouse_enabled)
        {
            return frame;
        }
        if let Some(frame) = self.plan_or_side_frame(t, cols, rows) {
            return frame;
        }
        if let Some(frame) = self.phone_frame(t, cols, rows) {
            return frame;
        }
        // Preview is local to this frame. Esc needs no saved-theme rollback.
        let current = self.theme;
        if self.picker == Some(Picker::Panel(super::Panel::Theme))
            && let Some(name) = self.choices().get(self.selected).map(|c| c.id.clone())
        {
            self.theme = Theme::from_setting(Some(&name));
        }
        let frame = self.render_chat(cols, rows, mouse_enabled);
        self.theme = current;
        frame
    }

    fn render_chat(&mut self, cols: usize, rows: usize, mouse_enabled: bool) -> String {
        let t = self.theme;
        let inset = usize::from(cols >= 28) + usize::from(cols >= 74);
        let w = cols.saturating_sub(2 * inset + 1).max(2);
        let mut hits = Hits::new(w, rows);
        let mut lines = Vec::new();
        let compact = self.compact_shell(cols, rows);
        let authorization = self.picker == Some(Picker::Panel(super::Panel::Authorize));
        if rows >= 5 && !compact && (!authorization || rows >= 10) {
            if self.picker.is_none() {
                hits.row(
                    0,
                    0,
                    visible_width(&self.brand()),
                    Target::Command("/status"),
                );
            }
            lines.push(self.head(w))
        }
        if rows > 25 {
            lines.push(t.rule(w))
        }
        let input = self.compose(w, rows);
        if self.picker.is_none() {
            self.wrap = input.wrap;
        }
        let space = rows.saturating_sub(lines.len() + input.lines.len() + 2);
        let (mut before, mut menu_hits) = self.context_rows(w, rows, space);
        if authorization && rows < 10 {
            before.clear();
        }
        if let Some(picker) = self.picker {
            hits.wheel(0, 0, w, rows, Target::Picker);
            before.extend(self.picker_lines(
                picker,
                w,
                picker::capacity(picker, rows, lines.len() + input.lines.len() + before.len()),
                &mut menu_hits,
                before.len(),
            ));
        }
        let mut bottom = vec![];
        if rows >= 4 {
            bottom.push(if rows < 6 && !self.notice.is_empty() {
                t.ink(Peach, &clip(&self.notice, w))
            } else {
                self.hint(w, &mut hits, rows - 1, mouse_enabled)
            })
        }
        let room =
            rows.saturating_sub(lines.len() + before.len() + input.lines.len() + bottom.len());
        self.page = room.saturating_sub(2).max(1);
        if self.feed.empty() && self.picker.is_none() {
            let mut splash_hits = Hits::new(w, room);
            let top = lines.len();
            lines.extend(self.splash(w, room, &mut splash_hits));
            hits.place(0, top, splash_hits);
        } else if !self.feed.empty() {
            if self.picker.is_none() {
                hits.wheel(0, 0, w, rows, Target::Transcript)
            }
            let blank = usize::from(rows > 25 && room >= 8);
            let h = room.saturating_sub(2 * blank);
            let log = self.feed.viewport(t, w, h, &mut self.scroll);
            if blank > 0 {
                lines.push(String::new())
            }
            if self.picker.is_none() {
                for (y, id) in log.tools {
                    hits.row(0, lines.len() + y, w, Target::Tool(id, y));
                }
            }
            lines.extend(log.lines);
        }
        lines.resize(
            rows.saturating_sub(before.len() + input.lines.len() + bottom.len()),
            String::new(),
        );
        hits.place(0, lines.len(), menu_hits);
        lines.extend(before);
        input.targets(&mut hits, lines.len(), w, Target::Input);
        if self.picker.is_none() && !self.work && !self.bash.mode {
            let (commands, files) = if self.locale == Locale::English {
                ("/ for commands", "@ for files")
            } else {
                ("/ 查看命令", "@ 引用文件")
            };
            input.link(&mut hits, lines.len(), commands, Target::Key("\x10"));
            input.link(&mut hits, lines.len(), files, Target::Key("\x14"));
        }
        let cursor = (inset + input.cursor.0, lines.len() + input.cursor.1);
        lines.extend(input.lines);
        lines.extend(bottom);
        let pad = " ".repeat(inset);
        for line in &mut lines {
            line.insert_str(0, &pad)
        }
        self.hits.place(inset, 0, hits);
        t.frame(&lines, cols, rows, Some(cursor))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn title_follows_state_and_can_be_disabled() {
        assert_eq!(
            Locale::Chinese.agent_title(true, true, true, 2).as_deref(),
            Some("Kiana · 等你确认")
        );
        assert_eq!(
            Locale::Chinese.agent_title(true, false, true, 0).as_deref(),
            Some("Kiana · 在做")
        );
        assert_eq!(
            Locale::Chinese.agent_title(true, false, true, 2).as_deref(),
            Some("Kiana · 在做 · 2 分钟")
        );
        assert_eq!(
            Locale::Chinese
                .agent_title(true, false, false, 2)
                .as_deref(),
            Some("Kiana · 做完了")
        );
        assert_eq!(Locale::Chinese.agent_title(false, true, true, 2), None);
        assert_eq!(
            Locale::English.agent_title(true, false, true, 2).as_deref(),
            Some("Kiana · Working · 2 min")
        );
    }
}
