//! The visible conversation is scoped to the current foreground. Keep
//! transient UI actions and tool previews out of the saved model context.
mod viewport;
use super::*;
use crate::terminal_ui::{prose, style::*};
use kiana_tui::text::visible_width;

#[derive(Default)]
pub(super) struct Feed {
    rows: Vec<Entry>,
    extensions: std::collections::BTreeMap<(&'static str, String), String>,
    pub(super) expanded: bool,
    overrides: HashSet<usize>,
    view: viewport::Position,
}

enum Entry {
    User(String),
    Message(String, String),
    Tool(Value),
    Notice(bool, String),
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
    item["changes"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|c| {
            let kind = match text(&c["kind"]["type"]) {
                "add" => "写入",
                "delete" => "删除",
                _ => "修改",
            };
            let moved = c["kind"]["move_path"]
                .as_str()
                .map(|name| format!(" → {name}"))
                .unwrap_or_default();
            format!("{kind}  {}{moved}\n{}", text(&c["path"]), text(&c["diff"]))
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn tool_title(item: &Value) -> String {
    match text(&item["type"]) {
        "commandExecution" => format!("运行  {}", text(&item["command"])),
        "fileChange" => {
            let list = item["changes"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|c| text(&c["path"]))
                .collect::<Vec<_>>();
            format!("文件  {}", list.join(" · "))
        }
        _ => {
            let name = text(&item["tool"]);
            let arg = ["path", "file_path", "pattern", "query"]
                .into_iter()
                .find_map(|key| item["arguments"][key].as_str())
                .unwrap_or_default();
            format!("{name}  {arg}")
        }
    }
}

// Output can be much longer than the conversation. Leave it in the event
// until the user expands the row or a failure needs to be explained.
fn tool_output(item: &Value) -> std::borrow::Cow<'_, str> {
    match text(&item["type"]) {
        "commandExecution" => text(&item["aggregatedOutput"]).into(),
        "fileChange" => changes(item).into(),
        _ => text(&item["contentItems"][0]["text"]).into(),
    }
}

impl Feed {
    pub(super) fn load(session: &AgentSession) -> Self {
        let mut feed = Self::default();
        for e in session.foreground_entries() {
            let Some(m) = e.message() else { continue };
            let Ok(value) = serde_json::to_value(m) else {
                continue;
            };
            let text = content(&value);
            match value["role"].as_str() {
                Some("user") if !text.is_empty() => feed.user(text),
                Some("assistant") if !text.trim().is_empty() => {
                    feed.rows.push(Entry::Message(String::new(), text))
                }
                _ => {}
            }
        }
        feed
    }
    pub(super) fn empty(&self) -> bool {
        self.rows.is_empty()
    }
    pub(super) fn user(&mut self, body: String) {
        self.rows.push(Entry::User(body))
    }
    pub(super) fn note(&mut self, failed: bool, body: impl Into<String>) {
        self.rows.push(Entry::Notice(failed, body.into()))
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

    pub(super) fn history(&self) -> Vec<String> {
        self.rows
            .iter()
            .filter_map(|entry| match entry {
                Entry::User(s) => Some(s.clone()),
                _ => None,
            })
            .collect()
    }
    pub(super) fn diff(&self, id: &Value) -> Option<String> {
        self.rows.iter().rev().find_map(|row| match row {
            Entry::Tool(item) if item["type"] == "fileChange" && item["id"] == *id => {
                Some(changes(item))
            }
            _ => None,
        })
    }
    pub(super) fn update(&mut self, method: &str, params: &Value) {
        let item = &params["item"];
        match method {
            "item/started" if item["type"] == "agentMessage" => {
                self.rows
                    .push(Entry::Message(text(&item["id"]).to_owned(), String::new()));
            }
            "item/started" => self.rows.push(Entry::Tool(item.clone())),
            "item/completed" if item["type"] == "agentMessage" => {
                if let Some(s) = self.message(text(&item["id"])) {
                    *s = text(&item["text"]).to_owned()
                }
            }
            "item/completed" => {
                if let Some(tool) = self.tool(&item["id"]) {
                    *tool = item.clone()
                }
            }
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
            "turn/completed" => match text(&params["turn"]["status"]) {
                "failed" => self.note(
                    true,
                    params["turn"]["error"]["message"]
                        .as_str()
                        .unwrap_or("请求失败"),
                ),
                "interrupted" => self.note(false, "本轮已停止"),
                _ => {}
            },
            _ => {}
        }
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
}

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
}
