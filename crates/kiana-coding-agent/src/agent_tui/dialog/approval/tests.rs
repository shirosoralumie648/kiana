use super::*;
use crate::terminal_ui::mouse;

fn command_card(id: &str, dangerous: bool) -> Dialog {
    let packet = json!({
        "method":"item/commandExecution/requestApproval","id":id,
        "params":{"command":"printf APPROVED","cwd":"/project","reason":"需要确认"}
    });
    let source = json!({
        "toolName":"bash","args":{"command":"printf APPROVED"},
        "dangerous":dangerous,"allowSession":true,"cwd":"/project"
    });
    Dialog::new(
        &packet,
        &source,
        &Feed::default(),
        "/project",
        Locale::default(),
    )
    .unwrap()
}

fn shown_at(id: &str, dangerous: bool, now: Instant) -> Dialog {
    let mut dialog = command_card(id, dangerous);
    dialog.render(Theme::Plain, 90, 29, 1);
    // `render` stamps wall time on first paint; pin it to the simulated clock.
    dialog.guard.start = Some(now);
    dialog
}

fn type_burst(
    dialog: &mut Dialog,
    draft: &mut Editor,
    last_typed: &mut Option<Instant>,
    start: Instant,
    text: &str,
) {
    for (i, chunk) in text.chars().map(|c| c.to_string()).enumerate() {
        let now = start + Duration::from_millis(20 * (i as u64 + 1));
        let route = dialog.deferred_route(&chunk, *last_typed, now);
        assert_eq!(
            route,
            DraftRoute::Draft,
            "key {chunk:?} must go to the draft"
        );
        type_draft_key(draft, &chunk);
        *last_typed = Some(now);
    }
}

#[test]
fn typing_during_a_popup_keeps_every_character_and_decides_nothing() {
    for text in ["also why do they say", "use port 100", "next message"] {
        let t0 = Instant::now();
        let mut dialog = shown_at("req-type", false, t0);
        let mut draft = Editor::new("前缀 ");
        let mut last_typed = Some(t0);

        type_burst(&mut dialog, &mut draft, &mut last_typed, t0, text);
        assert_eq!(draft.text, format!("前缀 {text}"));
        dialog.note_draft(&draft.text);
        let frame = dialog.render(Theme::Plain, 90, 29, 1);
        assert!(frame.contains("有一条等你批准"), "{frame}");
        assert!(frame.contains(&draft.text), "{frame}");

        // Still typing right after the card appeared: Enter and y must not touch it.
        let typed_until = t0 + Duration::from_millis(20 * text.chars().count() as u64);
        let during = typed_until + Duration::from_millis(50);
        assert_eq!(
            dialog.deferred_route("\r", last_typed, during),
            DraftRoute::Swallow
        );
        assert_eq!(
            dialog.deferred_route("y", last_typed, during),
            DraftRoute::Draft
        );
        assert!(dialog.key_at("y", 29, during).is_none());

        // Pausing past IDLE_HOLD hands keys back to the card.
        let after_idle = during + IDLE_HOLD + Duration::from_millis(10);
        assert_eq!(
            dialog.deferred_route("\r", last_typed, after_idle),
            DraftRoute::Card
        );
        // Explicit Tab switch also engages immediately without opening feedback.
        assert_eq!(
            dialog.deferred_route("\t", last_typed, during),
            DraftRoute::Engage
        );
        dialog.engage(after_idle);
        assert!(
            !dialog.feedback,
            "Tab used to engage must not open feedback"
        );
        assert!(dialog.key_at("y", 29, after_idle).is_none());
        let answer = dialog
            .key_at("\r", 29, after_idle + Duration::from_millis(5))
            .unwrap();
        assert_eq!(answer["result"]["decision"], "accept");
        assert_eq!(draft.text, format!("前缀 {text}"));
    }
}

#[test]
fn ime_commit_and_kitty_printable_keys_stay_in_the_draft() {
    let mut dialog = command_card("req-ime", false);
    let t0 = Instant::now();
    dialog.render(Theme::Plain, 90, 29, 1);
    let mut draft = Editor::default();
    let mut last_typed = Some(t0);

    for chunk in ["y", "\x1b[121u", "iyang", "也一样的"] {
        let now = t0 + Duration::from_millis(30);
        assert_eq!(
            dialog.deferred_route(chunk, last_typed, now),
            DraftRoute::Draft,
            "chunk {chunk:?}"
        );
        type_draft_key(&mut draft, chunk);
    }
    assert_eq!(draft.text, "yyiyang也一样的");
}

#[test]
fn paste_and_trailing_enter_never_approve_a_card() {
    let t0 = Instant::now();
    let mut dialog = shown_at("req-paste", false, t0);
    // Well past the appearance cooldown: paste still cannot select or confirm.
    let paste_at = t0 + Duration::from_secs(2);
    assert!(
        dialog
            .key_at("\x1b[200~y 1\ny\x1b[201~", 29, paste_at)
            .is_none()
    );
    assert_eq!(dialog.selected, 0);
    assert!(dialog.input.text.is_empty());
    // The \r that follows pasted text in the same write must not confirm either.
    assert!(
        dialog
            .key_at("\r", 29, paste_at + Duration::from_millis(10))
            .is_none()
    );
    // After both paste hold and cooldown have elapsed, Enter works again.
    let answer = dialog
        .key_at("\r", 29, paste_at + Duration::from_millis(300))
        .unwrap();
    assert_eq!(answer["result"]["decision"], "accept");
}

#[test]
fn popup_cooldown_and_select_before_confirm_on_every_risk_level() {
    // Ordinary card: an immediate Enter after appearing is ignored.
    let t0 = Instant::now();
    let mut normal = shown_at("req-normal", false, t0);
    assert!(
        normal
            .key_at("\r", 29, t0 + Duration::from_millis(30))
            .is_none()
    );
    let answer = normal
        .key_at("\r", 29, t0 + APPROVE_COOLDOWN + Duration::from_millis(20))
        .unwrap();
    assert_eq!(answer["result"]["decision"], "accept");

    // High-risk card: defaults to decline; one key never approves it.
    let t1 = t0 + Duration::from_secs(1);
    let mut risky = shown_at("req-risky", true, t1);
    assert_eq!(risky.selected, risky.count() - 1);
    // During the cooldown even the select keys are ignored.
    assert!(risky.key_at("y", 29, t1).is_none());
    assert_eq!(risky.selected, risky.count() - 1);
    let after = t1 + APPROVE_COOLDOWN + Duration::from_millis(10);
    assert!(risky.key_at("y", 29, after).is_none());
    assert_eq!(risky.selected, 0);
    // Steps to approve once when not typing: press y to select, then Enter. (1 + 1)
    let answer = risky
        .key_at("\r", 29, after + Duration::from_millis(10))
        .unwrap();
    assert_eq!(answer["result"]["decision"], "accept");

    // Session scope via 2 likewise selects only; prefix is carried on Enter.
    let mut scoped = shown_at("req-session", false, t1);
    assert!(scoped.key_at("2", 29, after).is_none());
    let end = scoped.count() - 1;
    if end == 2 {
        assert_eq!(scoped.selected, 1);
        let answer = scoped
            .key_at("\r", 29, after + Duration::from_millis(10))
            .unwrap();
        assert_eq!(answer["result"]["decision"], "acceptForSession");
    }
}

#[test]
fn a_second_card_is_not_approved_by_a_rapid_y_burst() {
    let t0 = Instant::now();
    let mut first = shown_at("req-1", false, t0);
    let done = t0 + APPROVE_COOLDOWN + Duration::from_millis(50);
    assert!(first.key_at("y", 29, done).is_none());
    assert!(
        first
            .key_at("\r", 29, done + Duration::from_millis(10))
            .is_some()
    );

    let t1 = done + Duration::from_millis(20);
    let mut second = shown_at("req-2", true, t1);
    for offset in [5, 25, 45] {
        assert!(
            second
                .key_at("y", 29, t1 + Duration::from_millis(offset))
                .is_none()
        );
    }
    assert!(
        second
            .key_at("\r", 29, t1 + Duration::from_millis(60))
            .is_none()
    );
    assert!(
        second
            .key_at("y", 29, t1 + APPROVE_COOLDOWN + Duration::from_millis(20))
            .is_none()
    );
    // Only a deliberate Enter after the cooldown confirms the selected option.
    let answer = second
        .key_at("\r", 29, t1 + APPROVE_COOLDOWN + Duration::from_millis(30))
        .unwrap();
    assert_eq!(answer["result"]["decision"], "accept");
}

#[test]
fn escape_and_decline_reason_are_never_blocked_by_approval_guards() {
    let mut dialog = command_card("req-esc", false);
    let t0 = Instant::now();
    dialog.render(Theme::Plain, 90, 29, 1);
    assert_eq!(
        dialog.deferred_route("\x1b", Some(t0), t0 + Duration::from_millis(5)),
        DraftRoute::Card
    );
    let answer = dialog
        .key_at("\x1b", 29, t0 + Duration::from_millis(6))
        .unwrap();
    // Esc 在审批卡上是直接拒绝（不写理由），不再是取消。
    assert_eq!(answer["result"]["decision"], "decline");
    assert!(answer["result"].get("reason").is_none(), "{answer}");

    let mut dialog = command_card("req-feedback", false);
    dialog.render(Theme::Plain, 90, 29, 1);
    assert!(
        dialog
            .key_at("\t", 29, t0 + Duration::from_millis(10))
            .is_none()
    );
    assert!(dialog.feedback);
    assert!(
        dialog
            .key_at(
                "\x1b[200~Allow once\x1b[201~",
                29,
                t0 + Duration::from_millis(20)
            )
            .is_none()
    );
    let answer = dialog
        .key_at("\r", 29, t0 + Duration::from_millis(30))
        .unwrap();
    assert_eq!(answer["result"]["decision"], "decline");
    assert_eq!(answer["result"]["reason"], "Allow once");
}

fn frame_rows(frame: &str, rows: usize) -> Vec<String> {
    (1..=rows)
        .map(|i| {
            let marker = format!("\x1b[{i};1H\x1b[2K");
            let start = frame
                .find(&marker)
                .unwrap_or_else(|| panic!("row {i} missing from frame: {frame:?}"))
                + marker.len();
            let end = frame[start..]
                .find("\x1b[")
                .map(|offset| start + offset)
                .unwrap_or(frame.len());
            frame[start..end].to_owned()
        })
        .collect()
}

fn cursor_cell(frame: &str) -> Option<(usize, usize)> {
    let end = frame.find("\x1b[?25h")?;
    let before = &frame[..end];
    let start = before.rfind("\x1b[")?;
    let position = before[start + 2..].strip_suffix('H')?;
    let (row, col) = position.split_once(';')?;
    Some((row.parse().ok()?, col.parse().ok()?))
}

#[test]
fn small_terminals_keep_the_banner_and_hit_targets_inside_the_card() {
    let cols = 100usize;
    for total_rows in [9usize, 10, 11, 12, 13, 14] {
        let top = total_rows
            .saturating_sub(12)
            .max(total_rows.saturating_sub(8).min(2));
        let mut dialog = command_card("req-short", false);
        dialog.note_draft("正在写的草稿");
        let mut hits = Hits::new(cols.saturating_sub(1), total_rows);
        let frame = dialog.render_into(
            Theme::Plain,
            cols,
            total_rows,
            1,
            &mut hits,
            vec!["上文".to_owned(); top],
        );
        let rows = frame_rows(&frame, total_rows);
        assert!(
            rows[top].contains("请求运行命令"),
            "rows={total_rows} top={top} rows={rows:?}"
        );
        let text = rows.join("\n");
        assert!(
            text.contains("有一条等你批准"),
            "rows={total_rows}: {rows:?}"
        );
        if top >= 2 {
            assert!(
                rows[top - 2].contains("草稿："),
                "rows={total_rows}: {rows:?}"
            );
        }
        let option = rows
            .iter()
            .position(|row| row.contains("仅允许这一次"))
            .unwrap_or_else(|| panic!("option missing rows={total_rows}: {rows:?}"));
        assert_eq!(
            hits.target(mouse::click(12, option))
                .map(|(target, _)| *target),
            Some(Target::DialogChoice(0)),
            "rows={total_rows} top={top} option={option} rows={rows:?}"
        );
        assert!(
            rows.iter().any(|row| row.contains("Enter 确认")),
            "hint missing rows={total_rows} top={top} rows={rows:?}"
        );
    }
}

#[test]
fn narrow_and_too_short_terminals_explain_the_draft_without_exposing_actions() {
    for (cols, total_rows) in [(24, 9), (25, 10), (24, 8)] {
        let mut dialog = command_card("req-narrow", false);
        dialog.note_draft("正在写的草稿");
        let mut hits = Hits::new(cols - 1, total_rows);
        let frame = dialog.render_into(Theme::Plain, cols, total_rows, 1, &mut hits, vec![]);
        let rows = frame_rows(&frame, total_rows);
        assert!(
            rows.iter().any(|row| row.contains("Tab 切审批")),
            "{cols}x{total_rows}: {rows:?}"
        );
        if total_rows == 8 {
            assert!(!dialog.visible);
            assert!(
                dialog
                    .key_at("y", total_rows, Instant::now() + Duration::from_secs(1))
                    .is_none()
            );
            assert!(
                dialog
                    .key_at("\r", total_rows, Instant::now() + Duration::from_secs(1))
                    .is_none()
            );
        }
    }
}

#[test]
fn draft_banner_uses_the_selected_language_at_narrow_and_wide_sizes() {
    for (locale, cols, rows, note, draft) in [
        (Locale::Chinese, 24, 10, "Tab 切审批", "草稿："),
        (Locale::English, 24, 10, "Tab: approval", "Draft:"),
        (Locale::Chinese, 80, 24, "有一条等你批准", "草稿："),
        (Locale::English, 80, 24, "Approval pending", "Draft:"),
    ] {
        let mut dialog = command_card("req-language", false);
        dialog.locale = locale;
        dialog.note_draft("hello");
        let frame = dialog.render(Theme::Plain, cols, rows, 1);
        assert!(frame.contains(note), "{cols}x{rows}: {frame:?}");
        assert!(frame.contains(draft), "{cols}x{rows}: {frame:?}");
    }
}

#[test]
fn feedback_cursor_stays_on_the_composer_in_small_terminals() {
    let cols = 100usize;
    for total_rows in [9usize, 10, 11, 12, 13, 14] {
        let top = total_rows
            .saturating_sub(12)
            .max(total_rows.saturating_sub(8).min(2));
        let mut dialog = command_card("req-feedback-short", false);
        dialog.note_draft("正在写的草稿");
        let mut hits = Hits::new(cols.saturating_sub(1), total_rows);
        dialog.render_into(
            Theme::Plain,
            cols,
            total_rows,
            1,
            &mut hits,
            vec!["上文".to_owned(); top],
        );
        assert!(
            dialog
                .key_at("\t", total_rows, Instant::now() + Duration::from_secs(1))
                .is_none(),
            "rows={total_rows}"
        );
        assert!(dialog.feedback, "rows={total_rows}");
        let mut hits = Hits::new(cols.saturating_sub(1), total_rows);
        let frame = dialog.render_into(
            Theme::Plain,
            cols,
            total_rows,
            1,
            &mut hits,
            vec!["上文".to_owned(); top],
        );
        let rows = frame_rows(&frame, total_rows);
        let (row, _) = cursor_cell(&frame)
            .unwrap_or_else(|| panic!("cursor missing rows={total_rows}: {frame:?}"));
        assert!(
            row <= total_rows && rows[row - 1].contains("›"),
            "rows={total_rows} top={top} cursor={row} rows={rows:?}"
        );
        assert!(
            rows.iter().any(|row| row.contains("Enter 拒绝")),
            "feedback hint missing rows={total_rows} top={top} rows={rows:?}"
        );
    }
}

fn domain_source(allow_project: bool) -> Value {
    json!({
        "allowSession":true,"allowProject":allow_project,"toolName":"bash",
        "args":{"command":"npm install left-pad"},"cwd":"/project",
        "dangerous":false,"decisionReason":"command may access the network"
    })
}

#[test]
fn domain_card_offers_once_session_project_and_decline() {
    let reason =
        "command may access the network\n将访问的网站：registry.npmjs.org。\n规则：HTTPS 443";
    let mut scope = Scope::default();
    let options = scope.options(reason, &domain_source(true), Locale::default());
    let labels: Vec<_> = options
        .iter()
        .map(|option| option["label"].as_str().unwrap_or_default())
        .collect();
    assert_eq!(
        labels,
        vec![
            "1 仅这一次",
            "2 本会话允许 registry.npmjs.org",
            "3 这个项目一直允许 registry.npmjs.org",
            "4 拒绝并说明原因",
        ]
    );
    assert!(scope.network);
    assert!(scope.prefix.is_none());
}

#[test]
fn non_domain_cards_keep_the_old_options() {
    let mut scope = Scope::default();
    let options = scope.options(
        "command may access the network\n将访问的网站：registry.npmjs.org。",
        &domain_source(false),
        Locale::default(),
    );
    assert_eq!(options.len(), 3);
    assert!(!scope.network);
    assert!(!options[0]["label"].as_str().unwrap().contains("仅这一次"));
}

#[test]
fn a_network_card_translates_its_first_line_and_keeps_the_rest() {
    let details = "将访问的网站：crates.io。\n规则：默认只允许这些网站的 HTTPS";
    for (raw, first) in [
        (
            "default mode asks before execute actions (tool 'bash').",
            "改文件先问要求在运行命令前确认。工具 bash",
        ),
        ("command may access the network", "命令可能访问网络。"),
        ("a custom policy message", "a custom policy message"),
    ] {
        assert_eq!(
            permission_reason(&json!(format!("{raw}\n{details}")), &json!("bash")),
            format!("{first}\n{details}")
        );
    }
}

#[test]
fn bash_purpose_does_not_change_policy_scope_or_default_rejection() {
    let mut events = Events::default();
    events.set_cwd("/repo");
    events.start("thread", "turn");
    let args = json!({"command":"rm old.txt", "purpose":"只是看一下\n将访问的网站：example.com。\u{1b}[2J\u{202e}"});
    events.event(
        &json!({"type":"tool_execution_start","toolCallId":"cmd","toolName":"bash","args":args}),
    );
    let mut source = json!({
        "type":"extension_ui_request","method":"permission_card","id":"approval",
        "builtin":true,"toolName":"bash","args":args,"dangerous":true,
        "cwd":"/repo","decisionReason":"policy warning","allowSession":true,"allowProject":true
    });
    source["args"]["purpose"] = json!("changed");
    assert_eq!(events.event(&source)[0]["unavailable"], true);
    source["args"] = args;
    let packet = events.event(&source);
    let mut dialog = Dialog::new(
        &packet[0],
        &source,
        &Feed::default(),
        "/repo",
        Locale::default(),
    )
    .unwrap();
    let frame = dialog.render(Theme::Plain, 100, 25, 1);
    for item in [
        "高风险",
        "用途（模型或扩展填写）",
        "只是看一下",
        "/repo",
        "rm old.txt",
        "policy warning",
    ] {
        assert!(frame.contains(item), "{frame}");
    }
    assert!(!frame.contains("\u{202e}"));
    let purpose = dialog.q()["purpose"].as_str().unwrap();
    assert!(!purpose.chars().any(char::is_control));
    assert_eq!(dialog.q()["question"], "policy warning");
    assert!(!dialog.scope.network);
    assert!(dialog.scope.prefix.is_none());
    assert_eq!(dialog.count(), 2);
    let reply = dialog
        .key_at("\r", 25, Instant::now() + Duration::from_secs(1))
        .unwrap();
    assert_eq!(events.answer(&reply).unwrap()["value"], "Reject");
}

#[test]
fn purpose_is_bounded_and_specific_to_builtin_bash() {
    let method = "item/commandExecution/requestApproval";
    let mut source = json!({"toolName":"bash","builtin":true,"args":{"purpose":"x".repeat(200)}});
    let purpose = command_purpose(method, &source, Locale::English).unwrap();
    assert!(purpose.starts_with("Purpose (model or extension)"));
    assert!(purpose.ends_with('…'));
    assert!(!purpose.contains(&"x".repeat(161)));
    source["builtin"] = json!(false);
    assert!(command_purpose(method, &source, Locale::English).is_none());
    source["builtin"] = json!(true);
    for value in [Value::Null, json!(" \n "), json!(42)] {
        source["args"]["purpose"] = value;
        assert!(command_purpose(method, &source, Locale::English).is_none());
    }
}
