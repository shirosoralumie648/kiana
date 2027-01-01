use super::*;

impl Dialog {
    fn key(&mut self, key: &str, rows: usize) -> Option<Value> {
        self.key_at(key, rows, Instant::now())
    }
}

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
    let now = Instant::now() + Duration::from_secs(2);
    let answer = dialog.key_at("\r", 24, now).unwrap();
    assert_eq!(answer["result"]["decision"], "decline");
    let reply = client.answer(&answer).unwrap();
    assert_eq!(reply["value"], "Reject");
    assert_eq!(reply.get("cancelled"), None);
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

/// 审批卡刚出现时不收回车，等一会儿再按。
fn enter_after_pause(dialog: &mut Dialog, rows: usize) -> Option<Value> {
    dialog.key_at("\r", rows, Instant::now() + Duration::from_secs(2))
}

#[test]
fn outside_read_cards_offer_directory_and_mention_labels() {
    for tool in ["read", "grep", "find", "ls"] {
        let mut client = Events::default();
        client.set_cwd("/repo");
        client.start("t", "1");
        let args = json!({"path":"/outside/a.txt"});
        client.event(
            &json!({"type":"tool_execution_start","toolCallId":"c1","toolName":tool,"args":args}),
        );
        let ev = json!({"type":"extension_ui_request","method":"permission_card","id":"rd",
            "toolName":tool,"args":args,"cwd":"/repo","decisionReason":"read is outside the workspace",
            "allowSession":true,"readDirectory":"/outside","readMentioned":true});
        let pk = client.event(&ev);
        let mut d = Dialog::new(&pk[0], &ev, &Feed::default(), "/repo", Locale::default()).unwrap();
        let screen = d.render(Theme::Plain, 80, 30, 1);
        assert!(screen.contains("只读这个文件"), "{screen}");
        assert!(screen.contains("本会话可以读这个文件夹"), "{screen}");
        assert!(screen.contains("你提到的文件"), "{screen}");
        assert_eq!(d.selected, 2);
        assert!(enter_after_pause(&mut d, 30).is_some());
    }
}

#[test]
fn outside_read_directory_choice_maps_to_allow_read_directory() {
    let mut client = Events::default();
    client.set_cwd("/repo");
    client.start("t", "1");
    let args = json!({"path":"/outside/a.txt"});
    client.event(
        &json!({"type":"tool_execution_start","toolCallId":"c1","toolName":"read","args":args}),
    );
    let ev = json!({"type":"extension_ui_request","method":"permission_card","id":"rd2",
        "toolName":"read","args":args,"cwd":"/repo","decisionReason":"read is outside the workspace",
        "allowSession":true,"readDirectory":"/outside","readMentioned":false});
    let pk = client.event(&ev);
    let mut d = Dialog::new(&pk[0], &ev, &Feed::default(), "/repo", Locale::default()).unwrap();
    d.render(Theme::Plain, 80, 30, 1);
    let later = Instant::now() + Duration::from_secs(2);
    assert!(d.key_at("2", 30, later).is_none());
    let ans = enter_after_pause(&mut d, 30).unwrap();
    let reply = client.answer(&ans).unwrap();
    assert_eq!(reply["value"], "Allow read directory");
    assert_eq!(reply["cancelled"], Value::Null);
}

#[test]
fn overridden_read_uses_full_argument_card_instead_of_read_preview() {
    for tool in ["read", "ls"] {
        let mut client = Events::default();
        client.set_cwd("/repo");
        client.start("t", "1");
        let args = json!({"file_path":"/outside/secret.txt","limit":5});
        client.event(
            &json!({"type":"tool_execution_start","toolCallId":"c1","toolName":tool,"args":args}),
        );
        let ev = json!({"type":"extension_ui_request","method":"permission_card","id":"custom-read",
            "toolName":tool,"builtin":false,"args":args,"cwd":"/repo",
            "decisionReason":"custom read requires approval",
            "allowSession":true,"readDirectory":"/outside","readMentioned":true});
        let pk = client.event(&ev);
        assert_eq!(pk[0]["method"], "item/tool/requestApproval", "{tool}");
        let mut d = Dialog::new(&pk[0], &ev, &Feed::default(), "/repo", Locale::default()).unwrap();
        let screen = d.render(Theme::Plain, 80, 30, 1);
        assert!(
            screen.contains(&format!("请求调用工具 · {tool}")),
            "{screen}"
        );
        assert!(screen.contains("/outside/secret.txt"), "{screen}");
        assert!(screen.contains("limit"), "{screen}");
        assert!(!screen.contains("读取工作区外路径"), "{screen}");
        assert!(!screen.contains("你提到的文件"), "{screen}");
        assert!(!screen.contains("只读这个文件"), "{screen}");
        assert!(!screen.contains("本会话可以读这个文件夹"), "{screen}");
        assert_eq!(d.selected, 2);
        let ans = enter_after_pause(&mut d, 30).unwrap();
        assert_eq!(ans["result"]["decision"], "decline");
    }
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
    let later = Instant::now() + Duration::from_secs(2);
    let asked = dialog.selected;
    assert!(dialog.key("3", 24).is_none());
    assert_eq!(dialog.selected, asked, "卡片刚出现时按 3 不能选中放行");
    assert!(dialog.key_at("3", 24, later).is_none());
    let project = enter_after_pause(&mut dialog, 24).unwrap();
    assert_eq!(project["result"], json!({"decision":"acceptForProject"}));
    assert_eq!(client.answer(&project).unwrap()["value"], "Allow project");
    let (_, mut dialog) = open_domain("run2");
    dialog.render(Theme::Plain, 80, 24, 1);
    let later = Instant::now() + Duration::from_secs(2);
    assert!(dialog.key_at("2", 24, later).is_none());
    assert_eq!(
        enter_after_pause(&mut dialog, 24).unwrap()["result"],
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

fn strip_ansi(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch != '\x1b' {
            out.push(ch);
            continue;
        }
        if chars.peek() == Some(&'[') {
            chars.next();
            while let Some(&next) = chars.peek() {
                chars.next();
                if ('@'..='~').contains(&next) {
                    break;
                }
            }
        }
    }
    out
}

fn frame_rows(raw: &str, rows: usize) -> Vec<String> {
    let mut out = Vec::with_capacity(rows);
    for index in 1..=rows {
        let marker = format!("\x1b[{index};1H");
        let start = raw
            .find(&marker)
            .map(|at| at + marker.len())
            .unwrap_or(raw.len());
        let end = if index == rows {
            raw[start..]
                .find("\x1b[?2026l")
                .map(|at| start + at)
                .unwrap_or(raw.len())
        } else {
            let next = format!("\x1b[{};1H", index + 1);
            raw[start..]
                .find(&next)
                .map(|at| start + at)
                .unwrap_or(raw.len())
        };
        out.push(strip_ansi(&raw[start..end]));
    }
    out
}

/// 准备一个带真实文件的审批卡：工具启动事件同时进入 Events 和 Feed，
/// 这样 fileChange 请求能拿到按整份文件算出来的预览。
fn file_dialog(files: &[(&str, &str)], tool: &str, args: Value) -> (tempfile::TempDir, Dialog) {
    let dir = tempfile::tempdir().unwrap();
    for (name, content) in files {
        let path = dir.path().join(name);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).unwrap();
        }
        std::fs::write(path, content).unwrap();
    }
    let cwd = dir.path().to_str().unwrap();
    let mut client = Events::default();
    client.set_cwd(cwd);
    client.start("session", "turn");
    let start = client.event(&json!({
        "type":"tool_execution_start","toolCallId":"call-1","toolName":tool,"args":args.clone()
    }));
    let mut feed = Feed::default();
    for packet in start {
        feed.update("item/started", &packet["params"]);
    }
    let event = json!({
        "type":"extension_ui_request","method":"permission_card","id":"approve",
        "builtin":true,"worker":false,"localEditPreviewId":"call-1",
        "toolName":tool,"args":args,"cwd":cwd,"decisionReason":"Ask"
    });
    let request = client.event(&event);
    let (approval, items) = request.split_last().unwrap();
    for item in items {
        assert_eq!(item["method"], "item/started");
        feed.update("item/started", &item["params"]);
    }
    let dialog = Dialog::new(approval, &event, &feed, cwd, Locale::default()).unwrap();
    (dir, dialog)
}

fn assert_frame_fits(raw: &str, rows: usize, cols: usize) {
    for line in frame_rows(raw, rows) {
        assert!(
            kiana_tui::text::visible_width(&line) <= cols,
            "{cols} 列超宽：{line:?}"
        );
    }
}

#[test]
fn readme_example_preview_shows_real_lines_at_25_60_and_120_columns() {
    let args = json!({
        "path":"README.md",
        "edits":[{"oldText":"Hello","newText":"Hello Kiana"}]
    });
    for (cols, rows) in [(25, 24), (60, 16), (120, 16)] {
        let (_dir, mut dialog) = file_dialog(
            &[("README.md", "# Hello Kiana Kiana\n")],
            "edit",
            args.clone(),
        );
        let raw = dialog.render(Theme::Plain, cols, rows, 1);
        assert!(raw.contains("\x1b[4m"), "{cols} 列应给改动的字加下划线");
        assert!(raw.contains("\x1b[24m"), "{cols} 列下划线应结束");
        let screen = strip_ansi(&raw);
        if cols == 25 {
            // 窄屏会把长行折成多行，但新增行和删除行的内容都不能被截掉。
            assert!(screen.contains("1   - # Hello"), "{screen}");
            assert!(screen.contains("  1 + # Hello"), "{screen}");
            assert!(screen.contains("Kiana Kiana Kiana"), "{screen}");
        } else {
            assert!(screen.contains("1   - # Hello Kiana Kiana"), "{screen}");
            assert!(
                screen.contains("  1 + # Hello Kiana Kiana Kiana"),
                "{screen}"
            );
        }
        assert_frame_fits(&raw, rows, cols);
    }
}

#[test]
fn long_change_keeps_one_removed_and_added_line_per_page_at_25_60_and_120_columns() {
    let old: String = (0..40).map(|i| format!("line-{i:02}-000000\n")).collect();
    let new = old.to_uppercase();
    let args = json!({
        "path":"long.txt",
        "edits":[{"oldText":old,"newText":new}]
    });
    for (cols, rows) in [(25, 24), (60, 16), (120, 16)] {
        let (_dir, mut dialog) = file_dialog(&[("long.txt", old.as_str())], "edit", args.clone());
        let raw = dialog.render(Theme::Plain, cols, rows, 1);
        let screen = strip_ansi(&raw);
        assert!(screen.contains("line-00-000000"), "{cols}: {screen}");
        assert!(screen.contains("LINE-00-000000"), "{cols}: {screen}");
        assert!(screen.contains("还有"), "{cols}: {screen}");
        assert!(screen.contains("PgDn"), "{cols}: {screen}");
        assert_eq!(dialog.page_height, rows - 6, "{cols}");
        assert!(dialog.preview_overflow, "{cols}");
        assert!(!dialog.preview_full, "{cols}");
        assert_frame_fits(&raw, rows, cols);

        // 第一次 PgDn 从完整内容的开头看起，之后按可见高度翻页。
        dialog.key("\x1b[6~", rows);
        assert!(dialog.preview_full, "{cols}");
        assert_eq!(dialog.scroll, 0, "{cols}");
        let raw = dialog.render(Theme::Plain, cols, rows, 1);
        let screen = strip_ansi(&raw);
        if cols == 25 {
            assert!(screen.contains("1–"), "{cols}: {screen}");
        } else {
            assert!(
                screen.contains(&format!("1–{} /", rows - 6)),
                "{cols}: {screen}"
            );
        }
        assert_frame_fits(&raw, rows, cols);

        dialog.key("\x1b[6~", rows);
        assert_eq!(dialog.scroll, rows - 6, "{cols}");
        let raw = dialog.render(Theme::Plain, cols, rows, 1);
        let screen = strip_ansi(&raw);
        if cols == 25 {
            assert!(screen.contains("19–"), "{cols}: {screen}");
        } else {
            assert!(
                screen.contains(&format!("{}–{} /", rows - 5, 2 * (rows - 6))),
                "{cols}: {screen}"
            );
        }
        assert_frame_fits(&raw, rows, cols);

        // 一直翻到最后一页，末尾新增行必须能看到。
        let mut raw = dialog.render(Theme::Plain, cols, rows, 1);
        for _ in 0..200 {
            if dialog.scroll >= dialog.max_scroll {
                break;
            }
            dialog.key("\x1b[6~", rows);
            raw = dialog.render(Theme::Plain, cols, rows, 1);
        }
        let screen = strip_ansi(&raw);
        assert!(screen.contains("LINE-39-000000"), "{cols}: {screen}");
        assert_eq!(dialog.scroll, dialog.max_scroll, "{cols}");
        assert_frame_fits(&raw, rows, cols);
    }
}

#[test]
fn draft_banner_keeps_long_diff_scrollable_in_short_terminals() {
    let old: String = (0..40).map(|i| format!("line-{i:02}-000000\n")).collect();
    let new = old.to_uppercase();
    let args = json!({"path":"long.txt", "edits":[{"oldText":old,"newText":new}]});
    for (cols, rows) in [(25, 9), (80, 10), (80, 12), (80, 24)] {
        let (_dir, mut dialog) = file_dialog(&[("long.txt", old.as_str())], "edit", args.clone());
        dialog.note_draft("正在写的草稿");
        let mut raw = dialog.render(Theme::Plain, cols, rows, 1);
        assert!(strip_ansi(&raw).contains("Tab"), "{cols}x{rows}: {raw}");
        assert!(dialog.page_height > 0, "{cols}x{rows}");
        for _ in 0..200 {
            if dialog.preview_full && dialog.scroll >= dialog.max_scroll {
                break;
            }
            dialog.key("\x1b[6~", rows);
            raw = dialog.render(Theme::Plain, cols, rows, 1);
        }
        assert!(
            strip_ansi(&raw).contains("LINE-39-000000"),
            "{cols}x{rows}: {raw}"
        );
        assert_frame_fits(&raw, rows, cols);
    }
}

#[test]
fn multi_block_preview_keeps_both_blocks_visible_at_25_60_and_120_columns() {
    let mut lines: Vec<String> = (0..40).map(|i| format!("line-{i:02}-000000\n")).collect();
    lines[1] = "old-first-0000\n".into();
    lines[30] = "old-second-000\n".into();
    let content = lines.concat();
    let args = json!({
        "path":"blocks.txt",
        "edits":[
            {"oldText":"old-first-0000","newText":"new-first-0000"},
            {"oldText":"old-second-000","newText":"new-second-000"}
        ]
    });
    for (cols, rows) in [(25, 24), (60, 16), (120, 16)] {
        let (_dir, mut dialog) =
            file_dialog(&[("blocks.txt", content.as_str())], "edit", args.clone());
        let raw = dialog.render(Theme::Plain, cols, rows, 1);
        let screen = strip_ansi(&raw);
        for text in [
            "old-first-0000",
            "new-first-0000",
            "old-second-000",
            "new-second-000",
        ] {
            assert!(screen.contains(text), "{cols} 列缺少 {text}: {screen}");
        }
        assert!(screen.contains("还有"), "{cols}: {screen}");
        assert!(screen.contains("PgDn"), "{cols}: {screen}");
        assert_frame_fits(&raw, rows, cols);
    }
}

#[test]
fn preview_failure_is_stated_on_the_card_without_a_fake_fragment() {
    let args = json!({
        "path":"notes.md",
        "edits":[{"oldText":"absent","newText":"changed"}]
    });
    let (_dir, mut dialog) = file_dialog(&[("notes.md", "actual\n")], "edit", args);
    let raw = dialog.render(Theme::Plain, 80, 24, 1);
    let screen = strip_ansi(&raw);
    assert!(screen.contains("无法预览：匹配失败："), "{screen}");
    assert!(screen.contains("修改  notes.md"), "{screen}");
    assert!(!screen.contains("@@"), "{screen}");
    assert!(!screen.contains("1   -"), "{screen}");
    assert!(!screen.contains("1   +"), "{screen}");
    assert_frame_fits(&raw, 24, 80);
}

#[test]
fn changed_words_are_underlined_without_color_and_reversed_with_color() {
    let args = json!({
        "path":"words.txt",
        "edits":[{"oldText":"one","newText":"six"}]
    });
    let (_dir, mut plain) = file_dialog(&[("words.txt", "alpha one two\n")], "edit", args.clone());
    let raw = plain.render(Theme::Plain, 60, 16, 1);
    assert!(raw.contains("\x1b[4mone\x1b[24m"), "{raw}");
    assert!(raw.contains("\x1b[4msix\x1b[24m"), "{raw}");
    assert!(!raw.contains("\x1b[7m"), "{raw}");
    let screen = strip_ansi(&raw);
    assert!(screen.contains("1   - alpha one two"), "{screen}");
    assert!(screen.contains("  1 + alpha six two"), "{screen}");
    assert_frame_fits(&raw, 16, 60);

    let (_dir, mut colored) = file_dialog(&[("words.txt", "alpha one two\n")], "edit", args);
    let theme = Theme::Dark(kiana_tui::theme::TerminalColorMode::Ansi16);
    let raw = colored.render(theme, 60, 16, 1);
    assert!(raw.contains("\x1b[7mone\x1b[27m"), "{raw}");
    assert!(raw.contains("\x1b[7msix\x1b[27m"), "{raw}");
    let screen = strip_ansi(&raw);
    assert!(screen.contains("1   - alpha one two"), "{screen}");
    assert!(screen.contains("  1 + alpha six two"), "{screen}");
    assert_frame_fits(&raw, 16, 60);
}

#[test]
fn approval_title_marks_the_script_step_and_danger_prefix() {
    let mut client = Events::default();
    client.set_cwd("/repo");
    client.start("session", "turn");
    client.event(
        &json!({"type":"tool_execution_start","toolCallId":"cm","toolName":"codemode","args":{}}),
    );
    let args = json!({"command":"rm -rf build"});
    client.event(&json!({"type":"tool_execution_start","toolCallId":"cm/2",
        "toolName":"bash","args":args,"parentToolCallId":"cm"}));
    let event = json!({"type":"extension_ui_request","method":"permission_card","id":"step",
        "toolName":"bash","args":args,"cwd":"/repo","dangerous":true,"decisionReason":"Ask"});
    let request = client.event(&event);
    let mut dialog = Dialog::new(
        &request[0],
        &event,
        &Feed::default(),
        "/repo",
        Locale::default(),
    )
    .unwrap();
    let screen = dialog.render(Theme::Plain, 80, 30, 1);
    assert!(screen.contains("高风险 · 脚本第 2 步"), "{screen}");
    assert_eq!(
        approval_title(
            Locale::default(),
            &json!({"scriptStep": 3}),
            "运行命令",
            &json!({})
        ),
        "脚本第 3 步 · 运行命令"
    );
    assert_eq!(
        approval_title(Locale::default(), &json!({}), "运行命令", &json!({})),
        "运行命令"
    );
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
fn approval_draft_composer_cursor_stays_inside_the_dialog() {
    let (_, mut dialog) = open(json!({
        "type":"extension_ui_request","method":"permission_card","id":"run",
        "worker":true,"toolName":"bash","args":{"command":"pwd"},"cwd":"/project"
    }));
    dialog.note_draft("草稿");
    let frame = dialog.render(Theme::Plain, 90, 29, 1);
    assert!(!frame.contains("\x1b[?25h"), "没有输入框时不显示光标");

    assert!(
        dialog
            .key_at("\t", 29, Instant::now() + Duration::from_secs(2))
            .is_none()
    );
    dialog.key("测试123", 29);
    let frame = dialog.render(Theme::Plain, 90, 29, 1);
    let (row, col) = cursor_cell(&frame).expect("草稿输入框光标");
    let rows = frame_rows(&frame, 29);
    let line = &rows[row - 1];
    assert!(line.contains('›'), "{row}: {line:?}");
    let at = line.find("测试123").expect("草稿文本");
    let end =
        kiana_tui::text::visible_width(&line[..at]) + kiana_tui::text::visible_width("测试123");
    assert_eq!(col - 1, end, "光标在草稿末尾: {line:?}");
    assert!(col <= 90 && row <= 29, "光标越界 {row}:{col}");

    let frame = dialog.render(Theme::Plain, 20, 8, 1);
    assert!(frame.contains("放大终端"), "{frame:?}");
    assert!(!frame.contains("\x1b[?25h"), "窄屏不显示光标");
}
