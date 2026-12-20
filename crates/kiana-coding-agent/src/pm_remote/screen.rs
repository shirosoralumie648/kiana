//! Terminal view over the account desk. Selection and drafts stay local.
//! Every actionable row retains the exact task, device or approval identity
//! the user reviewed, even if another client updates the list.
use super::*;
use crate::terminal_ui::{
    Editor, Screen, matches_key,
    mouse::{Gesture, Hits, Input},
    style::*,
};
use std::{rc::Rc, time::Instant};

#[derive(Clone)]
enum Hit {
    Page(usize),
    Pick(usize),
    Scroll,
    Send,
}

struct Row {
    title: String,
    details: String,
    action: Option<Value>,
}
struct Ui {
    view: Value,
    draft: Editor,
    page: usize,
    selected: usize,
    scroll: usize,
    notice: String,
    confirm: Option<Value>,
    hits: Hits<Hit>,
    theme: Theme,
}

fn rows(view: &Value, page: usize) -> Vec<Row> {
    let mut items = Vec::new();
    if page == 0 {
        for message in array(view, "conversation") {
            items.push(Row {
                title: if message["role"] == "user" {
                    "你".into()
                } else {
                    "Kiana".into()
                },
                details: val(message, "text").to_owned(),
                action: None,
            });
        }
        return items;
    }
    for task in array(view, "tickets") {
        let id = val(task, "taskId");
        let title = format!("{} · {}", val(task, "project"), val(task, "objective"));
        if page == 1 {
            let state = match val(task, "state") {
                "queued" => "等待接单",
                "running" => "执行中",
                "accepted" => "已验收",
                "needs_review" => "需复核",
                "cancelled" => "已取消",
                _ => "未完成",
            };
            let checks = array(task, "acceptanceCriteria")
                .iter()
                .filter_map(Value::as_str)
                .collect::<Vec<_>>()
                .join("、");
            items.push(Row {
                title: format!("{state}  {title}"),
                details: format!("{id} · {checks}{}", planning_details(task)),
                action: None,
            });
            continue;
        }
        for card in array(task, "approvals") {
            let details = format!(
                "{} · {} · {}\n{}",
                title,
                val(card, "tool"),
                val(card, "reason"),
                val(card, "summary")
            );
            for (label, decision, available) in [
                ("允许一次", "once", card["allowOnce"] == true),
                ("本次派工允许", "ticket", card["allowTicket"] == true),
                ("拒绝", "deny", true),
            ] {
                if available {
                    items.push(Row{title:format!("{label} · {}",val(card,"tool")),details:details.clone(),
                        action:Some(json!({"type":"decide","taskId":id,"requestId":card["requestId"],"decision":decision,"confirmed":true}))});
                }
            }
        }
        for option in array(task, "choices") {
            items.push(Row{title:format!("派给 {} · {}",val(option,"name"),val(option,"project")),
                details:format!("{title}\n设备 {} · 权限 {} · 联网 {}{}",val(option,"device"),val(task,"access"), if task["network"]==true{"允许"}else{"禁止"},planning_details(task)),
                action:Some(json!({"type":"choose","taskId":id,"device":option["device"],"project":option["project"],"confirmed":true}))});
        }
        if task["attention"].is_string() && array(task, "choices").is_empty() {
            items.push(Row {
                title: format!("请核对 · {title}"),
                details: format!(
                    "{id} · {}{}",
                    val(task, "attention"),
                    planning_details(task)
                ),
                action: None,
            });
        }
    }
    items
}

impl Ui {
    fn select_page(&mut self, page: usize) {
        self.page = page;
        self.selected = 0;
        self.scroll = 0;
        self.confirm = None;
        self.notice.clear();
    }

    fn move_row(&mut self, up: bool) {
        self.confirm = None;
        if self.page == 0 {
            self.scroll = if up {
                self.scroll.saturating_add(3)
            } else {
                self.scroll.saturating_sub(3)
            };
        } else {
            self.selected = crate::terminal_ui::mouse::step(
                self.selected,
                rows(&self.view, self.page).len(),
                up,
            );
        }
    }

    fn activate(&mut self) -> Option<Action> {
        if self.page == 0 {
            if self.draft.text.trim().is_empty() {
                return None;
            }
            let text = self.draft.text.trim();
            let (scope, text) = if let Some(rest) = text.strip_prefix("/write ") {
                ("write", rest)
            } else if let Some(rest) = text.strip_prefix("/exec ") {
                ("execute", rest)
            } else {
                ("read", text)
            };
            return serde_json::from_value(json!({"type":"message","text":text,"access":scope}))
                .ok();
        }
        let items = rows(&self.view, self.page);
        if self.notice.starts_with("屏幕容不下") {
            return None;
        }
        let action = items.get(self.selected)?.action.as_ref()?;
        if self.confirm.as_ref() != Some(action) {
            self.confirm = Some(action.clone());
            return None;
        }
        self.confirm = None;
        serde_json::from_value(action.clone()).ok()
    }

    fn input(&mut self, input: Input) -> Option<Action> {
        match input {
            Input::Pointer(p) => {
                let (hit, _) = self.hits.target(p)?;
                match hit.clone() {
                    Hit::Page(page) => self.select_page(page),
                    Hit::Scroll => self.move_row(p.gesture == Gesture::Up),
                    Hit::Pick(row) => {
                        if self.selected == row && self.page == 2 {
                            return self.activate();
                        }
                        self.selected = row;
                        self.confirm = None;
                    }
                    Hit::Send => return self.activate(),
                }
            }
            Input::Capture(_) => {}
            Input::Key(k) => {
                let key = |name| matches_key(&k, name);
                if key("tab") {
                    self.select_page((self.page + 1) % 3);
                } else if key("f1") || key("escape") {
                    self.select_page(0);
                } else if key("f2") {
                    self.select_page(1);
                } else if key("f3") {
                    self.select_page(2);
                } else if key("up") || key("down") {
                    self.move_row(key("up"));
                } else if key("enter") {
                    return self.activate();
                } else if self.page == 0 {
                    self.draft.key(&k);
                }
            }
        }
        None
    }

    fn paint(&mut self, screen: &mut Screen, busy: bool) {
        let (cols, height) = screen.size();
        if self.notice.starts_with("屏幕容不下") {
            self.notice.clear();
        }
        let w = cols.saturating_sub(3).max(2);
        let theme = self.theme;
        self.hits = Hits::new(cols, height);
        let needs = array(&self.view, "tickets")
            .iter()
            .filter(|t| t["attention"].is_string() || !array(t, "approvals").is_empty())
            .count();
        let mut lines = vec![pair(
            &theme.brand("Work"),
            &theme.ink(Hint, "个人管家 · 多设备"),
            w,
        )];
        let mut tabs = String::new();
        for (idx, title) in [
            "F1 对话".into(),
            "F2 进行中".into(),
            format!("F3 需要你 {needs}"),
        ]
        .into_iter()
        .enumerate()
        {
            let left = kiana_tui::text::visible_width(&tabs);
            if left >= w {
                break;
            }
            self.hits.row(
                left,
                1,
                kiana_tui::text::visible_width(&title),
                Hit::Page(idx),
            );
            tabs.push_str(&theme.ink(if idx == self.page { Mint } else { Hint }, &title));
            tabs.push_str("   ");
        }
        lines.push(tabs);
        lines.push(theme.rule(w));
        let items = rows(&self.view, self.page);
        let compose = self.draft.lines(w.saturating_sub(2), 3);
        let count = if self.page == 0 {
            compose.lines.len()
        } else {
            0
        };
        let body = height.saturating_sub(6 + count);
        self.hits.wheel(0, 3, w, body, Hit::Scroll);
        self.selected = self.selected.min(items.len().saturating_sub(1));
        if items.is_empty() {
            lines.extend(wrap(match self.page{
                0=>"告诉我项目和验收条件。\n试试「@gallery 请检查 README.md 是否存在」。\n默认只读。用 /write 或 /exec 开头可请求更高权限。",
                1=>"还没有工单。",_=>"没有待处理的请求。"
            },w));
        } else if self.page == 0 {
            let mut chat = Vec::new();
            for item in items {
                chat.push(theme.ink(if item.title == "你" { Peach } else { Mint }, &item.title));
                chat.extend(wrap(&item.details, w));
                chat.push(String::new());
            }
            self.scroll = self.scroll.min(chat.len().saturating_sub(body));
            let end = chat.len() - self.scroll;
            lines.extend_from_slice(&chat[end.saturating_sub(body)..end]);
        } else {
            let cap = (body / 2).max(1);
            let first = self.selected.saturating_sub(cap - 1);
            for (i, item) in items.iter().enumerate().skip(first).take(cap) {
                self.hits.row(0, lines.len(), w, Hit::Pick(i));
                let mark = if i == self.selected { "› " } else { "  " };
                lines.push(theme.ink(
                    if i == self.selected { Mint } else { Text },
                    &clip(
                        &format!("{mark}{}", clean(&item.title).replace('\n', " ")),
                        w,
                    ),
                ));
            }
            let details = wrap(&items[self.selected].details, w);
            let overflow = lines.len() + details.len() + 1 > 3 + body;
            lines.push(theme.rule(w));
            lines.extend(details);
            if overflow && self.page == 2 && items[self.selected].action.is_some() {
                self.confirm = None;
                self.notice = "屏幕容不下完整审批内容，请扩大窗口或用 work pm status 查看。".into();
            }
        }
        lines.resize(3 + body, String::new());
        lines.push(theme.rule(w));
        let cursor = if self.page == 0 {
            let cursor = (2 + compose.cursor.0, lines.len() + compose.cursor.1);
            for (i, line) in compose.lines.into_iter().enumerate() {
                lines.push(format!("{}{}", if i == 0 { "› " } else { "  " }, line));
            }
            Some(cursor)
        } else {
            None
        };
        let hint = if busy {
            "正在提交…"
        } else if self.confirm.is_some() {
            "再次按 Enter 确认 · Esc 返回"
        } else if !self.notice.is_empty() {
            &self.notice
        } else if self.page == 0 {
            "Enter 发送 · ↑↓ 回顾 · Tab 切换 · Ctrl+D 退出"
        } else {
            "↑↓ 选择 · Enter 核对 · Tab 切换 · Ctrl+D 退出"
        };
        self.hits.row(0, lines.len(), w, Hit::Send);
        lines.push(theme.ink(if self.confirm.is_some() { Peach } else { Hint }, hint));
        screen.show(theme.frame(&lines, cols, height, cursor));
    }
}

pub(super) async fn run(client: PmClient) -> Result<(), String> {
    let client = Rc::new(client);
    let mut ui = Ui {
        view: client.request(None).await?,
        page: 0,
        selected: 0,
        scroll: 0,
        notice: String::new(),
        draft: Editor::default(),
        confirm: None,
        hits: Hits::new(1, 1),
        theme: Theme::detect(),
    };
    let mut screen = Screen::open(false);
    let mut poll = Instant::now();
    let mut job: Option<tokio::task::JoinHandle<Result<Value, String>>> = None;
    let mut busy = false;
    let mut draw = true;
    loop {
        let (resize, inputs) = screen.poll();
        if resize {
            ui.confirm = None;
            draw = true;
        }
        if screen.eof() {
            break;
        }
        for input in inputs {
            if let Input::Key(k) = &input
                && (matches_key(k, "ctrl+c") || matches_key(k, "ctrl+d"))
            {
                if let Some(task) = job.take() {
                    abort(task);
                }
                screen.drain().await;
                return Ok(());
            }
            if busy
                || (draw
                    && (matches!(input, Input::Pointer(_))
                        || ui.page == 2
                            && matches!(&input,Input::Key(k) if matches_key(k,"enter"))))
            {
                continue;
            }
            if let Some(action) = ui.input(input) {
                if let Some(old) = job.take() {
                    abort(old);
                }
                let client = client.clone();
                let payload = json!(new_request(action));
                job = Some(tokio::task::spawn_local(async move {
                    client.request(Some(&payload)).await
                }));
                busy = true;
            }
            draw = true;
        }
        if job
            .as_ref()
            .is_some_and(tokio::task::JoinHandle::is_finished)
        {
            let result = job.take().unwrap().await.map_err(|_| "PM 请求中断。")?;
            match result {
                Ok(next) => {
                    if busy && ui.page == 0 {
                        ui.draft = Editor::default();
                        ui.scroll = 0;
                    }
                    let changed = ui.view != next;
                    draw |= busy || changed || !ui.notice.is_empty();
                    if changed {
                        ui.confirm = None;
                    }
                    ui.view = next;
                    if busy || ui.notice.starts_with("连接") {
                        ui.notice.clear();
                    }
                }
                Err(e) => {
                    ui.notice = clean(&format!("连接提示 · {e}"));
                    draw = true;
                }
            }
            busy = false;
            poll = Instant::now() + Duration::from_millis(750);
        }
        if job.is_none() && Instant::now() >= poll {
            let client = client.clone();
            job = Some(tokio::task::spawn_local(async move {
                client.request(None).await
            }));
        }
        if draw {
            ui.paint(&mut screen, busy);
            draw = false;
        }
        tokio::time::sleep(Duration::from_millis(30)).await;
    }
    if let Some(task) = job {
        abort(task);
    }
    screen.drain().await;
    Ok(())
}

fn abort(task: tokio::task::JoinHandle<Result<Value, String>>) {
    task.abort();
}
