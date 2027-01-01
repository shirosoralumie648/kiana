use super::*;
use kiana_config::settings::schema::ThinkingDisplay;

#[test]
fn plan_reminder_info_is_visible_as_a_notice() {
    let mut feed = Feed::default();
    let index = feed.hook_notification(&json!({
        "type": "hook_notification", "hookEvent": "plan_reminder", "level": "info",
        "message": "计划仍有步骤；发送继续原计划"
    }));
    assert_eq!(index, Some(0));
    assert!(matches!(&feed.rows[0], Entry::Notice(false, body) if body.contains("继续原计划")));
}

fn screen(feed: &mut Feed) -> String {
    feed.viewport(Theme::Plain, 80, 24, &mut 0).lines.join("\n")
}

fn finish(feed: &mut Feed, id: &str, kind: &str, status: &str) {
    let mut item = json!({
        "id": id, "type": "dynamicToolCall", "tool": kind, "status": status,
        "arguments": {"path": format!("{id}.rs")}, "contentItems":[{"text": format!("OUTPUT_{id}")}]
    });
    if kind == "bash" {
        item["type"] = json!("commandExecution");
        item["command"] = json!("ls -la");
        item["aggregatedOutput"] = json!("COMMAND_OUTPUT");
    }
    let mut start = item.clone();
    start["status"] = json!("inProgress");
    feed.update("item/started", &json!({"item": start}));
    feed.update("item/completed", &json!({"item": item}));
}

#[test]
fn group_keeps_pending_failures_and_refusals_visible() {
    let mut feed = Feed::default();
    feed.set_tools(ToolDisplay::Grouped);
    for name in ["a", "b", "c"] {
        finish(&mut feed, name, "read", "completed");
    }
    finish(&mut feed, "d", "bash", "completed");
    finish(&mut feed, "e", "read", "failed");
    finish(&mut feed, "f", "read", "declined");
    finish(&mut feed, "g", "read", "inProgress");
    let collapsed = screen(&mut feed);
    assert!(
        collapsed.contains("读取 a.rs、b.rs、c.rs 等 3 个文件，运行 1 条命令 ▸"),
        "{collapsed}"
    );
    assert!(collapsed.contains("失败") && collapsed.contains("OUTPUT_e"));
    assert!(collapsed.contains("已拒绝") && collapsed.contains("进行中"));
    assert!(collapsed.contains("a.rs") && collapsed.contains("b.rs") && collapsed.contains("c.rs"));
    assert!(!collapsed.contains("ls -la") && !collapsed.contains("OUTPUT_a"));
    feed.toggle_tool(0, 0);
    let open = screen(&mut feed);
    for key in ["a.rs", "b.rs", "c.rs", "ls -la"] {
        assert!(open.contains(key), "{open}");
    }
    assert!(!open.contains("OUTPUT_b"));
    feed.toggle_tool(3, 0);
    let inspected = screen(&mut feed);
    assert!(inspected.contains("OUTPUT_b") && !inspected.contains("OUTPUT_a"));
    feed.update("turn/completed", &json!({"turn":{"status":"completed"}}));
    finish(&mut feed, "next", "read", "completed");
    assert!(screen(&mut feed).contains("next.rs"));
    assert!(screen(&mut feed).contains("等 3 个文件"));
}

#[test]
fn keyboard_focus_skips_hidden_children_and_preserves_the_selected_row() {
    let mut feed = Feed::default();
    feed.user("request".into());
    finish(&mut feed, "a", "read", "completed");
    finish(&mut feed, "b", "read", "completed");
    feed.note(false, "result");
    feed.move_focus(true);
    feed.move_focus(true);
    assert_eq!(feed.focus, Some(1));
    feed.toggle_tool(feed.focus.unwrap(), 1);
    feed.move_focus(false);
    assert!(
        feed.block_text(feed.focus.unwrap())
            .unwrap()
            .contains("OUTPUT_a")
    );
    assert!(screen(&mut feed).contains("›"));
    feed.toggle_tool(1, 0);
    assert_eq!(feed.focus, Some(1));
    feed.move_focus(false);
    assert_eq!(
        feed.block_text(feed.focus.unwrap()).as_deref(),
        Some("result")
    );
    feed.move_focus(false);
    assert!(!feed.focused());
}

fn thinking(kind: &str, delta: &str) -> Value {
    json!({"type":"message_update","assistantMessageEvent":{
        "type":kind, "contentIndex":0, "delta":delta, "partial":{"content":[{
            "type":"thinking","thinkingSignature":"NEVER_SHOW","thinking":"sample"
        }]}
    }})
}

#[test]
fn thinking_visibility_is_independent_of_tool_preferences_and_saved_messages() {
    for mode in [
        ThinkingDisplay::Hidden,
        ThinkingDisplay::Collapsed,
        ThinkingDisplay::Expanded,
    ] {
        let mut feed = Feed::default();
        feed.thinking.display = mode;
        feed.thinking_packet(&thinking("thinking_start", ""));
        feed.thinking_packet(&thinking("thinking_delta", "first\nlast"));
        let live = screen(&mut feed);
        assert_eq!(live.contains("思考中"), mode != ThinkingDisplay::Hidden);
        assert_eq!(live.contains("last"), mode != ThinkingDisplay::Hidden);
        assert!(!live.contains("first") && !live.contains("NEVER_SHOW"));
        feed.thinking_packet(&thinking("thinking_end", ""));
        feed.toggle_all();
        let done = screen(&mut feed);
        assert_eq!(done.contains("思考了"), mode != ThinkingDisplay::Hidden);
        assert_eq!(done.contains("first"), mode == ThinkingDisplay::Expanded);
        if mode == ThinkingDisplay::Collapsed {
            feed.toggle_tool(0, 0);
            assert!(screen(&mut feed).contains("first"));
            assert_eq!(feed.block_text(0).as_deref(), Some("first\nlast"));
        }
        assert!(feed.history().is_empty() && feed.last_answer().is_none());
    }
}

#[test]
fn redacted_replay_does_not_reach_the_screen_or_clipboard() {
    let mut feed = Feed::default();
    feed.thinking.display = ThinkingDisplay::Expanded;
    feed.thinking_message(
        &json!({"content":[
            {"type":"thinking","thinking":"private", "redacted":true},
            {"type":"thinking","thinkingSignature":"opaque"},
            {"type":"thinking","thinking":"summary"}
        ]}),
        true,
    );
    let text = screen(&mut feed);
    assert!(text.contains("summary"));
    assert!(!text.contains("private") && !text.contains("opaque"));
    assert!(feed.block_text(0).is_none());
    assert!(feed.block_text(1).is_none());
}

#[test]
fn replayed_provider_errors_redact_secrets_and_live_tips_keep_tui_commands() {
    let mut feed = Feed::default();
    feed.provider_failure(&json!("401 Unauthorized: bad key sk-LIVESECRET"));
    let live = screen(&mut feed);
    assert!(
        live.contains("密钥无效或没有权限") && live.contains("/login"),
        "{live}"
    );

    let mut feed = Feed::default();
    feed.update("turn/completed", &json!({"turn":{"status":"failed","error":{"message":"weird boom api_key=sk-replaySecret42 failed"}}}));
    feed.provider_failure(&json!("weird boom api_key=sk-replaySecret42 failed"));
    let replayed = screen(&mut feed);
    assert!(!replayed.contains("sk-replaySecret42"), "{replayed}");
    for entry in &feed.rows {
        if let Entry::Tool(item) = entry {
            let d = item["detail"].as_str().unwrap_or("");
            assert!(!d.contains("sk-replaySecret42"), "{d}");
        }
    }

    let mut feed = Feed::default();
    feed.provider_failure(&json!("Kiana Cloud weekly quota reached (HTTP 429)"));
    let quota = screen(&mut feed);
    assert!(
        quota.contains("本周") && quota.contains("kiana devices usage"),
        "{quota}"
    );
}

fn wide_screen(feed: &mut Feed) -> String {
    feed.viewport(Theme::Plain, 200, 24, &mut 0)
        .lines
        .join("\n")
}

#[test]
fn output_limit_offers_continue_in_the_selected_language() {
    for (locale, reason, action) in [
        (Locale::Chinese, "达到单次输出上限", "继续"),
        (Locale::English, "output limit", "continue"),
    ] {
        let mut feed = Feed::default();
        feed.set_locale(locale);
        feed.update(
            "turn/completed",
            &json!({"turn":{"status":"failed","error":{"message":crate::terminal_ui::events::OUTPUT_LIMIT_WARNING}}}),
        );
        let visible = screen(&mut feed);
        assert!(
            visible.contains(reason) && visible.contains(action),
            "{visible}"
        );
        assert!(!visible.contains("/compact"), "{visible}");
    }
}

#[test]
fn no_answer_failure_shows_chinese_guidance_in_live_and_replayed_paths() {
    let mut feed = Feed::default();
    let exhausted = kiana_core::content_retry::no_answer_failure_message(2);
    feed.update(
        "turn/completed",
        &json!({"turn":{"status":"failed","error":{"message":exhausted}}}),
    );
    let live = wide_screen(&mut feed);
    assert!(live.contains("模型没有给出回答"), "{live}");
    assert!(live.contains("已自动重试 2 次"), "{live}");
    assert!(live.contains("/model"), "{live}");
    assert!(
        !feed
            .rows
            .iter()
            .any(|entry| matches!(entry, Entry::Tool(item) if item["type"] == "providerFailure")),
        "无回答失败不应走脱敏兜底的 providerFailure 行"
    );

    let mut feed = Feed::default();
    feed.provider_failure(&json!("模型没有给出回答"));
    let bare = wide_screen(&mut feed);
    assert!(bare.contains("模型没有给出回答"), "{bare}");
    assert!(bare.contains("重试"), "{bare}");
    assert!(bare.contains("/model"), "{bare}");

    let mut feed = Feed::default();
    feed.provider_failure(&json!("模型没有给出回答"));
    let replayed = wide_screen(&mut feed);
    assert!(replayed.contains("模型没有给出回答"), "{replayed}");
    assert!(replayed.contains("重试"), "{replayed}");
    assert!(replayed.contains("/model"), "{replayed}");
}

#[test]
fn retried_partial_message_stays_in_one_row() {
    let mut feed = Feed::default();
    feed.update(
        "item/started",
        &json!({"item":{"id":"m1","type":"agentMessage"}}),
    );
    feed.update(
        "item/agentMessage/delta",
        &json!({"itemId":"m1","delta":"半截"}),
    );
    feed.update(
        "item/completed",
        &json!({"item":{"id":"m1","type":"agentMessage","text":"半截","status":"failed"}}),
    );
    feed.update(
        "item/started",
        &json!({"item":{"id":"m1","type":"agentMessage"}}),
    );
    feed.update(
        "item/agentMessage/delta",
        &json!({"itemId":"m1","delta":"完整回答"}),
    );
    feed.update(
        "item/completed",
        &json!({"item":{"id":"m1","type":"agentMessage","text":"完整回答","status":"completed"}}),
    );
    let rows: Vec<_> = feed
        .rows
        .iter()
        .filter(|entry| matches!(entry, Entry::Message(id, _) if id == "m1"))
        .collect();
    assert_eq!(rows.len(), 1);
    let shown = screen(&mut feed);
    assert!(shown.contains("完整回答"), "{shown}");
    assert!(!shown.contains("半截"), "{shown}");
}

#[test]
fn provider_failures_explain_common_cases_without_raw_json() {
    let cases = [
        (
            "402 Payment Required: insufficient balance",
            "账户余额不足",
            "充值或换用其他模型",
        ),
        ("429 quota exceeded", "请求额度已用完", "等待额度重置"),
        (
            "400 context_length_exceeded: maximum context length",
            "当前对话太长",
            "压缩上下文",
        ),
        (
            "400 content_policy_violation: blocked by safety",
            "请求内容被服务方拦截",
            "修改内容",
        ),
        (
            "403 region not supported in your country",
            "当前地区不支持",
            "换用其他模型",
        ),
        (
            "404 model not found: model_offline",
            "这个模型在上游不存在",
            "换一个模型",
        ),
        ("429 rate limit exceeded", "上游限流", "稍后重试"),
    ];
    for (raw, explanation, next_step) in cases {
        let mut feed = Feed::default();
        feed.provider_failure(&json!(raw));
        let shown = wide_screen(&mut feed);
        assert!(shown.contains(explanation), "{raw}: {shown}");
        assert!(shown.contains(next_step), "{raw}: {shown}");
        assert!(!shown.contains("Payment Required"), "{raw}: {shown}");
        assert!(!shown.contains("quota exceeded"), "{raw}: {shown}");
        assert!(!shown.contains("context_length"), "{raw}: {shown}");
        assert!(!shown.contains("content_policy"), "{raw}: {shown}");
        assert!(!shown.contains("region not supported"), "{raw}: {shown}");
        assert!(!shown.contains("model_offline"), "{raw}: {shown}");
        assert!(!shown.contains("rate limit"), "{raw}: {shown}");
        let detail = feed
            .rows
            .iter()
            .find_map(|entry| match entry {
                Entry::Tool(item) if item["type"] == "providerFailure" => item["detail"].as_str(),
                _ => None,
            })
            .unwrap_or_default();
        assert!(!detail.is_empty(), "{raw} 应有错误详情");
    }
}

#[test]
fn fallback_switch_is_announced_once_without_hook_duplicate() {
    let mut feed = Feed::default();
    let packet = json!({
        "type":"fallback_model_switched",
        "from":"primary","to":"backup",
        "reason":"insufficient_balance","attempts":0,
        "warning":"主模型余额不足，这次由备用模型回答"
    });
    assert!(feed.fallback_switched(&packet));
    assert!(!feed.fallback_switched(&json!({"type":"message_update"})));
    assert!(
        feed.hook_notification(&json!({
            "type":"hook_notification","hookEvent":"fallback_models",
            "level":"warning","message":"switched"
        }))
        .is_none()
    );
    let shown = screen(&mut feed);
    assert_eq!(
        shown.matches("主模型余额不足，这次由备用模型回答").count(),
        1
    );
    assert!(!shown.contains("钩子 fallback_models"), "{shown}");
    assert!(shown.contains("primary → backup"), "{shown}");

    let mut old = Feed::default();
    assert!(old.fallback_switched(&json!({
        "type":"fallback_model_switched", "warning":"旧版切换提示"
    })));
    assert!(screen(&mut old).contains("旧版切换提示"));
    let mut unsafe_text = Feed::default();
    assert!(unsafe_text.fallback_switched(&json!({
        "type":"fallback_model_switched", "from":"primary\u{1b}[31m\nforged\r\t\u{202e}", "to":"backup",
        "warning":"主模型连不上，这次由备用模型回答"
    })));
    let Entry::Notice(_, body) = &unsafe_text.rows[0] else {
        panic!("expected a fallback notice");
    };
    for character in ['\u{1b}', '\n', '\r', '\t', '\u{202e}'] {
        assert!(!body.contains(character), "{body:?}");
    }
    assert!(body.contains("primary forged"), "{body:?}");
}
