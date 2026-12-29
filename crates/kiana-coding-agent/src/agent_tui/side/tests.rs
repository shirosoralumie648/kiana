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
fn local_side_turn_survives_stale_state_and_failed_close() {
    let mut side = Side::default();
    side.open();
    assert!(!side.has_local_content());
    side.input = Editor::new("unfinished");
    assert!(side.has_local_content());
    side.input = Editor::default();
    side.ask_local("first");
    side.apply_state(&json!({"open": false, "running": false}));
    assert!(side.has_local_content());

    side.closing = Some("close-request".into());
    assert!(!side.finish_requested_close(&json!({"id": "old", "success": true})));
    assert!(side.finish_requested_close(&json!({"id": "close-request", "success": false})));
    assert!(side.has_local_content());
    side.closing = Some("retry-close".into());
    assert!(side.finish_requested_close(&json!({"id": "retry-close", "success": true})));
    assert!(!side.has_local_content());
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
    let mut safe_side = Side::default();
    safe_side.apply_state(&json!({
        "open": true,
        "messages": [["user", "问题一段"], ["assistant", "答案二"]],
    }));
    assert_eq!(frame, safe_side.render(Theme::Plain, 80, 24, "", 0));
    // The frame itself controls cursor visibility and synchronized updates; the
    // generic stripper does not recognize these private-mode sequences.
    let frame = frame
        .replace("\x1b[?2026h", "")
        .replace("\x1b[?2026l", "")
        .replace("\x1b[?25h", "")
        .replace("\x1b[?25l", "");
    assert!(
        !frame.contains("\x1b[31m"),
        "transcript must not inject SGR"
    );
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
