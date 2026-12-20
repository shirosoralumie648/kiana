//! Responsive Work desk. Reserve navigation and editing rows first. Use
//! the rest for one focused surface or a list and its live preview.
use super::*;
use crate::terminal_ui::{
    menu::{self, Composer},
    prose,
    style::*,
};
use kiana_tui::text::visible_width;
mod body;
mod dispatch;
mod home;
mod preview;

type ReportTarget = (usize, usize, usize, Target);

impl Ui {
    fn hints(&self) -> &str {
        if self.form.is_some() {
            return "↑↓ 切换字段   ←→ 选项   Enter 下一项或保存   Ctrl+S 保存   Esc 放弃";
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
                "Enter 排队   Ctrl+S 暂存   Ctrl+R 历史   Esc 停止"
            }
            Page::Home if editing => {
                "Enter 发送   Ctrl+J 换行   Ctrl+S 暂存   Ctrl+R 历史   Ctrl+G 跟进   ? 帮助"
            }
            Page::Home => "Enter 发送   Ctrl+J 换行   @ 成员   Ctrl+G 跟进   Ctrl+R 历史   ? 帮助",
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
            Page::Progress => "Enter 详情   ↑↓ 选择   Ctrl+G 需要你   B 分工   Esc 返回",
            Page::Tasks => "Enter 详情   B 分工与阻塞   F 筛选   A 委派   ↑↓ 选择",
            Page::Teams => {
                "P PMP 组队   M 手动分工   Enter 选择   N 新建   D 设计   E 配置   X 删除"
            }
            Page::Files => "Enter 阅读   C 用产物继续   F7 切换团队",
            Page::Flows => "Enter 步骤   R 运行   N 新建   E 编辑   D 助理设计   X 删除",
            Page::Flow(_) => "S Sub-PM 分工   Enter 详情   R 运行   N 加步骤   E 编辑   X 删除",
            Page::Run(id) => match self.run_step(id).map(|(r, i)| &r.stages[i]) {
                Ok(s) if s.phase == Phase::Project => {
                    "F6 定位工单   S 简报   Enter 详情   P 暂停或恢复   X 停止   Esc 返回"
                }
                Ok(s) if s.phase == Phase::Review && s.ticket.is_some() => {
                    "Enter 回执   F6 查看工单   Y 确认   B 退回   Esc 返回"
                }
                Ok(s)
                    if s.phase == Phase::Review
                        && s.output().is_some_and(|d| d.decision == "revise") =>
                {
                    "Enter 评审意见   B 退回   E 写入定稿   Esc 返回"
                }
                Ok(s) if s.phase == Phase::Review => {
                    "Enter 查看   S 简报   Y 确认   B 退回   E 编辑后通过   Esc 返回"
                }
                Ok(s) if s.phase == Phase::Failed => {
                    "Enter 原因   S 简报   R 重试   X 停止   Esc 返回"
                }
                _ => "Enter 查看   S 简报   ↑↓ 选择   P 暂停或恢复   X 停止或删除   Esc 返回",
            },
            Page::People => {
                "Enter 单聊   B 分工   A 委派   N 新建   T 带教   V 详情   E 配置   K 资料   X 删除"
            }
            Page::Effort => "Enter 选择档位   ↑↓ 选择   Esc 返回",
            Page::Models => "Enter 选择模型   V 详情   R 刷新   ↑↓ 选择   Esc 返回",
            Page::Projects if self.local.projects().is_some() => {
                "Enter 详情   A 核对接单或问题   V 现场答复   Esc 返回"
            }
            Page::Projects => "Enter 查看工单与接单命令   ↑↓ 选择   Esc 返回",
            Page::Site(review) => review.hints(),
            Page::Browser => "C 复制链接   X 关闭网页   Esc 隐藏链接",
            _ => "↑↓ 滚动   PgUp/PgDn 翻页   Esc 返回",
        }
    }

    fn placeholder(&self, w: usize) -> &str {
        if w < 56 {
            return match &self.page {
                Page::Teach(_) => "补充要求或范例…",
                Page::Staff(PlanningScope::Checkpoint { .. }) => "向 Sub-PM 提问…",
                Page::Staff(_) => "说明交付与验收条件…",
                Page::Design(_) => "描述团队目标…",
                Page::Thread(_) => "发送消息…",
                _ => "和管家聊聊…",
            };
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
            _ => "和管家聊聊，或 @成员名 发消息…",
        }
    }

    fn masthead(&self, w: usize, hits: &mut Hits<Target>) -> String {
        let t = self.theme;
        let mut left = t.brand("Work");
        let brand = visible_width(&left);
        hits.row(0, 0, brand, pointer::tab(0));
        let group = self
            .team()
            .map(|team| team.name.as_str())
            .unwrap_or("个人工作台");
        if w >= 38 {
            left.push_str(&format!(
                "  {}  {}",
                t.ink(Rule, "/"),
                t.ink(Text, &clip(group, w / 4))
            ));
        }
        hits.row(
            brand + 5,
            0,
            visible_width(&left).saturating_sub(brand + 5),
            pointer::tab(6),
        );
        let mut right = Vec::new();
        let mut actions = vec![];
        if self.browser.is_some() {
            actions.push(Target::Command("web"));
            right.push(t.ink(Peach, "网页已开启"))
        }
        if self.page == Page::Home || self.page == Page::Progress {
            let p = &self.progress;
            let action = p.action + self.approvals.cards.len();
            let summary = if w < 65 {
                format!("需要你 {} · 在做 {}", action, p.working)
            } else {
                format!(
                    "需要你 {} · 在做 {} · 今天交付 {}",
                    action, p.working, p.today
                )
            };
            right.push(t.ink(if action > 0 { Peach } else { Hint }, &summary));
            actions.push(pointer::tab(1));
        } else if self.progress.action + self.approvals.cards.len() > 0 {
            actions.push(Target::Command("next"));
            right.push(t.ink(
                Peach,
                &format!(
                    "{} 需处理",
                    self.progress.action + self.approvals.cards.len()
                ),
            ))
        }
        if self.client.busy() {
            actions.push(pointer::tab(0));
            right.push(t.ink(Mint, "管家正在回复…"))
        }
        let model = self.model().unwrap_or_else(|| "/model 选择模型".into());
        if w > 46 && visible_width(&left) + visible_width(&right.join("   ")) + w / 4 + 6 <= w {
            actions.push(Target::Command("model"));
            right.push(t.ink(Hint, &clip(&model, w / 4)))
        }
        let status = right.join("   ");
        if let Some(mut x) = right_start(&left, &status, w) {
            for (label, action) in right.iter().zip(actions) {
                let n = visible_width(label);
                hits.row(x, 0, n, action);
                x += n + 3;
            }
        }
        pair(&left, &status, w)
    }
    fn tabs(&self, w: usize, hits: &mut Hits<Target>, y: usize) -> String {
        let t = self.theme;
        let active = self.page.group();
        let names = [
            "管家",
            if w >= 80 { "进行中" } else { "进度" },
            "产物",
            "流程",
            "成员",
            "项目",
            "团队",
        ];
        let mut tabs = Vec::new();
        if w < 36 {
            let key = format!("F{} {}", active + 1, TITLES[active]);
            let left = t.chip(&key);
            let right = t.key("Tab", "切换");
            hits.row(0, y, visible_width(&left), pointer::tab(active));
            if let Some(x) = right_start(&left, &right, w) {
                hits.row(x, y, visible_width(&right), Target::Key("\t"));
            }
            return pair(&left, &right, w);
        }
        let gap = if w >= 83 { 2 } else { 1 };
        let mut x = 0;
        for (i, name) in names.iter().enumerate() {
            let key = if w >= 69 {
                format!("F{} {name}", i + 1)
            } else if w < 54 {
                (*name).to_owned()
            } else {
                format!("{}{name}", i + 1)
            };
            let label = if i == active {
                if t == Theme::Plain {
                    format!("[{key}]")
                } else {
                    t.chip(&key)
                }
            } else if w >= 69 {
                t.ink(Hint, &format!(" {key} "))
            } else {
                t.ink(Hint, &key)
            };
            let n = visible_width(&label);
            hits.row(x, y, n, pointer::tab(i));
            x += n + gap;
            tabs.push(label);
        }
        let nav = tabs.join(&" ".repeat(gap));
        let right = t.key("Ctrl+P", "命令");
        if let Some(x) = right_start(&nav, &right, w) {
            hits.row(x, y, visible_width(&right), Target::Key("\x10"));
        }
        pair(&nav, &right, w)
    }
    fn compose(&self, w: usize, rows: usize) -> Option<Composer> {
        let t = self.theme;
        let cap = (rows / 4).clamp(1, 7);
        if let Some(search) = &self.search {
            return Some(menu::compose(
                t,
                &search.query,
                "?",
                "查找当前对话的输入",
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
            return Some(menu::compose(
                t,
                e,
                "›",
                self.placeholder(w),
                w,
                cap,
                rows >= 18,
            ));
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
        let keys = if self.search.is_some() {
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
        // On a narrow screen retain the way out of a form or nested page.
        let mut labels = keys.split("   ").collect::<Vec<_>>();
        while labels.len() > 1 && visible_width(&labels.join("   ")) > w {
            let end = labels.len() - 1;
            let index = end - usize::from(labels[end].starts_with("Esc "));
            labels.remove(index);
        }
        hits.shortcuts(0, y, &labels.join("   "), pointer::shortcut);
        let left = labels
            .iter()
            .map(|label| match label.split_once(' ') {
                Some((key, hint)) => t.key(key, hint),
                None => t.ink(Hint, label),
            })
            .collect::<Vec<_>>()
            .join("   ");
        if self.search.is_some()
            || self.form.is_some()
            || self.cmd.is_some()
            || self.find.is_some()
            || mention
        {
            return left;
        }
        let (right, action) = if !self.page.chat()
            && !matches!(
                self.page,
                Page::Help
                    | Page::Document(..)
                    | Page::Browser
                    | Page::Site(_)
                    | Page::Dispatch
                    | Page::Ticket(_)
            ) {
            (t.key("Ctrl+F", "查找"), Target::Key("\x06"))
        } else if w >= 70 {
            (t.key("Tab", "切换栏目"), Target::Key("\t"))
        } else {
            return left;
        };
        let Some(x) = right_start(&left, &right, w) else {
            return pair(&left, &right, w);
        };
        hits.row(x, y, visible_width(&right), action);
        let mouse = t.key(
            "Ctrl+\\",
            if mouse_enabled {
                "选字"
            } else {
                "恢复点击"
            },
        );
        let both = format!("{mouse}   {right}");
        if let Some(start) = right_start(&left, &both, w) {
            hits.row(start, y, visible_width(&mouse), Target::Key("\x1c"));
            pair(&left, &both, w)
        } else {
            pair(&left, &right, w)
        }
    }
    fn alert(&self, w: usize) -> Option<String> {
        let diagnostic = self.office.diagnostic();
        // A timer tick can coincide with a keypress, before the first paint
        // of its result. Keep that result visible until the next user action.
        let text = if !self.message.is_empty() {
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
        if self.search.is_some() && rows >= 8 {
            before.push(t.ink(
                Hint,
                &format!("输入历史  ·  当前对话  ·  {} 条", choices.len()),
            ));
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
        if let Some(frame) = self.approvals.frame(t, cols, rows) {
            return frame;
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
            lines.push(self.masthead(w, &mut hits))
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
