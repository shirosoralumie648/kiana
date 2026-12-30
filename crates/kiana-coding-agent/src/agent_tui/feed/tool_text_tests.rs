use super::*;

fn view(feed: &mut Feed) -> String {
    let lines = feed.viewport(Theme::Plain, 80, 50, &mut 0).lines;
    assert!(lines.iter().all(|l| visible_width(l) <= 80));
    lines.join("\n")
}
fn read(id: usize, status: &str) -> Value {
    json!({"id":id,"type":"dynamicToolCall","tool":"read","status":status,
           "arguments":{"path":format!("{id}.txt")},"contentItems":[{"text": format!("value{id}\nline2")}]})
}

fn say(feed: &mut Feed, id: &str, text: &str, at: u64) {
    feed.update(
        "item/started",
        &json!({"item":{"id":id,"type":"agentMessage"},"startedAtMs":at}),
    );
    feed.update(
        "item/agentMessage/delta",
        &json!({"itemId":id,"delta":text}),
    );
    feed.update(
        "item/completed",
        &json!({"item":{"id":id,"type":"agentMessage","text":text},"completedAtMs":at}),
    );
}

fn tool_event(feed: &mut Feed, item: &Value, started: u64, completed: u64) {
    let mut start = item.clone();
    start["status"] = json!("inProgress");
    feed.update(
        "item/started",
        &json!({"item": start, "startedAtMs": started}),
    );
    feed.update(
        "item/completed",
        &json!({"item": item, "completedAtMs": completed}),
    );
}

#[test]
fn turn_keeps_a_single_speaker_header() {
    let mut feed = Feed::default();
    feed.user("看看这个项目".into());
    say(&mut feed, "m1", "我先读一下文件。", 1000);
    feed.start_tool(&read(0, "inProgress"));
    feed.end_tool(&read(0, "completed"));
    say(&mut feed, "m2", "再看一眼。", 2000);
    feed.update("turn/completed", &json!({"turn":{"status":"completed"}}));
    let s = view(&mut feed);
    assert_eq!(s.matches("✦· Kiana").count(), 1, "{s}");
    assert!(
        s.contains("我先读一下文件。") && s.contains("再看一眼。"),
        "{s}"
    );

    feed.user("再来一轮".into());
    say(&mut feed, "m3", "这轮说一句。", 3000);
    feed.update("turn/completed", &json!({"turn":{"status":"completed"}}));
    let s = view(&mut feed);
    assert_eq!(s.matches("✦· Kiana").count(), 2, "{s}");
}

#[test]
fn summary_follows_content_without_spending_a_blank_row() {
    let mut feed = Feed::default();
    feed.user("检查排版".into());
    let body = (0..50)
        .map(|i| format!("ROW-{i:02}"))
        .collect::<Vec<_>>()
        .join("\n");
    say(&mut feed, "m1", &body, 0);
    feed.update("turn/completed", &json!({"turn":{"status":"completed"}}));
    let lines = feed.viewport(Theme::Plain, 80, 21, &mut 0).lines;
    let text = lines.join("\n");
    assert_eq!(text.matches("ROW-").count(), 20, "{text}");
    assert!(text.contains("用了 不到 1 秒"), "{text}");
}

#[test]
fn steer_stays_in_the_same_turn_and_the_summary_counts_everything() {
    let mut feed = Feed::default();
    feed.user("先看看这个项目".into());
    say(&mut feed, "m1", "我先读一下。", 0);
    tool_event(&mut feed, &read(0, "completed"), 0, 1000);
    feed.steer("再改一处。".into());
    say(&mut feed, "m2", "好，我改。", 1000);
    let change = json!({"id":1,"type":"fileChange","status":"completed",
        "changes":[{"path":"main.py","kind":{"type":"update"},"diff":"-old\n+new\n"}]});
    tool_event(&mut feed, &change, 1000, 12000);
    feed.update("turn/completed", &json!({"turn":{"status":"completed"}}));
    let s = view(&mut feed);
    assert_eq!(s.matches("✦· Kiana").count(), 1, "{s}");
    assert!(s.contains("再改一处。"), "{s}");
    assert!(s.contains("用了 12.0 秒 · 2 个工具 · 改了 1 个文件"), "{s}");
}

#[test]
fn replay_messages_also_keep_one_speaker_header_per_turn() {
    let mut feed = Feed::default();
    feed.user("第一问".into());
    feed.rows
        .push(Entry::Message(String::new(), "第一轮第一段".into()));
    feed.rows
        .push(Entry::Message(String::new(), "第一轮第二段".into()));
    feed.user("第二问".into());
    feed.rows
        .push(Entry::Message(String::new(), "第二轮回答".into()));
    let s = view(&mut feed);
    assert_eq!(s.matches("✦· Kiana").count(), 2, "{s}");
}

#[test]
fn built_in_tool_titles_start_with_a_localized_verb_and_target() {
    let verbs = [
        ("read", "读取", "Read"),
        ("bash", "运行", "Run"),
        ("powershell", "运行", "Run"),
        ("edit", "修改", "Edit"),
        ("write", "写入", "Write"),
        ("grep", "搜索", "Search"),
        ("find", "查找", "Find"),
        ("ls", "列出", "List"),
        ("notebook_edit", "修改", "Edit"),
        ("lsp", "查询", "Query"),
    ];
    let names: Vec<&str> = kiana_tools::index::ALL_TOOL_NAMES
        .iter()
        .map(|name| name.as_str())
        .collect();
    assert_eq!(names.len(), verbs.len());
    for (name, zh, en) in verbs {
        assert!(names.contains(&name), "{name} not in ALL_TOOL_NAMES");
        let item = json!({"type":"dynamicToolCall","tool":name,
            "arguments":{"path":"a.txt","command":"ls","pattern":"TODO"}});
        assert!(
            tool_title(&item, Locale::Chinese).starts_with(zh),
            "{name}: {}",
            tool_title(&item, Locale::Chinese)
        );
        assert!(
            tool_title(&item, Locale::English).starts_with(en),
            "{name}: {}",
            tool_title(&item, Locale::English)
        );
    }
    for (name, zh, en) in [
        ("web_search", "搜索", "Search"),
        ("web_fetch", "读取", "Read"),
        ("memory", "记忆", "Memory"),
    ] {
        let item =
            json!({"type":"dynamicToolCall","tool":name,"arguments":{"query":"q","url":"u"}});
        assert!(tool_title(&item, Locale::Chinese).starts_with(zh), "{name}");
        assert!(tool_title(&item, Locale::English).starts_with(en), "{name}");
    }
    let unknown = json!({"type":"dynamicToolCall","tool":"mystery","arguments":{}});
    assert_eq!(tool_title(&unknown, Locale::Chinese), "调用 mystery");
    assert_eq!(tool_title(&unknown, Locale::English), "Call mystery");
}

#[test]
fn tool_result_summaries_are_localized() {
    let read_item = json!({"type":"dynamicToolCall","tool":"read","status":"completed",
        "arguments":{"path":"a.txt"},"contentItems":[{"text":"l1\nl2\nl3"}]});
    assert_eq!(tool_summary(&read_item, Locale::Chinese), ["3 行"]);
    assert_eq!(tool_summary(&read_item, Locale::English), ["3 lines"]);

    let grep_item = json!({"type":"dynamicToolCall","tool":"grep","status":"completed",
        "arguments":{"pattern":"TODO"},
        "contentItems":[{"text":"a.rs:1: TODO\nb.rs:2: TODO\na.rs:3: TODO"}]});
    assert_eq!(
        tool_summary(&grep_item, Locale::Chinese),
        ["3 处，2 个文件"]
    );
    assert_eq!(
        tool_summary(&grep_item, Locale::English),
        ["3 matches, 2 files"]
    );

    let shell = json!({"type":"commandExecution","status":"completed","command":"ls",
        "aggregatedOutput":"out\n","exitCode":0,"durationMs":3000});
    assert_eq!(
        tool_summary(&shell, Locale::Chinese),
        ["3.0 秒", "退出码 0"]
    );
    assert_eq!(tool_summary(&shell, Locale::English), ["3.0s", "exit 0"]);

    let change = json!({"type":"fileChange","status":"completed",
        "changes":[{"path":"a.rs","kind":{"type":"update"},"diff":"-old\n+new\n"}]});
    assert_eq!(tool_summary(&change, Locale::Chinese), ["+1 −1"]);
}

#[test]
fn durations_are_written_in_seconds() {
    for (ms, zh, en) in [
        (0, "不到 1 秒", "under 1s"),
        (999, "不到 1 秒", "under 1s"),
        (1000, "1.0 秒", "1.0s"),
        (3000, "3.0 秒", "3.0s"),
        (60000, "1 分 0 秒", "1m 0s"),
        (72000, "1 分 12 秒", "1m 12s"),
    ] {
        assert_eq!(format_duration(ms, Locale::Chinese), zh, "{ms}");
        assert_eq!(format_duration(ms, Locale::English), en, "{ms}");
    }
}

#[test]
fn merged_reads_keep_file_names() {
    let mut feed = Feed::default();
    feed.set_tools(ToolDisplay::Grouped);
    for id in 0..3 {
        feed.start_tool(&read(id, "inProgress"));
        feed.end_tool(&read(id, "completed"));
    }
    let s = view(&mut feed);
    assert!(s.contains("读取 0.txt、1.txt、2.txt 等 3 个文件"), "{s}");

    let mut many = Feed::default();
    many.set_tools(ToolDisplay::Grouped);
    for id in 0..8 {
        many.start_tool(&read(id, "inProgress"));
        many.end_tool(&read(id, "completed"));
    }
    let s = view(&mut many);
    assert!(s.contains("读取 0.txt、1.txt、2.txt 等 8 个文件"), "{s}");
    assert!(!s.contains("7.txt"), "{s}");

    let mut search = Feed::default();
    search.set_tools(ToolDisplay::Grouped);
    for id in 0..2 {
        let item = json!({"id":id,"type":"dynamicToolCall","tool":"grep","status":"completed",
            "arguments":{"pattern":"TODO"},"contentItems":[{"text":"a.rs:1: TODO\nb.rs:2: TODO"}]});
        search.start_tool(&item);
        search.end_tool(&item);
    }
    let s = view(&mut search);
    assert!(s.contains("搜索 \"TODO\""), "{s}");
    assert!(s.contains("等 2 次"), "{s}");
    assert!(!s.contains("\"TODO\"、\"TODO\""), "{s}");

    let mut en = Feed::default();
    en.set_locale(Locale::English);
    en.set_tools(ToolDisplay::Grouped);
    for id in 0..3 {
        en.start_tool(&read(id, "inProgress"));
        en.end_tool(&read(id, "completed"));
    }
    let s = view(&mut en);
    assert!(s.contains("Read 0.txt, 1.txt, 2.txt (3 files)"), "{s}");
}

#[test]
fn turn_summary_counts_duration_tools_and_changed_files() {
    for (locale, expected) in [
        (Locale::Chinese, "用了 12.0 秒 · 3 个工具 · 改了 1 个文件"),
        (Locale::English, "Took 12.0s · 3 tools · 1 file changed"),
    ] {
        let mut feed = Feed::default();
        feed.set_locale(locale);
        say(&mut feed, "m1", "我先看看。", 0);
        tool_event(&mut feed, &read(0, "completed"), 100, 1000);
        let shell = json!({"id":1,"type":"commandExecution","status":"completed","command":"ls",
            "aggregatedOutput":"out\n","exitCode":0,"durationMs":3000});
        tool_event(&mut feed, &shell, 1000, 3000);
        let change = json!({"id":2,"type":"fileChange","status":"completed",
            "changes":[{"path":"main.py","kind":{"type":"update"},"diff":"-old\n+new\n"}]});
        tool_event(&mut feed, &change, 3000, 12000);
        feed.update("turn/completed", &json!({"turn":{"status":"completed"}}));
        let s = view(&mut feed);
        assert!(s.contains(expected), "{s}");
        assert_eq!(feed.last_answer(), Some("我先看看。"));
        assert!(
            feed.conversation()
                .all(|(_, body)| !body.contains("用了") && !body.contains("tools"))
        );
    }
}

#[test]
fn failed_and_interrupted_turns_still_show_a_summary() {
    for status in ["failed", "interrupted"] {
        let mut feed = Feed::default();
        say(&mut feed, "m1", "说到一半", 0);
        feed.update(
            "turn/completed",
            &json!({"turn":{"status":status,"error":{"message":"boom"}}}),
        );
        let s = view(&mut feed);
        assert!(s.contains("用了 不到 1 秒"), "{status}: {s}");
        if status == "interrupted" {
            assert!(s.contains("本轮已停止"), "{status}: {s}");
        }
    }
}

fn full_turn(locale: Locale) -> Feed {
    let mut feed = Feed::default();
    feed.set_locale(locale);
    let prose =
        "我先把这几个文件读一遍，看看哪里提到了 TODO，然后再跑一遍命令确认结果，最后把改动写进去。";
    feed.update(
        "item/started",
        &json!({"item":{"id":"m1","type":"agentMessage"},"startedAtMs":0}),
    );
    feed.update(
        "item/agentMessage/delta",
        &json!({"itemId":"m1","delta":prose}),
    );
    feed.update(
        "item/completed",
        &json!({"item":{"id":"m1","type":"agentMessage","text":prose},"completedAtMs":100}),
    );
    for id in 0..3 {
        feed.start_tool(&read(id, "inProgress"));
        feed.end_tool(&read(id, "completed"));
    }
    for id in 10..12 {
        let item = json!({"id":id,"type":"dynamicToolCall","tool":"grep","status":"completed",
            "arguments":{"pattern":"TODO"},"contentItems":[{"text":"a.rs:1: TODO\nb.rs:2: TODO"}]});
        feed.start_tool(&item);
        feed.end_tool(&item);
    }
    let shell = json!({"id":20,"type":"commandExecution","status":"completed",
        "command":"cargo test --quiet","aggregatedOutput":"ok\n","exitCode":0,"durationMs":3000});
    feed.start_tool(&shell);
    feed.end_tool(&shell);
    let change = json!({"id":30,"type":"fileChange","status":"completed",
        "changes":[{"path":"main.py","kind":{"type":"update"},"diff":"-old\n+new\n"}]});
    feed.start_tool(&change);
    feed.end_tool(&change);
    feed.update(
        "item/started",
        &json!({"item":{"id":"m2","type":"agentMessage"},"startedAtMs":10000}),
    );
    feed.update(
        "item/agentMessage/delta",
        &json!({"itemId":"m2","delta":"改好了。"}),
    );
    feed.update(
        "item/completed",
        &json!({"item":{"id":"m2","type":"agentMessage","text":"改好了。"},"completedAtMs":12000}),
    );
    feed.update("turn/completed", &json!({"turn":{"status":"completed"}}));
    feed
}

#[test]
fn full_turns_stay_within_60_80_and_120_columns() {
    for (locale, label) in [(Locale::Chinese, "zh"), (Locale::English, "en")] {
        for width in [60usize, 80, 120] {
            let mut feed = full_turn(locale);
            let lines = feed.viewport(Theme::Plain, width, 200, &mut 0).lines;
            assert!(!lines.is_empty());
            for line in &lines {
                assert!(
                    visible_width(line) <= width,
                    "{label} {width}: {line:?} is {} wide",
                    visible_width(line)
                );
            }
        }
    }
}

#[test]
fn notebook_edit_uses_its_notebook_path_argument() {
    let item = json!({"id":1,"type":"dynamicToolCall","tool":"notebook_edit","status":"completed",
        "arguments":{"notebook_path":"nb.ipynb","new_source":"x = 1"},
        "contentItems":[{"text":"ok"}]});
    let zh = tool_title(&item, Locale::Chinese);
    assert!(zh.starts_with("修改") && zh.contains("nb.ipynb"), "{zh}");
    let en = tool_title(&item, Locale::English);
    assert!(en.starts_with("Edit") && en.contains("nb.ipynb"), "{en}");
    assert_eq!(changed_paths(&item), vec!["nb.ipynb".to_string()]);

    let mut feed = Feed::default();
    say(&mut feed, "m1", "改好了。", 0);
    tool_event(&mut feed, &item, 100, 1000);
    feed.update("turn/completed", &json!({"turn":{"status":"completed"}}));
    let s = view(&mut feed);
    assert!(s.contains("改了 1 个文件"), "{s}");
}

#[test]
fn ls_without_a_path_names_the_project_root() {
    let item = json!({"type":"dynamicToolCall","tool":"ls","arguments":{}});
    assert_eq!(tool_title(&item, Locale::Chinese), "列出 项目根目录");
    assert_eq!(tool_title(&item, Locale::English), "List project root");
}

#[test]
fn a_turn_completed_without_item_events_still_gets_a_summary() {
    let mut feed = Feed::default();
    feed.update(
        "turn/completed",
        &json!({"turn":{"status":"failed","error":{"message":"boom"}}}),
    );
    let s = view(&mut feed);
    assert!(s.contains("用了 不到 1 秒"), "{s}");
}

#[test]
fn a_turn_summary_alone_does_not_make_the_feed_non_empty() {
    let mut feed = Feed::default();
    assert!(feed.empty());
    feed.update("turn/completed", &json!({"turn":{"status":"completed"}}));
    assert!(feed.empty());
    feed.user("问".into());
    assert!(!feed.empty());
}

#[test]
fn keyboard_focus_skips_the_turn_summary() {
    let mut feed = Feed::default();
    feed.user("问".into());
    say(&mut feed, "m1", "答", 0);
    feed.update("turn/completed", &json!({"turn":{"status":"completed"}}));
    let summary = feed.rows.len() - 1;
    assert!(matches!(feed.rows.get(summary), Some(Entry::Summary(_))));
    assert_eq!(feed.block_text(summary).as_deref(), Some("用了 不到 1 秒"));
    feed.move_focus(true);
    assert_eq!(feed.focus, Some(1));
}

#[test]
fn denial_compact_view_keeps_raw_output_for_expansion() {
    let mut feed = Feed::default();
    feed.user("测试".into());
    let item = json!({"id":98,"type":"commandExecution","status":"declined","command":"rm --help",
        "aggregatedOutput":"model-only instruction", "displaySummary":"已拒绝，本轮停在第 1 步。"});
    tool_event(&mut feed, &item, 0, 1);
    let compact = view(&mut feed);
    assert!(compact.contains("已拒绝，本轮停在第 1 步"), "{compact}");
    assert!(!compact.contains("model-only instruction"), "{compact}");
    feed.expanded = true;
    assert!(view(&mut feed).contains("model-only instruction"));
}
