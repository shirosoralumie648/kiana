//! Only the front request may consume input. Preserve the runtime request
//! id and decision scope even with concurrent tools or a late cancellation.
use super::*;
use crate::terminal_ui::{
    menu::{self, Choice},
    prose,
    style::*,
};
use kiana_tui::text::visible_width;

pub(super) struct Dialog {
    pub(super) id: Value,
    action: Option<(String, String, String)>,
    locale: Locale,
    plan: bool,
    feedback: bool,
    scope: Scope,
    placeholder: String,
    questions: Vec<Value>,
    multi: Vec<bool>,
    index: usize,
    selected: usize,
    checked: Vec<usize>,
    pub(super) input: Editor,
    scroll: usize,
    max_scroll: usize,
    visible: bool,
    answers: Value,
}

mod approval;
pub(crate) mod project;
use approval::{Scope, permission_reason};

impl Dialog {
    pub(super) fn new(
        packet: &Value,
        source: &Value,
        feed: &Feed,
        cwd: &str,
        locale: Locale,
    ) -> Option<Self> {
        let p = &packet["params"];
        let method = packet["method"].as_str()?;
        let mut action = Self::approval_action(method, p, source, feed, cwd, locale)?;
        let mut scope = Scope::default();
        let mut questions = p["questions"].as_array().cloned().unwrap_or_default();
        if let Some((header, _, _)) = &mut action {
            if source["dangerous"] == true {
                *header = locale.format("native.approval.danger", &[("title", header)]);
            }
            let reason = permission_reason(&p["reason"], &source["toolName"]);
            let options = scope.options(&reason, source, locale);
            let reason = if locale == Locale::English {
                p["reason"].as_str().map(str::to_owned).unwrap_or(reason)
            } else {
                reason
            };
            questions.push(json!({"header":"需要你的许可","question":reason,"options":options}));
        }
        if questions.is_empty() {
            return None;
        }
        let mut input = Editor::default();
        if source["method"] == "editor"
            && let Some(raw) = source["prefill"].as_str()
        {
            // Editing must not silently change control characters or truncate an extension's text.
            if raw.len() > Editor::LIMIT || crate::terminal_ui::clean(raw) != raw {
                return None;
            }
            input = Editor::new(raw);
        }
        if source["method"] == "plan_approval" {
            let (heading, body) = questions[0]["question"].as_str()?.split_once('\n')?;
            let (heading, body) = (heading.to_owned(), body.to_owned());
            questions[0]["header"] = json!(heading);
            questions[0]["question"] = json!(body);
        }
        let selected = if action.is_some()
            && (source["dangerous"] == true
                || packet["method"] != "item/commandExecution/requestApproval"
                || p["reason"]
                    .as_str()
                    .is_some_and(|s| s.starts_with("沙箱拦下了这条命令")))
        {
            questions[0]["options"].as_array()?.len().saturating_sub(1)
        } else if source["method"] == "plan_approval" && source["strict"] == false {
            questions[0]["options"]
                .as_array()
                .and_then(|options| {
                    options
                        .iter()
                        .position(|entry| entry["label"] == source["defaultChoice"])
                })
                .unwrap_or(0)
        } else {
            0
        };
        let multi = source["questions"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|v| v["multiSelect"] == true)
            .collect();
        Some(Self {
            locale,
            id: packet["id"].clone(),
            action,
            plan: source["method"] == "plan_approval",
            feedback: false,
            scope,
            questions,
            multi,
            index: 0,
            selected,
            checked: vec![],
            input,
            placeholder: source["placeholder"]
                .as_str()
                .filter(|s| !s.is_empty())
                .unwrap_or("输入回答")
                .into(),
            scroll: 0,
            max_scroll: 0,
            visible: false,
            answers: json!({}),
        })
    }
    fn approval_action(
        method: &str,
        p: &Value,
        source: &Value,
        feed: &Feed,
        cwd: &str,
        locale: Locale,
    ) -> Option<Option<(String, String, String)>> {
        let action = match method {
            "item/commandExecution/requestApproval" => {
                let header = if source["worker"] == true {
                    "native.approval.worker_command"
                } else {
                    "native.approval.command"
                };
                Some((
                    locale.text(header),
                    p["cwd"].as_str()?.to_owned(),
                    p["command"].as_str()?.to_owned(),
                ))
            }
            "item/fileChange/requestApproval" => Some((
                locale.text("native.approval.file"),
                cwd.into(),
                feed.diff(&p["itemId"])?,
            )),
            "item/mcp/requestApproval" => {
                let tool = p["tool"].as_str()?;
                Some((
                    locale.format("native.approval.mcp", &[("tool", tool)]),
                    cwd.into(),
                    kiana_json::js_object::stringify(&p["arguments"]),
                ))
            }
            "item/network/requestApproval" => {
                let header = match p["tool"].as_str()? {
                    "web_search" => "native.approval.search",
                    "web_fetch" => "native.approval.fetch",
                    _ => return None,
                };
                Some((
                    locale.text(header),
                    cwd.into(),
                    kiana_json::js_object::stringify(&p["arguments"]),
                ))
            }
            "item/tool/requestUserInput" => None,
            _ => return None,
        };
        Some(action)
    }

    fn q(&self) -> &Value {
        &self.questions[self.index]
    }
    fn options(&self) -> &[Value] {
        self.q()["options"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or(&[])
    }
    fn multi(&self) -> bool {
        self.multi.get(self.index) == Some(&true)
    }
    fn count(&self) -> usize {
        self.options().len() + usize::from(self.q()["isOther"] == true)
    }
    fn writing(&self) -> bool {
        self.scope.editing
            || self.feedback
            || (self.selected >= self.options().len() && self.action.is_none())
    }

    fn toggle(&mut self) {
        if self.checked.contains(&self.selected) {
            self.checked.retain(|i| *i != self.selected)
        } else {
            self.checked.push(self.selected)
        }
    }
    pub(super) fn key(&mut self, key: &str, rows: usize) -> Option<Value> {
        let is = |s| matches_key(key, s);
        if is("escape") || is("ctrl+c") {
            return Some(json!({"id":self.id,"error":{"message":"cancelled"}}));
        }
        if !self.visible
            || self.input.rejected && (is("enter") || is("tab") || is("up") || is("down"))
        {
            return None;
        }
        if is("pageUp") || is("pageDown") {
            let step = rows.saturating_sub(13).max(1);
            self.scroll = if is("pageUp") {
                self.scroll.saturating_sub(step)
            } else {
                self.scroll.saturating_add(step).min(self.max_scroll)
            };
        } else if self.action.is_some() {
            return self.approval_key(key);
        } else if is("up") || is("down") || is("tab") || is("shift+tab") {
            self.selected = menu::cycle(self.selected, self.count(), is("down") || is("tab"));
        } else if is("enter") {
            return self.advance();
        } else if self.writing() {
            self.input.key(key);
        } else if self.multi() && key == " " {
            self.toggle()
        }
        None
    }

    fn advance(&mut self) -> Option<Value> {
        let mut values = Vec::new();
        for &i in &self.checked {
            values.push(self.options()[i]["label"].clone())
        }
        if self.writing() || self.multi() && !self.input.text.trim().is_empty() {
            if !self.input.text.trim().is_empty() {
                values.push(json!(format!("user_note: {}", self.input.text)))
            }
        } else if values.is_empty() {
            values.push(self.options().get(self.selected)?["label"].clone());
        }
        if values.is_empty() {
            return None;
        }
        self.answers[self.index.to_string()] = json!({"answers":values});
        self.visible = false;
        self.index += 1;
        if self.index == self.questions.len() {
            return Some(json!({"id":self.id,"result":{"answers":self.answers}}));
        }
        self.input = Editor::default();
        self.selected = 0;
        self.checked.clear();
        self.scroll = 0;
        None
    }

    fn list(&self) -> Vec<Choice> {
        let mut choices = self
            .options()
            .iter()
            .enumerate()
            .map(|(i, opt)| {
                let mut label = opt["label"].as_str().unwrap_or_default().to_owned();
                if self.plan {
                    label = match label.as_str() {
                        "accept_manual" => "批准当前版本",
                        "accept_auto" => "批准并自动接受编辑",
                        _ => "继续规划",
                    }
                    .into()
                }
                if self.multi() {
                    let mark = if self.checked.contains(&i) {
                        "[✓]"
                    } else {
                        "[ ]"
                    };
                    label = format!("{mark} {label}");
                }
                Choice::new(
                    i.to_string(),
                    &label,
                    opt["description"].as_str().unwrap_or_default(),
                )
            })
            .collect::<Vec<_>>();
        if self.q()["isOther"] == true && !choices.is_empty() {
            choices.push(Choice::new("other", "自己填写", "输入回答"));
        }
        choices
    }

    fn body(&self, t: Theme, w: usize, choices: &[Choice]) -> Vec<String> {
        let mut body = vec![];
        if let Some((_, cwd, operation)) = &self.action {
            let label = if self.scope.project {
                "native.approval.project"
            } else {
                "native.approval.dir"
            };
            body.extend(wrap(
                &format!("{} {}", self.locale.text(label), feed::literal(cwd)),
                w,
            ));
            body.extend(prose::code(t, &feed::literal(operation), w));
        }
        if let Some(q) = self.q()["question"].as_str().filter(|s| !s.is_empty()) {
            if self.plan {
                body.extend(
                    wrap(q, w)
                        .into_iter()
                        .enumerate()
                        .map(|(i, s)| t.ink(if i == 0 { Strong } else { Text }, &s)),
                );
            } else {
                body.extend(wrap(q, w).into_iter().map(|s| t.ink(Strong, &s)));
            }
        }
        if let Some(prefix) = &self.scope.prefix {
            body.extend(
                wrap(
                    &format!("仅本目录，以「{prefix}」为前缀的简单命令不再询问"),
                    w,
                )
                .into_iter()
                .map(|s| t.ink(Peach, &s)),
            );
        }
        if self.scope.invalid {
            body.push(t.ink(Red, "前缀须保留程序和子命令，且匹配当前命令。"));
        }
        if self.action.is_none()
            && let Some(choice) = choices.get(self.selected)
            && (!choice.hint.is_empty()
                || kiana_tui::text::visible_width(&choice.label) > w.saturating_sub(6))
        {
            body.extend(
                wrap(&format!("{}  {}", choice.label, choice.hint), w)
                    .into_iter()
                    .map(|s| t.ink(Blue, &s)),
            );
        }
        body
    }

    /// Pointing at an option can only select it. Submitting a decision always
    /// requires a separate click on the confirmation control or Enter.
    pub(super) fn pointer(&mut self, target: Target, up: bool) {
        match target {
            Target::DialogChoice(i) if !self.input.rejected && i < self.count() => {
                self.selected = i;
                if self.multi() && !self.writing() {
                    self.toggle();
                }
            }
            Target::DialogList if !self.input.rejected => {
                self.selected = mouse::step(self.selected, self.count(), up)
            }
            Target::DialogBody => {
                self.scroll = if up {
                    self.scroll.saturating_sub(3)
                } else {
                    self.scroll.saturating_add(3).min(self.max_scroll)
                }
            }
            _ => {}
        }
    }

    #[cfg(test)]
    fn render(&mut self, t: Theme, cols: usize, rows: usize, pending: usize) -> String {
        self.render_into(
            t,
            cols,
            rows,
            pending,
            &mut Hits::new(cols, rows),
            Vec::new(),
        )
    }

    fn heading(&self, t: Theme, w: usize, pending: usize) -> Vec<String> {
        let title = self
            .action
            .as_ref()
            .map(|a| a.0.as_str())
            .or_else(|| {
                self.q()["header"]
                    .as_str()
                    .filter(|s| !s.is_empty() && *s != "Kiana")
            })
            .unwrap_or("请确认");
        let counter = if pending > 1 {
            format!("等待处理 {pending} 项")
        } else if self.questions.len() > 1 {
            format!("{} / {}", self.index + 1, self.questions.len())
        } else {
            String::new()
        };
        vec![
            pair(
                &format!("{}   {}", t.brand(""), t.ink(Peach, &clip(title, w))),
                &t.ink(Hint, &counter),
                w,
            ),
            t.rule(w),
        ]
    }
    fn hint(&self, w: usize) -> &'static str {
        if self.scope.project {
            return if self.feedback {
                "Enter 拒绝并发送理由   Esc 返回"
            } else if self.count() == 1 {
                "3 拒绝并说明   Esc 稍后处理"
            } else {
                "Enter 确认   ←→ 切换请求   Esc 稍后处理"
            };
        }
        if self.scope.editing {
            return "Enter 保存前缀   Tab 返回   Esc 拒绝";
        }
        if self.scope.network {
            return if self.feedback {
                "Enter 拒绝并发送理由   Tab 返回选择   Esc 直接拒绝"
            } else {
                "1/Y 仅这一次   2 本会话   3 本项目   4/N 拒绝   Enter 确认"
            };
        }
        match (self.feedback, self.action.is_some(), self.multi(), w) {
            (true, _, _, 0..=29) => "Enter 拒绝   Tab 返回",
            (true, _, _, _) => "Enter 拒绝并发送理由   Tab 返回选择   Esc 直接拒绝",
            (_, _, _, 0..=19) => "Enter 确认  Esc",
            (_, _, _, 0..=29) => "Enter 确认  Esc 取消",
            (_, true, _, 68..) => "1/Y 允许   3/N 说明   Tab 填写拒绝理由   Enter 确认   Esc 拒绝",
            (_, true, _, _) => "1/Y 允许   3/N 说明   Enter 确认   Esc 拒绝",
            (_, _, true, _) => "↑↓ 选择   空格 多选   Enter 确认   Esc 取消",
            _ => "↑↓ 选择   Enter 确认   Esc 取消",
        }
    }

    fn display_hint(&self, width: usize) -> String {
        if self.locale != Locale::English
            || self.action.is_none()
            || self.scope.project
            || self.scope.editing
            || self.scope.network
        {
            return self.hint(width).into();
        }
        let key = if self.feedback {
            "native.approval.reason_keys"
        } else {
            "native.approval.shortcut"
        };
        let text = self.locale.text(key);
        if visible_width(&text) <= width {
            return text;
        }
        if self.feedback {
            self.locale.text("native.approval.reason_keys_short")
        } else {
            self.locale.text("native.approval.shortcut_short")
        }
    }

    pub(super) fn render_into(
        &mut self,
        t: Theme,
        cols: usize,
        rows: usize,
        pending: usize,
        screen: &mut Hits<Target>,
        mut context: Vec<String>,
    ) -> String {
        let total_rows = rows;
        let rows = if self.action.is_some() {
            rows.min(12)
        } else {
            rows
        };
        let top = total_rows - rows;
        self.visible = cols >= 24 && rows >= 9;
        if !self.visible {
            if self.action.is_some() {
                self.selected = self.count().saturating_sub(1);
            } else if self.plan {
                self.selected = 0;
            }
            screen.row(0, 1, 8, Target::Key("\x1b"));
            return t.frame(
                &[
                    t.ink(Peach, &self.locale.text("native.approval.reveal")),
                    t.key("Esc", &self.locale.text("native.key.cancel")),
                ],
                cols,
                total_rows,
                None,
            );
        }
        let w = cols.saturating_sub(5).max(2);
        let mut hits = Hits::new(w, rows);
        hits.wheel(0, 0, w, rows, Target::DialogBody);
        let mut lines = self.heading(t, w, pending);
        let choices = self.list();
        let body = self.body(t, w, &choices);
        let list = if choices.is_empty() || self.feedback || self.scope.editing {
            vec![]
        } else {
            menu::choices(
                t,
                &choices,
                self.selected,
                w,
                rows.saturating_sub(7).clamp(1, 7),
            )
        };
        let reason_input = self.locale.text("native.approval.reason_input");
        let writing = self.writing().then(|| {
            menu::compose(
                t,
                &self.input,
                "›",
                if self.scope.editing {
                    "修改命令前缀"
                } else if self.feedback && self.scope.project {
                    "填写拒绝说明，限 512 字节"
                } else if self.feedback {
                    &reason_input
                } else {
                    &self.placeholder
                },
                w,
                rows.saturating_sub(9).clamp(1, 4),
                false,
            )
        });
        let height = rows.saturating_sub(
            lines.len() + list.len() + writing.as_ref().map_or(0, |v| v.lines.len()) + 2,
        );
        self.max_scroll = body.len().saturating_sub(height);
        self.scroll = self.scroll.min(self.max_scroll);
        let start = self.scroll;
        lines.extend(viewport(&body, start, height).iter().cloned());
        let progress = if height < body.len() {
            format!(
                " PgUp/PgDn 翻页   {}–{} / {} ",
                start + 1,
                start + height,
                body.len()
            )
        } else {
            String::new()
        };
        hits.shortcuts(0, lines.len(), &progress, pointer::shortcut);
        lines.push(t.ink(Peach, &progress));
        hits.choices(
            lines.len(),
            self.selected,
            choices.len(),
            list.len(),
            Target::DialogChoice,
        );
        hits.wheel(0, lines.len(), w, list.len(), Target::DialogList);
        lines.extend(list);
        let mut cursor = None;
        if let Some(input) = writing {
            input.targets(&mut hits, lines.len(), w, Target::Input);
            cursor = Some((2 + input.cursor.0, top + lines.len() + input.cursor.1));
            lines.extend(input.lines);
        }
        let hint = self.display_hint(w);
        hits.shortcuts(0, lines.len(), &hint, pointer::shortcut);
        screen.place(2, top, hits);
        lines.push(t.ink(Hint, &hint));
        for s in &mut lines {
            s.insert_str(0, "  ")
        }
        context.resize(top, String::new());
        context.extend(lines);
        t.frame(&context, cols, total_rows, cursor)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn open(event: Value) -> (Events, Dialog) {
        let mut client = Events::default();
        client.set_cwd("/project");
        client.start("session", "turn");
        let req = client.event(&event);
        let dialog = Dialog::new(
            &req[0],
            &event,
            &Feed::default(),
            "/project",
            Locale::default(),
        )
        .unwrap();
        (client, dialog)
    }
    #[test]
    fn a_second_question_is_never_answered_by_the_first_key_burst() {
        let (mut client, mut dialog) = open(json!({
            "type":"extension_ui_request","id":"survey","method":"ask_user",
            "questions":[
                {"header":"地区","question":"选择地区","options":[{"label":"东区"},{"label":"西区"}],"multiSelect":true},
                {"header":"备注","question":"补充要求","options":[]}
            ]
        }));
        assert!(dialog.key("\r", 20).is_none());
        assert!(dialog.render(Theme::Plain, 64, 20, 1).contains("地区"));
        for key in [" ", "\x1b[B", " ", "\r", "\r"] {
            assert!(dialog.key(key, 20).is_none())
        }
        assert!(dialog.render(Theme::Plain, 64, 20, 1).contains("补充要求"));
        dialog.key("请分别报价", 20);
        let reply = dialog.key("\r", 20).unwrap();
        assert_eq!(
            client.answer(&reply).unwrap()["value"],
            json!([
                {"selectedIndices":[0,1],"other":null},
                {"selectedIndices":[],"other":"请分别报价"}
            ])
        );
        assert!(client.answer(&reply).is_none());
    }

    #[test]
    fn policy_warnings_keep_risk_and_custom_details() {
        let reason = "default mode asks before execute actions (tool 'bash').";
        let (_, mut dialog) = open(json!({
            "type":"extension_ui_request","method":"permission_card","id":"run",
            "worker":true,"toolName":"bash","args":{"command":"pwd"},"cwd":"/project",
            "dangerous":true, "decisionReason":reason
        }));
        let screen = dialog.render(Theme::Plain, 80, 24, 1);
        assert!(screen.contains("高风险 · 成员请求运行命令"));
        assert!(screen.contains("运行命令前确认。工具 bash"));
        let custom = format!("{reason} Extra restriction");
        assert_eq!(permission_reason(&json!(custom), &json!("bash")), custom);
    }

    #[test]
    fn shrinking_an_approval_never_retains_an_invisible_allow_choice() {
        let (mut client, mut dialog) = open(json!({
            "type":"extension_ui_request","method":"permission_card","id":"run",
            "worker":true,"toolName":"bash","args":{"command":"pwd"},"cwd":"/project"
        }));
        assert!(dialog.render(Theme::Plain, 80, 24, 1).contains("pwd"));
        assert!(dialog.key("\x1b[A", 24).is_none());
        assert!(dialog.render(Theme::Plain, 19, 7, 1).contains("放大终端"));
        for key in ["y", "\r"] {
            assert!(dialog.key(key, 7).is_none());
        }
        assert!(dialog.render(Theme::Plain, 80, 24, 1).contains("拒绝"));
        let answer = dialog.key("\r", 24).unwrap();
        assert_eq!(answer["result"]["decision"], "decline");
        assert_eq!(client.answer(&answer).unwrap()["cancelled"], true);
    }

    #[test]
    fn extension_editor_keeps_the_given_text_and_returns_the_edit() {
        let (mut client, mut dialog) = open(
            json!({"type":"extension_ui_request","method":"editor","id":"edit","title":"编辑","prefill":"原文"}),
        );
        let frame = dialog.render(Theme::Plain, 80, 24, 1);
        assert!(frame.contains("原文"));
        assert_eq!(frame.matches("Kiana").count(), 1);
        dialog.key("补充", 24);
        let answer = dialog.key("\r", 24).unwrap();
        assert_eq!(client.answer(&answer).unwrap()["value"], "原文补充");
    }

    #[test]
    fn rejecting_with_feedback_is_one_shot_even_when_the_reason_says_yes() {
        let (mut client, mut dialog) = open(json!({
            "type":"extension_ui_request","method":"permission_card","id":"run",
            "worker":true,"toolName":"bash","args":{"command":"pwd"},"cwd":"/project"
        }));
        dialog.render(Theme::Plain, 80, 24, 1);
        dialog.key("\t", 24);
        dialog.key("Allow once", 24);
        let answer = dialog.key("\r", 24).unwrap();
        let reply = client.answer(&answer).unwrap();
        assert_eq!(reply["value"], "Reject");
        assert_eq!(reply["reason"], "Allow once");
        assert!(client.answer(&answer).is_none());
    }
    fn open_domain(id: &str) -> (Events, Dialog) {
        let mut client = Events::default();
        client.set_cwd("/project");
        client.start("session", "turn");
        let args = json!({"command":"npm install left-pad"});
        client.event(&json!({"type":"tool_execution_start","toolCallId":format!("call-{id}"),"toolName":"bash","args":args}));
        let event = json!({"type":"extension_ui_request","method":"permission_card","id":id,
            "toolName":"bash","args":args,"cwd":"/project","allowSession":true,
            "allowProject":true,"dangerous":false,
            "decisionReason":"command may access the network\n将访问的网站：registry.npmjs.org。"});
        let req = client.event(&event);
        let feed = Feed::default();
        let d = Dialog::new(&req[0], &event, &feed, "/project", Locale::default()).unwrap();
        (client, d)
    }
    #[test]
    fn domain_approval_keys_pick_session_project_and_feedback() {
        let (mut client, mut dialog) = open_domain("run");
        let screen = dialog.render(Theme::Plain, 80, 24, 1);
        assert!(screen.contains("本会话允许 registry.npmjs.org"));
        assert!(screen.contains("这个项目一直允许 registry.npmjs.org"));
        let project = dialog.key("3", 24).unwrap();
        assert_eq!(project["result"], json!({"decision":"acceptForProject"}));
        assert_eq!(client.answer(&project).unwrap()["value"], "Allow project");
        let (_, mut dialog) = open_domain("run2");
        dialog.render(Theme::Plain, 80, 24, 1);
        assert_eq!(
            dialog.key("2", 24).unwrap()["result"],
            json!({"decision":"acceptForSession"})
        );
        let (_, mut dialog) = open_domain("run3");
        dialog.render(Theme::Plain, 80, 24, 1);
        assert!(dialog.key("4", 24).is_none());
        dialog.key("不", 24);
        assert_eq!(
            dialog.key("\r", 24).unwrap()["result"],
            json!({"decision":"decline","reason":"不"})
        );
    }
}
