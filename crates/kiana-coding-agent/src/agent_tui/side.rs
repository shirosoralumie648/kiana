//! `/side` 旁路提问浮层：独立会话，不打断主任务，独立费用。
//!
//! 旁路走 legacy RPC 的 `side_*` 命令；它的事件是 `{"type":"side_event"}`，
//! 不进主会话的事件流。这里只放 UI 状态和按键/渲染。
use super::*;
use crate::terminal_ui::style::*;
use kiana_session_core::work_protocol::sanitize::sanitize_text;
use kiana_tui::text::visible_width;

#[derive(Default)]
pub(super) struct Side {
    open: bool,
    input: Editor,
    messages: Vec<(String, String)>,
    pub(super) running: bool,
    model: Option<String>,
    cost: f64,
    tokens: f64,
    readonly_tools: bool,
    error: String,
    notice: String,
    scroll: usize,
    answer: String,
}

pub(super) async fn send(rpc: &mut Rpc, command: &str, mut payload: Value) -> Result<(), String> {
    payload["type"] = json!(command);
    payload["id"] = json!(Uuid::new_v4().to_string());
    rpc.send(&payload).await.map_err(|e| e.to_string())
}

fn side_error_message(error: &str) -> String {
    let next = if error.contains("No API key") || error.contains("authentication") {
        "请检查模型凭据后重试"
    } else if error.contains("already processing") {
        "请稍候当前回答结束，或关闭后重新打开旁路"
    } else if error.contains("No model") || error.contains("Unknown model") {
        "请先选择一个可用模型"
    } else {
        "请检查模型设置后重试"
    };
    format!("旁路请求失败：{error}。{next}。")
}

impl Side {
    pub(super) fn is_open(&self) -> bool {
        self.open
    }

    pub(super) fn open(&mut self) {
        self.open = true;
        self.error.clear();
    }

    pub(super) fn close(&mut self) {
        self.open = false;
        self.error.clear();
        self.notice.clear();
        self.scroll = 0;
        self.input = Editor::default();
    }

    fn ask_local(&mut self, text: &str) {
        self.messages.push(("user".into(), text.to_string()));
        self.running = true;
        self.error.clear();
        self.scroll = 0;
    }

    fn apply_state(&mut self, data: &Value) {
        self.open = data["open"].as_bool().unwrap_or(false);
        if !self.open {
            return;
        }
        self.model = data["model"].as_str().map(str::to_owned);
        self.running = data["running"].as_bool().unwrap_or(false);
        self.readonly_tools = data["readonlyTools"].as_bool().unwrap_or(false);
        self.cost = data["cost"].as_f64().unwrap_or(0.0);
        self.tokens = data["tokens"]["total"].as_f64().unwrap_or(0.0);
        self.answer = data["visibleAnswer"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        self.messages = data["messages"]
            .as_array()
            .map(|items| {
                items
                    .iter()
                    .filter_map(|item| {
                        let pair = item.as_array()?;
                        Some((
                            pair.first()?.as_str()?.to_string(),
                            pair.get(1)?.as_str()?.to_string(),
                        ))
                    })
                    .collect()
            })
            .unwrap_or_default();
    }

    fn apply_retry_end(&mut self, event: &Value) {
        if event["success"] == true {
            self.error.clear();
        }
    }

    async fn request_state(&self, rpc: &mut Rpc) {
        let _ = send(rpc, "side_state", json!({})).await;
    }

    /// 分流旁路事件和 `side_*` 的 response。返回 true 表示这个包是旁路的。
    pub(super) async fn receive(&mut self, rpc: &mut Rpc, packet: &Value) -> bool {
        if packet["type"] == "side_event" {
            let event = &packet["event"];
            match event["type"].as_str().unwrap_or_default() {
                "agent_start" => self.running = true,
                "agent_settled" => {
                    self.running = false;
                    self.request_state(rpc).await;
                }
                "message_end" | "turn_end" => {
                    if event["message"]["stopReason"] == "error" {
                        self.error = side_error_message(
                            event["message"]["errorMessage"]
                                .as_str()
                                .unwrap_or("模型没有返回回答"),
                        );
                    }
                    self.request_state(rpc).await;
                }
                "auto_retry_end" => self.apply_retry_end(event),
                "side_error" => {
                    self.running = false;
                    self.error =
                        side_error_message(event["error"].as_str().unwrap_or("旁路提问失败"));
                }
                _ => {}
            }
            return true;
        }
        if packet["type"] != "response" {
            return false;
        }
        let command = packet["command"].as_str().unwrap_or_default();
        if !command.starts_with("side_") {
            return false;
        }
        if packet["success"] == false {
            self.running = false;
            self.error = side_error_message(packet["error"].as_str().unwrap_or("旁路请求失败"));
            return true;
        }
        match command {
            "side_open" | "side_state" | "side_abort" | "side_set_tools" | "side_set_model" => {
                self.apply_state(&packet["data"]);
            }
            "side_close" => self.close(),
            "side_bring_back" => self.notice = "已把这段结论带回主对话".into(),
            _ => {}
        }
        true
    }

    pub(super) async fn command(&mut self, rpc: &mut Rpc, args: &str) -> Result<(), String> {
        let args = args.trim();
        let was_open = self.is_open();
        if args == "close" || args == "exit" {
            if self.running {
                let _ = send(rpc, "side_abort", json!({})).await;
            }
            let _ = send(rpc, "side_close", json!({})).await;
            self.close();
            return Ok(());
        }
        if let Some(rest) = args.strip_prefix("tools ") {
            let enabled = match rest.trim() {
                "on" | "开" => true,
                "off" | "关" => false,
                _ => return Err("用法：/side tools on|off".into()),
            };
            if !was_open {
                self.open();
                send(rpc, "side_open", json!({})).await?;
            }
            self.readonly_tools = enabled;
            send(rpc, "side_set_tools", json!({ "enabled": enabled })).await?;
            return Ok(());
        }
        if let Some(rest) = args.strip_prefix("model ") {
            let model = rest.trim();
            if model.is_empty() {
                return Err("用法：/side model <provider/model>".into());
            }
            if !was_open {
                self.open();
                send(rpc, "side_open", json!({})).await?;
            }
            send(rpc, "side_set_model", json!({ "model": model })).await?;
            return Ok(());
        }
        if args.is_empty() {
            self.open();
            if was_open {
                self.request_state(rpc).await;
            } else {
                send(rpc, "side_open", json!({})).await?;
            }
            return Ok(());
        }
        self.ask_local(args);
        if was_open {
            send(rpc, "side_prompt", json!({ "message": args })).await?;
        } else {
            self.open();
            send(rpc, "side_open", json!({ "message": args })).await?;
        }
        Ok(())
    }

    pub(super) async fn key(&mut self, rpc: &mut Rpc, key: &str) -> Result<(), String> {
        let is = |s| matches_key(key, s);
        if is("escape") || is("ctrl+c") {
            if self.running {
                let _ = send(rpc, "side_abort", json!({})).await;
            }
            self.close();
            return Ok(());
        }
        if is("ctrl+b") {
            if self.answer.trim().is_empty() {
                self.notice = "还没有可带回的答案".into();
            } else {
                send(
                    rpc,
                    "side_bring_back",
                    json!({ "text": self.answer.clone() }),
                )
                .await?;
            }
            return Ok(());
        }
        if is("ctrl+t") {
            let enabled = !self.readonly_tools;
            self.readonly_tools = enabled;
            send(rpc, "side_set_tools", json!({ "enabled": enabled })).await?;
            return Ok(());
        }
        if is("enter") {
            let text = self.input.text.trim().to_string();
            self.input = Editor::default();
            if !text.is_empty() {
                self.ask_local(&text);
                send(rpc, "side_prompt", json!({ "message": text })).await?;
            }
            return Ok(());
        }
        if is("up") {
            self.scroll = self.scroll.saturating_add(1);
            return Ok(());
        }
        if is("down") {
            self.scroll = self.scroll.saturating_sub(1);
            return Ok(());
        }
        if is("pageUp") {
            self.scroll = self.scroll.saturating_add(8);
            return Ok(());
        }
        if is("pageDown") {
            self.scroll = self.scroll.saturating_sub(8);
            return Ok(());
        }
        self.input.key(key);
        Ok(())
    }

    pub(super) fn render(
        &self,
        t: Theme,
        cols: usize,
        rows: usize,
        progress: &str,
        pending: usize,
    ) -> String {
        let inset = usize::from(cols >= 28) + usize::from(cols >= 74);
        let w = cols.saturating_sub(2 * inset + 1).max(20);
        let mut lines: Vec<String> = Vec::new();

        lines.push(pair(
            &format!(
                "{}  {}",
                t.ink(Strong, "旁路提问"),
                t.ink(Hint, "独立会话，不打断主任务")
            ),
            &t.ink(Hint, "Esc 关闭"),
            w,
        ));
        let model = self.model.as_deref().unwrap_or("—");
        let stats = format!(
            "费用 ${:.4} · tokens {}",
            self.cost,
            self.tokens.round() as u64
        );
        if w >= 48 {
            lines.push(pair(
                &format!("{} {}", t.ink(Hint, "模型"), t.ink(Text, model)),
                &t.ink(Hint, &stats),
                w,
            ));
        } else {
            lines.push(format!(
                "{} {}  {}",
                t.ink(Hint, "模型"),
                t.ink(Text, &clip(model, w.saturating_sub(24))),
                t.ink(Hint, &stats)
            ));
        }

        let tools = if self.readonly_tools {
            t.ink(Mint, "开")
        } else {
            t.ink(Hint, "关")
        };
        let mut status = format!(
            "{} {}   {} ",
            t.ink(Hint, "只读工具"),
            tools,
            t.ink(Hint, "主任务")
        );
        if progress.is_empty() {
            status.push_str(&t.ink(Hint, "空闲"));
        } else {
            status.push_str(&t.ink(Text, progress));
        }
        if pending > 0 {
            status.push_str(&format!("  {}", t.ink(Peach, &format!("待审批 {pending}"))));
        }
        lines.push(status);
        lines.push(t.ink(
            Hint,
            "Esc 关闭 · Ctrl+B 带回结论 · Ctrl+T 只读工具 · Enter 发送",
        ));
        lines.push(t.rule(w));

        let mut body: Vec<String> = Vec::new();
        for (role, text) in &self.messages {
            let clean = sanitize_text(text, &[]);
            let label = if role == "assistant" { "旁路" } else { "你" };
            let tone = if role == "assistant" { Mint } else { Blue };
            for (i, line) in wrap(&clean, w.saturating_sub(4)).into_iter().enumerate() {
                if i == 0 {
                    body.push(format!("{} {}", t.ink(tone, label), line));
                } else {
                    body.push(format!("    {line}"));
                }
            }
            body.push(String::new());
        }
        if body.is_empty() {
            body.push(t.ink(Hint, "输入问题后按 Enter 发送。"));
        }

        let view = self.input.lines(w.saturating_sub(2), 3);
        let mut bottom: Vec<String> = Vec::new();
        for line in &view.lines {
            bottom.push(format!("{} {}", t.ink(Mint, "›"), line));
        }
        if !self.notice.is_empty() {
            bottom.push(t.ink(Peach, &clip(&self.notice, w)));
        }
        if !self.error.is_empty() {
            bottom.push(t.ink(Red, &clip(&self.error, w)));
        }

        let body_height = rows.saturating_sub(lines.len() + bottom.len() + 1).max(1);
        let cursor_y = lines.len() + body_height + 1 + view.cursor.1;
        lines.extend(tail(&body, self.scroll, body_height).iter().cloned());
        lines.push(String::new());
        lines.extend(bottom);
        let cursor_x = inset + visible_width("› ") + view.cursor.0;
        t.frame(&lines, cols, rows, Some((cursor_x, cursor_y)))
    }
}

impl Ui {
    /// 计划编辑器优先于旁路浮层；两者都没有时交回主界面。
    pub(super) fn plan_or_side_frame(
        &mut self,
        t: Theme,
        cols: usize,
        rows: usize,
    ) -> Option<String> {
        if let Some(edit) = &self.plan_editor {
            return Some(edit.render(t, cols, rows, &self.notice, &mut self.hits));
        }
        if self.side.is_open() {
            return Some(self.side_frame(t, cols, rows));
        }
        None
    }

    fn side_frame(&self, t: Theme, cols: usize, rows: usize) -> String {
        let w = cols.saturating_sub(2).max(20);
        let progress = if self.events.active() {
            let label = self.progress.label(w).trim().to_string();
            if label.is_empty() {
                "运行中".to_string()
            } else {
                label
            }
        } else {
            String::new()
        };
        let pending = self.approvals.cards.len() + self.dialogs.len();
        self.side.render(t, cols, rows, &progress, pending)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kiana_tui::text::strip_terminal_sequences;

    fn state() -> Value {
        json!({
            "open": true,
            "model": "fixture/terminal-fixture",
            "running": false,
            "readonlyTools": true,
            "cost": 0.25,
            "tokens": {"total": 42},
            "visibleAnswer": "最后的答案",
            "messages": [["user", "问一句"], ["assistant", "答一句"]],
        })
    }

    fn frame_rows(frame: &str) -> Vec<String> {
        frame
            .split('\x1b')
            .filter_map(|part| part.split_once("[2K").map(|(_, row)| row.to_string()))
            .collect()
    }

    #[test]
    fn side_state_updates_fields_and_renders_its_own_stats() {
        let mut side = Side::default();
        side.apply_state(&state());
        assert!(side.is_open());
        assert_eq!(side.model.as_deref(), Some("fixture/terminal-fixture"));
        assert!(side.readonly_tools);
        assert_eq!(side.cost, 0.25);
        assert_eq!(side.tokens, 42.0);
        assert_eq!(side.answer, "最后的答案");
        assert_eq!(side.messages.len(), 2);

        let text = strip_terminal_sequences(&side.render(Theme::Plain, 80, 24, "执行工具 × 1", 2));
        for needle in [
            "旁路提问",
            "独立会话，不打断主任务",
            "模型 fixture/terminal-fixture",
            "费用 $0.2500 · tokens 42",
            "只读工具 开",
            "主任务 执行工具 × 1",
            "待审批 2",
            "Ctrl+B",
            "Ctrl+T",
            "Esc 关闭",
            "问一句",
            "答一句",
        ] {
            assert!(text.contains(needle), "missing {needle:?} in {text}");
        }
    }

    #[test]
    fn side_render_sanitizes_control_characters_from_transcripts() {
        let mut side = Side::default();
        side.apply_state(&json!({
            "open": true,
            "messages": [["user", "问题\u{7}一\u{1b}[31m段"], ["assistant", "答案\u{8}二"]],
        }));
        let frame = side.render(Theme::Plain, 80, 24, "", 0);
        let text = strip_terminal_sequences(&frame);
        assert!(text.contains("问题"));
        assert!(text.contains("答案"));
        assert!(!text.contains('\u{7}'));
        assert!(!text.contains('\u{8}'));
        assert!(!text.contains("[31m"));
        for control in ['\u{7}', '\u{8}', '\u{1b}'] {
            assert!(!text.contains(control), "control character {control:?}");
        }
    }

    #[test]
    fn side_render_fits_every_width_with_cjk() {
        let mut side = Side::default();
        side.apply_state(&json!({
            "open": true,
            "model": "fixture/terminal-fixture",
            "cost": 0.5,
            "tokens": {"total": 1234},
            "messages": [
                ["user", "请用中文解释一下这个很长的旁路问题，看看它会不会把浮层撑破，再多写一点字。"],
                ["assistant", "这是中文回答，同样很长很长，用来检查窄终端里的换行和截断是不是都守住了边界。"]
            ],
        }));
        for cols in [60usize, 80, 120, 200] {
            let frame = side.render(Theme::Plain, cols, 30, "正在思考", 0);
            let rows = frame_rows(&frame);
            assert_eq!(rows.len(), 30, "one row per screen row at {cols} columns");
            for row in &rows {
                assert!(
                    visible_width(row) <= cols,
                    "row too wide at {cols}: {row:?}"
                );
            }
            let text = strip_terminal_sequences(&frame);
            assert!(text.contains("旁路提问"), "missing title at {cols}");
            assert!(text.contains("中文"), "missing CJK body at {cols}");
        }
    }

    #[test]
    fn side_close_clears_overlay_state() {
        let mut side = Side::default();
        side.apply_state(&state());
        side.notice = "已把这段结论带回主对话".into();
        side.error = "出错了".into();
        side.scroll = 4;
        side.input = Editor::new("半句");
        side.close();
        assert!(!side.is_open());
        assert_eq!(side.scroll, 0);
        assert!(side.input.text.is_empty());
        assert!(side.notice.is_empty());
        assert!(side.error.is_empty());
    }

    #[test]
    fn successful_retry_clears_error_but_failed_retry_keeps_it() {
        let mut side = Side::default();
        side.error = "请求失败".into();
        side.apply_retry_end(&json!({"success": false}));
        assert_eq!(side.error, "请求失败");
        side.apply_retry_end(&json!({"success": true}));
        assert!(side.error.is_empty());
    }

    #[test]
    fn side_errors_explain_the_next_step_in_chinese() {
        let mut side = Side::default();
        side.apply_state(&state());
        side.error = side_error_message("Agent is already processing a prompt");
        let text = strip_terminal_sequences(&side.render(Theme::Plain, 100, 24, "", 0));
        assert!(text.contains("旁路请求失败"));
        assert!(text.contains("请稍候当前回答结束"));

        side.error = side_error_message("凭据无效");
        assert!(side.error.contains("凭据无效"));
        assert!(side.error.contains("请检查模型设置后重试"));
    }
}
