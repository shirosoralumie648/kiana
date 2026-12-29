//! Terminal view over the account desk. Selection and drafts stay local.
//! Every actionable row retains the exact task, device or approval identity
//! the user reviewed, even if another client updates the list.
use super::*;
use crate::terminal_ui::{
    Editor, Screen, matches_key,
    mouse::{Gesture, Hits, Input},
    style::*,
};
use kiana_config::cloud::CloudError;
use std::{rc::Rc, time::Instant};

mod result;
mod review;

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
    criteria_for: Option<(String, String, String)>,
    review: Option<(String, review::ReviewChoice)>,
}
struct Ui {
    view: Value,
    draft: Editor,
    page: usize,
    selected: usize,
    scroll: usize,
    notice: String,
    confirm: Option<Value>,
    pending_criteria_for: Option<(String, String, String)>,
    pending_rework_for: Option<String>,
    review_for: Option<String>,
    hits: Hits<Hit>,
    theme: Theme,
}

fn criteria_summary(task: &Value) -> String {
    use kiana_protocol::mesh_sync::relay::work::criterion_auto_checkable;
    let rows: Vec<_> = array(task, "acceptanceCriteria")
        .iter()
        .filter_map(Value::as_str)
        .map(|c| {
            if criterion_auto_checkable(c) {
                format!("{c}（自动验收）")
            } else {
                format!("{c}（需人工核对）")
            }
        })
        .collect();
    if rows.is_empty() {
        "尚未填写（需要你先补充）".into()
    } else {
        rows.join("；")
    }
}

fn time_gate(task: &Value, id: &str, title: &str) -> Option<Row> {
    let time = time_view::summary(task);
    if task["attention"] == "choose_time" {
        let current = time
            .as_ref()
            .map_or_else(String::new, |(_, summary)| format!("\n{summary}"));
        return Some(Row {
            title: format!("确认没有时间要求 · {title}"),
            details: format!(
                "{id}{current}\n仅在确认没有开始时间或截止要求时选择。若有时间要求，请在网页设置或使用 kiana work pm time。"
            ),
            action: Some(json!({"type":"set_time","taskId":id,"time":null,"confirmed":true})),
            criteria_for: None,
            review: None,
        });
    }
    if let Some((false, summary)) = time {
        return Some(Row {
            title: format!("时间无法核对 · {title}"),
            details: format!("{id} · {summary}\n请在网页或用 kiana work pm time 重新设置。"),
            action: None,
            criteria_for: None,
            review: None,
        });
    }
    None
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
                criteria_for: None,
                review: None,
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
                "accepted_manual" => "已验收（人工）",
                "needs_review" => "需复核",
                "reworked" => "已退回返工",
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
                details: format!(
                    "{id} · {checks}{}{}",
                    planning_details(task),
                    time_view::summary(task)
                        .map_or_else(String::new, |(_, summary)| format!("\n{summary}"))
                ),
                action: None,
                criteria_for: None,
                review: None,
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
                        action:Some(json!({"type":"decide","taskId":id,"requestId":card["requestId"],"decision":decision,"confirmed":true})), criteria_for:None, review:None});
                }
            }
        }
        if let Some(row) = time_gate(task, id, &title) {
            items.push(row);
            continue;
        }
        let time_detail = time_view::summary(task)
            .map_or_else(String::new, |(_, summary)| format!("\n{summary}"));
        let needs_criteria = task["attention"] == "needs_criteria";
        for option in array(task, "choices") {
            let target = (
                id.to_owned(),
                val(option, "device").to_owned(),
                val(option, "project").to_owned(),
            );
            if needs_criteria {
                items.push(Row {
                    title: format!("补验收标准并派给 {} · {}", val(option, "name"), val(option, "project")),
                    details: format!("{title}{time_detail}\n按 Enter 后输入验收条件（例如 file:README.md exists），再按 Enter 派工。"),
                    action: None,
                    criteria_for: Some(target),
                    review: None,
                });
                continue;
            }
            items.push(Row{title:format!("派给 {} · {}",val(option,"name"),val(option,"project")),
                details:format!("{title}{time_detail}\n设备 {} · 权限 {} · 联网 {}\n验收 {}{}",val(option,"device"),val(task,"access"), if task["network"]==true{"允许"}else{"禁止"},criteria_summary(task),planning_details(task)),
                action:Some(json!({"type":"choose","taskId":id,"device":option["device"],"project":option["project"],"confirmed":true})),
                criteria_for:None, review:None});
        }
        if task["attention"].is_string() && array(task, "choices").is_empty() {
            let review = (task["state"] == "needs_review" && task["manualReview"].is_null())
                .then(|| (id.to_owned(), review::ReviewChoice::Open));
            items.push(Row {
                title: format!("请核对 · {title}"),
                details: format!(
                    "{id} · {}{}",
                    val(task, "attention"),
                    planning_details(task)
                ),
                action: None,
                criteria_for: None,
                review,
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
        self.pending_criteria_for = None;
        self.pending_rework_for = None;
        self.review_for = None;
    }

    fn items(&self) -> Vec<Row> {
        if self.page == 2
            && let Some(id) = &self.review_for
        {
            let card = review::rows(&self.view, id);
            if !card.is_empty() {
                return card;
            }
        }
        rows(&self.view, self.page)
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
            self.selected = crate::terminal_ui::mouse::step(self.selected, self.items().len(), up);
        }
    }

    fn activate(&mut self) -> Option<Action> {
        if self.page == 0 {
            if self.pending_rework_for.is_some() {
                return self.rework_activate();
            }
            if let Some((task_id, device, project)) = &self.pending_criteria_for {
                let criteria: Vec<&str> = self
                    .draft
                    .text
                    .lines()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .collect();
                if criteria.is_empty() {
                    return None;
                }
                return serde_json::from_value(json!({
                    "type":"choose","taskId":task_id,"device":device,"project":project,
                    "acceptanceCriteria":criteria,"confirmed":true
                }))
                .ok();
            }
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
        let items = self.items();
        if self.notice.starts_with("屏幕容不下") {
            return None;
        }
        if let Some((task_id, choice)) = items.get(self.selected).and_then(|row| row.review.clone())
        {
            return self.choose_review(task_id, choice);
        }
        if let Some(target) = items
            .get(self.selected)
            .and_then(|row| row.criteria_for.clone())
        {
            let id = target.0.clone();
            self.select_page(0);
            self.notice = format!("正在为 {id} 输入验收标准（每行一条），按 Enter 后确认派工");
            self.pending_criteria_for = Some(target);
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

    fn guard_overflow(&mut self, row: &Row) {
        if self.page == 2
            && row.review.is_none()
            && (row.action.is_some() || row.criteria_for.is_some())
        {
            self.confirm = None;
            self.notice = "屏幕容不下完整审批内容，请扩大窗口或用 work pm status 查看。".into();
        }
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
                } else if key("escape") && self.review_for.is_some() {
                    self.review_for = None;
                    self.selected = 0;
                    self.confirm = None;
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
        let items = self.items();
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
            if overflow {
                self.guard_overflow(&items[self.selected]);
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
        } else if self.pending_rework_for.is_some() {
            "输入一句返工要求，Enter 退回返工 · Esc 取消"
        } else if self.pending_criteria_for.is_some() {
            "每行一条验收条件，Enter 派工 · Esc 取消"
        } else if self.review_for.is_some() && self.page == 2 {
            "↑↓ 选择 · Enter 执行 · Esc 返回列表"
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

pub(super) async fn run(client: PmClient) -> Result<(), CloudError> {
    let client = Rc::new(client);
    let view = client.request(None).await?;
    let notice =
        planner_hint::first_time(&view, client.origin(), client.account_id()).unwrap_or_default();
    let mut ui = Ui {
        view,
        page: 0,
        selected: 0,
        scroll: 0,
        notice,
        draft: Editor::default(),
        confirm: None,
        pending_criteria_for: None,
        pending_rework_for: None,
        review_for: None,
        hits: Hits::new(1, 1),
        theme: Theme::detect(),
    };
    let mut screen = Screen::open(false);
    let mut poll = Instant::now();
    let mut job: Option<tokio::task::JoinHandle<Result<Value, CloudError>>> = None;
    let mut busy = false;
    let mut draw = true;
    let mut submitted_notice: Option<String> = None;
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
            if busy || (draw && matches!(input, Input::Pointer(_))) {
                continue;
            }
            if let Some(action) = ui.input(input) {
                if let Some(old) = job.take() {
                    abort(old);
                }
                submitted_notice = review::submitted_notice(&action);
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
            let (refresh_now, redraw) =
                result::apply_result(&mut ui, result, busy, &mut submitted_notice);
            draw |= redraw;
            busy = false;
            poll = if refresh_now {
                Instant::now()
            } else {
                Instant::now() + Duration::from_millis(750)
            };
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

fn abort(task: tokio::task::JoinHandle<Result<Value, CloudError>>) {
    task.abort();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn terminal_dispatch_shows_verified_time_and_blocks_invalid_zone() {
        let mut view = json!({"conversation":[],"tickets":[{"taskId":"pm-r-0","project":"gallery","state":"queued","attention":"confirm_dispatch","objective":"检查 README","acceptanceCriteria":[],"time":{"earliestStart":0,"deadline":null,"timezone":"Asia/Shanghai"},"choices":[{"device":"dev-1","name":"本机","project":"gallery"}]}]});
        let overview = rows(&view, 1);
        assert!(overview[0].details.contains("Asia/Shanghai"));
        let items = rows(&view, 2);
        assert!(items[0].action.is_some());
        assert!(items[0].details.contains("Asia/Shanghai"));
        assert!(items[0].details.contains("+08:00"));
        assert!(items[0].details.contains("UTC 1970-01-01"));
        view["tickets"][0]["time"]["timezone"] = json!("Fake/Zone");
        let items = rows(&view, 2);
        assert!(items[0].action.is_none());
        assert!(items[0].details.contains("无法核对"));
    }

    #[test]
    fn unresolved_time_offers_clarification_instead_of_dispatch() {
        let view = json!({"conversation":[],"tickets":[{"taskId":"pm-r-0","project":"gallery","state":"queued","attention":"choose_time","objective":"稍后检查","acceptanceCriteria":[],"choices":[{"device":"dev-1","name":"本机","project":"gallery"}]}]});
        let rows = rows(&view, 2);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].action.as_ref().unwrap()["type"], "set_time");
        assert!(rows[0].action.as_ref().unwrap()["time"].is_null());
    }

    #[test]
    fn needs_criteria_card_supplies_choose_with_entered_acceptance() {
        let view = json!({
            "conversation": [],
            "tickets": [{
                "taskId": "pm-r-0", "project": "gallery", "state": "queued",
                "attention": "needs_criteria", "objective": "写入文件",
                "acceptanceCriteria": [], "choices": [{"device": "dev-1", "name": "本机", "project": "gallery"}]
            }]
        });
        let mut list = rows(&view, 2);
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].criteria_for.as_ref().unwrap().0, "pm-r-0");
        let mut ui = Ui {
            view,
            draft: Editor::default(),
            page: 2,
            selected: 0,
            scroll: 0,
            notice: String::new(),
            confirm: None,
            pending_criteria_for: None,
            pending_rework_for: None,
            review_for: None,
            hits: Hits::new(1, 1),
            theme: Theme::detect(),
        };
        assert!(ui.activate().is_none());
        assert_eq!(ui.page, 0);
        assert!(ui.activate().is_none(), "empty criteria must not dispatch");
        ui.draft.text = "file:README.md exists\nfile:README.md non-empty".into();
        let action = ui.activate().expect("criteria supplied");
        let Action::Choose {
            task_id,
            device,
            project,
            confirmed,
            acceptance_criteria,
        } = action
        else {
            panic!("expected choose action");
        };
        assert_eq!(
            (task_id.as_str(), device.as_str(), project.as_str()),
            ("pm-r-0", "dev-1", "gallery")
        );
        assert!(confirmed);
        assert_eq!(acceptance_criteria.len(), 2);
    }

    #[test]
    fn overflow_guard_blocks_criteria_entry_rows() {
        let view = json!({
            "conversation": [],
            "tickets": [{
                "taskId": "pm-r-0", "project": "gallery", "state": "queued",
                "attention": "needs_criteria", "objective": "写入文件",
                "acceptanceCriteria": [], "choices": [{"device": "dev-1", "name": "本机", "project": "gallery"}]
            }]
        });
        let items = rows(&view, 2);
        assert_eq!(items.len(), 1);
        assert!(items[0].action.is_none());
        assert!(items[0].criteria_for.is_some());
        let mut ui = Ui {
            view,
            draft: Editor::default(),
            page: 2,
            selected: 0,
            scroll: 0,
            notice: String::new(),
            confirm: None,
            pending_criteria_for: None,
            pending_rework_for: None,
            review_for: None,
            hits: Hits::new(1, 1),
            theme: Theme::detect(),
        };
        ui.guard_overflow(&items[0]);
        assert!(ui.notice.starts_with("屏幕容不下"));
        assert!(ui.activate().is_none());
        assert_eq!(
            ui.page, 2,
            "overflowed criteria row must not open criteria entry"
        );
        assert!(ui.pending_criteria_for.is_none());
    }

    #[test]
    fn choice_card_shows_criteria_and_auto_checkability() {
        let view = json!({"tickets": [{
            "taskId": "pm-q-0", "project": "gallery", "state": "queued",
            "attention": "choose_device", "objective": "查一下",
            "acceptanceCriteria": ["run_answered:non_empty", "请人工复核"],
            "choices": [{"device": "dev-1", "name": "本机", "project": "gallery"}]
        }]});
        let list = rows(&view, 2);
        assert_eq!(list.len(), 1);
        assert!(
            list[0]
                .details
                .contains("run_answered:non_empty（自动验收）")
        );
        assert!(list[0].details.contains("请人工复核（需人工核对）"));
    }
}

#[cfg(test)]
#[path = "tests/screen_review.rs"]
mod review_tests;
