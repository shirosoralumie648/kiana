//! The visible conversation is scoped to the current foreground. Keep
//! transient UI actions and tool previews out of the saved model context.
mod archive;
mod bash;
pub(crate) mod desk;
mod groups;
mod history;
mod hooks;
mod labels;
mod loop_display;
mod preview;
use kiana_config::settings::schema::ToolDisplay;
mod compaction;
mod navigation;
mod thinking;
mod viewport;
use super::*;
use crate::terminal_ui::{diff_preview, prose, style::*};
use kiana_tui::text::visible_width;

pub(super) use bash::one_line;
pub(super) use labels::*;

#[derive(Default)]
pub(super) struct Feed {
    rows: Vec<Entry>,
    archive: archive::Pages,
    speaker: Option<String>,
    pub(super) model_list: model_list::ModelList,
    pub(super) model_text_only: bool,
    extensions: std::collections::BTreeMap<(&'static str, String), String>,
    pub(super) expanded: bool,
    display: ToolDisplay,
    overrides: HashSet<usize>,
    folded: HashSet<usize>,
    focus: Option<usize>,
    groups: groups::Groups,
    thinking: thinking::Thinking,
    pub(super) unread: bool,
    work: bool,
    view: viewport::Position,
    locale: Locale,
    turn: TurnState,
}

enum Entry {
    User(String),
    Steer(String),
    Message(String, String),
    Tool(Value),
    Group(groups::Group),
    Thinking(thinking::Block),
    Bash(bash::BashEntry),
    Notice(bool, String),
    HookNotice {
        key: String,
        body: String,
        count: usize,
    },
    Summary(String),
}

fn text(value: &Value) -> &str {
    value.as_str().unwrap_or_default()
}

/// Keep control characters visible in an approval without allowing
/// them to be interpreted as cursor moves or terminal commands.
pub(super) fn literal(s: &str) -> String {
    let mut out = String::new();
    for c in s.chars() {
        if c != '\n'
            && (c.is_control()
                || matches!(c,'\u{200b}'..='\u{200f}'|'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}'|'\u{feff}'))
        {
            out.extend(c.escape_default());
        } else {
            out.push(c)
        }
    }
    out
}

fn changes(item: &Value) -> String {
    let mut out = Vec::new();
    for change in diff_preview::parse_changes(item) {
        out.push(change.header());
        if let Some(error) = &change.error {
            out.push(format!("无法预览：{error}"));
        } else if let Some(diff) = &change.diff {
            out.push(diff.trim_end_matches('\n').to_owned());
        } else {
            out.push("无法预览：没有可显示的差异".into());
        }
    }
    out.join("\n")
}

// Full output is retained for expansion. The compact preview only reads
// the lines it needs, even while shell output is streaming.
fn tool_output(item: &Value) -> std::borrow::Cow<'_, str> {
    match text(&item["type"]) {
        "commandExecution" => text(&item["aggregatedOutput"]).into(),
        "compaction" | "providerFailure" => text(&item["detail"]).into(),
        "fileChange" if item["status"] == "failed" || item["status"] == "declined" => {
            let reason = text(&item["failure"]).trim();
            if reason.is_empty() {
                "没有写入。操作未完成。".into()
            } else {
                format!("没有写入。{reason}").into()
            }
        }
        "fileChange" => changes(item).into(),
        _ => text(&item["contentItems"][0]["text"]).into(),
    }
}

impl Feed {
    pub(super) fn set_locale(&mut self, locale: Locale) {
        if self.locale == locale {
            return;
        }
        self.locale = locale;
        self.mark_changed();
    }

    pub(super) fn set_thinking(
        &mut self,
        display: kiana_config::settings::schema::ThinkingDisplay,
    ) {
        if self.thinking.display == display {
            return;
        }
        self.thinking.display = display;
        for row in &mut self.rows {
            if let Entry::Thinking(block) = row {
                block.expanded =
                    display == kiana_config::settings::schema::ThinkingDisplay::Expanded;
            }
        }
    }

    pub(super) fn load(session: &AgentSession, work: bool) -> Self {
        let mut feed = Self {
            archive: archive::Pages::new(session.clone()),
            work,
            locale: Locale::from_session(session),
            ..Default::default()
        };
        feed.thinking.display = if work {
            kiana_config::settings::schema::ThinkingDisplay::Hidden
        } else {
            session.settings_manager().get_ui_thinking()
        };
        feed.set_tools(
            session
                .settings_manager()
                .get_settings()
                .ui
                .and_then(|ui| ui.tools)
                .unwrap_or_default(),
        );
        let mut tools = Events::default();
        tools.start(&session.session_id(), "history");
        let mut length_row = None;
        for e in session.foreground_entries() {
            if let kiana_session_core::session_manager::SessionEntry::ModelChange(change) = &e {
                feed.model_list
                    .remember(format!("{}/{}", change.provider, change.model_id));
                continue;
            }
            let Some(m) = e.message() else { continue };
            let Ok(value) = serde_json::to_value(m) else {
                continue;
            };
            let body = content(&value);
            if value["role"] == "system" {
                continue;
            }
            let previous_length = length_row.take();
            match value["role"].as_str() {
                Some("bashExecution") => {
                    let command = text(&value["command"]).to_owned();
                    if !command.trim().is_empty() {
                        feed.groups.current = None;
                        feed.rows
                            .push(Entry::Bash(bash::BashEntry::from_message(&value)));
                    }
                }
                Some("user") if !body.is_empty() => feed.user(body),
                Some("assistant") => {
                    feed.thinking_message(&value, true);
                    feed.end_thinking();
                    length_row = feed.history_answer(&value, body, previous_length);
                    if value["stopReason"] == "error" {
                        if value["rawStopReason"] == "loopDetected" {
                            feed.loop_failure(
                                &crate::terminal_ui::events::loop_stop_summary(&value),
                                text(&value["errorMessage"]),
                            );
                        } else {
                            feed.provider_failure(&value["errorMessage"]);
                        }
                    }
                    for call in value["content"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter(|c| c["type"] == "toolCall")
                    {
                        feed.history_tool(
                            &mut tools,
                            json!({
                                "type":"tool_execution_start", "toolName":call["name"],
                                "toolCallId":call["id"], "args":call["arguments"],
                            }),
                        );
                    }
                }
                Some("toolResult") => {
                    feed.history_nested_calls(&mut tools, &value);
                    feed.history_tool(
                        &mut tools,
                        json!({
                            "type":"tool_execution_end", "toolCallId":value["toolCallId"],
                            "isError":value["isError"], "result": {"content":value["content"],"details":value["details"]}
                        }),
                    );
                }
                _ => {}
            }
        }
        feed.groups.current = None;
        feed.turn = TurnState::default();
        feed
    }
    fn history_nested_calls(&mut self, events: &mut Events, value: &Value) {
        let calls = value["nestedCalls"]["calls"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        for call in calls {
            let args = if call["arguments"].is_object() {
                call["arguments"].clone()
            } else {
                json!({})
            };
            self.history_tool(
                events,
                json!({
                    "type":"tool_execution_start", "toolName":call["name"],
                    "toolCallId":call["id"], "args":args,
                    "parentToolCallId":value["toolCallId"],
                }),
            );
            self.history_tool(
                events,
                json!({
                    "type":"tool_execution_end", "toolCallId":call["id"],
                    "isError":call["status"] != "ok", "durationMs":call["durationMs"],
                    "result": {"content":[{"type":"text","text":call["error"].as_str().unwrap_or_default()}],"details":{}},
                }),
            );
        }
    }

    // Replay only tool start/end metadata through the normal projection.
    // This does not dispatch requests or attach an interactive UI.
    fn history_tool(&mut self, events: &mut Events, event: Value) {
        for item in events.event(&event) {
            self.update(text(&item["method"]), &item["params"]);
        }
    }

    pub(super) fn empty(&self) -> bool {
        !(0..self.rows.len())
            .any(|id| self.visible(id) && !matches!(self.rows.get(id), Some(Entry::Summary(_))))
    }
    pub(super) fn user(&mut self, body: String) {
        self.groups.current = None;
        self.turn = TurnState::default();
        self.mark_changed();
        self.rows.push(Entry::User(body))
    }
    /// A steer message joins the open turn without starting a new one.
    pub(super) fn steer(&mut self, body: String) {
        self.mark_changed();
        self.rows.push(Entry::Steer(body))
    }
    pub(super) fn note(&mut self, failed: bool, body: impl Into<String>) {
        self.mark_changed();
        self.rows.push(Entry::Notice(failed, body.into()))
    }
    /// Rewrites notices that no longer apply, so they stop offering dead commands.
    pub(super) fn replace_notes(&mut self, prefix: &str, body: &str) {
        for row in &mut self.rows {
            if let Entry::Notice(_, old) = row
                && old.starts_with(prefix)
            {
                body.clone_into(old);
            }
        }
        self.mark_changed();
    }
    pub(super) fn last_answer(&self) -> Option<&str> {
        self.rows.iter().rev().find_map(|entry| match entry {
            Entry::Message(_, s) if !s.trim().is_empty() => Some(s.as_str()),
            _ => None,
        })
    }
    /// Keep extension notices and text widgets local to the foreground.
    /// They must never become prompts, approval labels or assistant replies.
    pub(super) fn extension_update(&mut self, packet: &Value) -> bool {
        if packet["type"] != "extension_ui_request" {
            return false;
        }
        let plain =
            |s: &str| crate::terminal_ui::clean(&kiana_tui::text::strip_terminal_sequences(s));
        let (kind, key, content) = match text(&packet["method"]) {
            "notify" => {
                let message = plain(text(&packet["message"]));
                if !message.trim().is_empty() {
                    let level = text(&packet["notifyType"]);
                    let label = match level {
                        "error" => "扩展错误",
                        "warning" => "扩展提醒",
                        _ => "扩展通知",
                    };
                    self.note(level == "error", format!("{label}  {message}"));
                }
                return true;
            }
            "setStatus" => (
                "状态",
                &packet["statusKey"],
                plain(text(&packet["statusText"])),
            ),
            "setWidget" => (
                "组件",
                &packet["widgetKey"],
                packet["widgetLines"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                    .map(plain)
                    .collect::<Vec<_>>()
                    .join("\n"),
            ),
            _ => return false,
        };
        if let Some(name) = key.as_str() {
            let slot = (kind, name.to_owned());
            if content.trim().is_empty() {
                self.extensions.remove(&slot);
            } else {
                self.extensions.insert(slot, content);
            }
        }
        true
    }

    pub(super) fn extension_lines(&self) -> impl Iterator<Item = String> + '_ {
        self.extensions
            .iter()
            .map(|((kind, key), content)| format!("扩展{kind} · {}   {content}", clip(key, 28)))
    }

    pub(super) fn conversation(&self) -> impl Iterator<Item = (&str, &str)> {
        self.rows.iter().filter_map(|entry| match entry {
            Entry::User(body) | Entry::Steer(body) => Some(("你", body.as_str())),
            Entry::Message(_, body) => Some(("Kiana", body.as_str())),
            _ => None,
        })
    }

    pub(super) fn history(&self) -> Vec<String> {
        self.rows
            .iter()
            .filter_map(|entry| match entry {
                Entry::User(s) | Entry::Steer(s) => Some(s.clone()),
                _ => None,
            })
            .collect()
    }
    pub(super) fn diff(&self, id: &Value) -> Option<Vec<diff_preview::FileChange>> {
        self.rows.iter().rev().find_map(|row| match row {
            Entry::Tool(item)
                if item["type"] == "fileChange"
                    && item["status"] != "failed"
                    && item["status"] != "declined"
                    && item["id"] == *id =>
            {
                Some(diff_preview::parse_changes(item))
            }
            _ => None,
        })
    }
    fn provider_failure(&mut self, message: &Value) {
        self.show_provider_failure(message);
    }

    fn show_provider_failure(&mut self, message: &Value) {
        use kiana_core::provider_diagnostic::{
            FailureKind, diagnose, endpoint_network_hint, hint, safe_detail,
        };
        let raw = message.as_str().unwrap_or("请求失败");
        if raw == crate::terminal_ui::events::OUTPUT_LIMIT_REFUSAL {
            self.note(true, raw);
            return;
        }
        if raw == crate::terminal_ui::events::OUTPUT_LIMIT_WARNING {
            let body = match self.locale {
                Locale::Chinese => "回答达到单次输出上限，尚未完成。可输入“继续”接着写。",
                Locale::English => raw,
            };
            self.note(true, body);
            return;
        }
        if kiana_core::content_retry::is_no_answer_failure(raw) {
            let body = if raw.contains("/model") {
                raw.to_owned()
            } else {
                kiana_core::content_retry::no_answer_failure_message(0)
            };
            self.note(true, body);
            return;
        }
        if raw.contains("input exceeds the context window before dispatch") {
            self.note(
                true,
                "输入超出上下文窗口。请先 /compact、缩短本次消息或换更大窗口的模型。",
            );
            return;
        }
        // 当场失败和重开会话看到的一样：上游原话留着，密钥遮掉。
        let detail = safe_detail(raw);
        let diagnosis = diagnose(raw);
        if diagnosis.kind == FailureKind::RequestAborted {
            self.note(true, diagnosis.explanation);
            return;
        }
        let body = if kiana_core::provider_diagnostic::kiana_quota_hint(raw).is_some() {
            hint(raw).unwrap_or_else(|| diagnosis.explanation.clone())
        } else if let Some(net) = endpoint_network_hint(raw) {
            format!("{net} 检查网络或代理后重试，或输入 /model 换一个模型。")
        } else {
            let extra = match diagnosis.kind {
                FailureKind::InsufficientBalance => " 输入 /model 换一个模型，或充值后重试。",
                FailureKind::QuotaExhausted
                | FailureKind::ModelOffline
                | FailureKind::RateLimited
                | FailureKind::ServiceError
                | FailureKind::Overloaded
                | FailureKind::RegionRestricted
                | FailureKind::InvalidRequest => " 输入 /model 换一个模型。",
                FailureKind::ContextTooLong => {
                    " 输入 /compact 压缩上下文，或输入 /model 换一个模型。"
                }
                FailureKind::Auth => " 输入 /login 重新填写。",
                FailureKind::VisionUnsupported | FailureKind::ImageRejected => {
                    " 输入 /model vision 换一个能看图的模型。"
                }
                FailureKind::ModalityUnsupported => " 输入 /model 换一个支持该类型的模型。",
                _ => "",
            };
            format!("{}{extra}", diagnosis.explanation)
        };
        self.note(true, body);
        let id = format!("provider-failure-{}", self.rows.len());
        self.rows.push(Entry::Tool(json!({
            "type":"providerFailure",
            "id":id,
            "status":"failed",
            "detail":detail
        })));
    }

    pub(super) fn update(&mut self, method: &str, params: &Value) {
        self.mark_changed();
        if method != "turn/completed" && self.turn.started_ms.is_none() {
            self.turn.started_ms = Some(
                params["startedAtMs"]
                    .as_u64()
                    .unwrap_or_else(kiana_config::cloud::now_ms),
            );
        }
        if method == "item/completed"
            && let Some(ms) = params["completedAtMs"].as_u64()
        {
            self.turn.ended_ms = Some(ms);
        }
        let item = &params["item"];
        match method {
            "item/started" if item["type"] == "agentMessage" => {
                let id = text(&item["id"]).to_owned();
                if let Some(s) = self.message(&id) {
                    s.clear();
                } else {
                    self.rows.push(Entry::Message(id, String::new()));
                }
            }
            "item/started" => self.start_tool(item),
            "item/completed" if item["type"] == "agentMessage" => {
                if let Some(s) = self.message(text(&item["id"])) {
                    *s = text(&item["text"]).to_owned()
                }
            }
            "item/completed" => self.end_tool(item),
            "item/agentMessage/delta" => {
                if let Some(s) = self.message(text(&params["itemId"])) {
                    s.push_str(text(&params["delta"]))
                }
            }
            "item/commandExecution/outputDelta" => {
                if let Some(tool) = self.tool(&params["itemId"]) {
                    let delta = text(&params["delta"]);
                    if let Value::String(s) = &mut tool["aggregatedOutput"] {
                        s.push_str(delta)
                    } else {
                        tool["aggregatedOutput"] = json!(delta)
                    }
                }
            }
            "turn/completed" => {
                self.end_thinking();
                self.groups.current = None;
                match text(&params["turn"]["status"]) {
                    "failed" if params["turn"]["error"]["kianaLoopStop"].is_string() => self
                        .loop_failure(
                            text(&params["turn"]["error"]["message"]),
                            text(&params["turn"]["error"]["kianaLoopStop"]),
                        ),
                    "failed" => self.provider_failure(&params["turn"]["error"]["message"]),
                    "interrupted" => self.note(false, "本轮已停止"),
                    _ => {}
                }
                self.finish_turn();
            }
            _ => {}
        }
    }
    fn finish_turn(&mut self) {
        let turn = std::mem::take(&mut self.turn);
        let ended = turn.ended_ms.unwrap_or_else(kiana_config::cloud::now_ms);
        let started = turn.started_ms.unwrap_or(ended);
        self.rows.push(Entry::Summary(turn_summary(
            started,
            ended,
            turn.tools,
            turn.changed.len(),
            self.locale,
        )));
    }
    fn tool(&mut self, id: &Value) -> Option<&mut Value> {
        self.rows.iter_mut().rev().find_map(|row| match row {
            Entry::Tool(item) if item["id"] == *id => Some(item),
            _ => None,
        })
    }
    fn message(&mut self, id: &str) -> Option<&mut String> {
        self.rows.iter_mut().rev().find_map(|entry| match entry {
            Entry::Message(key, s) if key == id => Some(s),
            _ => None,
        })
    }

    pub(super) fn toggle_all(&mut self) -> String {
        self.overrides.clear();
        self.expanded = !self.expanded;
        self.reveal_recent_summary();
        if !self.expanded
            && let Some(id) = self.focus
            && let Some(group) = self.group_of(id)
        {
            self.focus = Some(group);
        }
        if self.expanded {
            "已展开工具输出"
        } else {
            "已折叠工具输出"
        }
        .into()
    }

    pub(super) fn latest_tool(&self) -> Option<usize> {
        self.rows
            .iter()
            .rposition(|entry| matches!(entry, Entry::Tool(_)))
    }

    pub(super) fn tool_items(&self) -> impl Iterator<Item = &Value> {
        self.rows.iter().filter_map(|entry| match entry {
            Entry::Tool(item) => Some(item),
            _ => None,
        })
    }
}

#[cfg(test)]
mod block_tests;
#[cfg(test)]
mod tool_tests;
#[cfg(test)]
mod tool_text_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use kiana_server::{RpcExtensionUIRequest as Request, RpcNotifyType};

    #[test]
    fn notices_do_not_become_replies_prompts_or_approvals() {
        let mut feed = Feed::default();
        let notice = Request::notify("n", "\x1b[31m本地消息\x1b[0m", Some(RpcNotifyType::Warning));
        assert!(feed.extension_update(&json!(notice)));
        let screen = feed.viewport(Theme::Plain, 80, 20, &mut 0).lines.join("");
        assert!(screen.contains("扩展提醒") && screen.contains("本地消息"));
        assert!(!screen.contains("[31m"));
        assert!(feed.last_answer().is_none() && feed.history().is_empty());
        assert!(!feed.extension_update(&json!({"type":"extension_ui_request","method":"confirm"})));
        assert!(!feed.extension_update(&json!({"method":"notify"})));
    }

    #[test]
    fn status_and_widget_can_update_and_clear_the_same_key_independently() {
        let mut feed = Feed::default();
        let update = |s| json!(Request::set_status("s", "build", s));
        let widget = |lines| json!(Request::set_widget("w", "build", lines, None));
        assert!(feed.extension_update(&update(Some("构建中".into()))));
        assert!(feed.extension_update(&widget(Some(vec!["编译".into(), "测试".into()]))));
        assert!(feed.extension_update(&update(Some("\x1b[32m完成\x1b[0m".into()))));
        let lines = feed.extension_lines().collect::<Vec<_>>();
        assert_eq!(lines.len(), 2);
        assert!(
            lines
                .iter()
                .any(|s| s.ends_with("完成") && !s.contains("[32m"))
        );
        assert!(lines.iter().any(|s| s.ends_with("编译\n测试")));
        assert!(feed.extension_update(&update(None)));
        assert!(feed.extension_lines().next().unwrap().ends_with("测试"));
        assert!(feed.extension_update(&widget(None)));
        assert_eq!(feed.extension_lines().count(), 0);
    }

    #[test]
    fn repeated_hook_failures_merge_into_one_line_while_normal_hooks_add_nothing() {
        let mut feed = Feed::default();
        for i in 0..20 {
            let _ = feed.hook_notification(&json!({
                "type": "hook_notification",
                "hookEvent": "PreToolUse",
                "level": "warning",
                "message": format!("project command hook `sh missing.sh` exited with status 127: attempt {i}")
            }));
        }
        let screen = feed
            .viewport(Theme::Plain, 120, 40, &mut 0)
            .lines
            .join("\n");
        assert!(screen.contains("PreToolUse"), "{screen}");
        assert!(screen.contains("status 127"), "{screen}");
        assert!(screen.contains("20 次"), "{screen}");
        let lines: Vec<_> = screen
            .lines()
            .filter(|l| l.contains("钩子 PreToolUse"))
            .collect();
        assert_eq!(lines.len(), 1, "{lines:?}");

        // info 通知或正常钩子事件不在 Feed 里多出任何提示行。
        assert!(
            feed.hook_notification(
                &json!({"type":"hook_notification","level":"info","message":"ok"})
            )
            .is_none()
        );
        assert!(
            feed.hook_notification(&json!({"type":"hook_started","hookEvent":"PreToolUse"}))
                .is_none()
        );
        assert_eq!(feed.rows.len(), 1);
    }

    #[test]
    fn a_finished_batch_is_news_and_not_a_hook_warning() {
        let mut feed = Feed::default();
        feed.hook_notification(&json!({
            "type":"hook_notification","hookEvent":"work_batch","level":"info",
            "message":"Batch m 完成 · 已保存 2"
        }));
        let screen = feed
            .viewport(Theme::Plain, 120, 20, &mut 0)
            .lines
            .join("\n");
        assert!(screen.contains("Batch m 完成"), "{screen}");
        assert!(!screen.contains("钩子"), "{screen}");
    }
}
