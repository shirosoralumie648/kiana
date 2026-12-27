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

#[test]
fn failed_and_pending_calls_split_out_of_order_successes() {
    let mut feed = Feed::default();
    for id in 0..5 {
        feed.start_tool(&read(id, "inProgress"));
    }
    for id in [4, 0, 1, 3] {
        feed.end_tool(&read(id, "completed"));
    }
    let s = view(&mut feed);
    assert_eq!(s.matches("读了 2 个文件").count(), 2, "{s}");
    assert!(s.contains("进行中"));
    feed.end_tool(&read(2, "failed"));
    let s = view(&mut feed);
    assert_eq!(s.matches("读了 2 个文件").count(), 2);
    assert!(
        s.contains("value2")
            && s.find("value2") > s.find("读了")
            && s.rfind("读了") > s.find("value2")
    );
    feed.set_tools(ToolDisplay::Grouped);
    assert!(view(&mut feed).contains("读了 4 个文件"));
    feed.set_tools(ToolDisplay::Detailed);
    let s = view(&mut feed);
    assert!(s.contains("value0") && s.contains("value4"));
}

#[test]
fn compact_mode_keeps_the_first_patch_lines_and_the_shell_tail() {
    let mut feed = Feed::default();
    for id in 0..5 {
        feed.start_tool(&read(id, "inProgress"));
        feed.end_tool(&read(id, "completed"));
    }
    let change = json!({"id":5,"type":"fileChange","status":"completed",
        "changes":[{"path":"main.py","kind":{"type":"update"},"diff":"-old\n+new\n+2\n+3\n+4\n+5\n+6\n+7\n+8\n+9\n"}]});
    feed.start_tool(&change);
    feed.end_tool(&change);
    feed.start_tool(&read(6, "inProgress"));
    feed.end_tool(&read(6, "completed"));
    let shell = json!({"id":7,"type":"commandExecution","status":"inProgress","command":"run","aggregatedOutput":null});
    feed.start_tool(&shell);
    for i in 1..=6 {
        feed.update(
            "item/commandExecution/outputDelta",
            &json!({"itemId":7,"delta":format!("row{i}\n")}),
        );
        assert!(view(&mut feed).contains(&format!("row{i}")));
    }
    feed.end_tool(
        &json!({"id":7,"type":"commandExecution","status":"completed","command":"run",
        "aggregatedOutput":"row1\nrow2\nrow3\nrow4\nrow5\nrow6\n\n\nCommand took 6.0 seconds","exitCode":0,"durationMs":10.25}),
    );
    let s = view(&mut feed);
    for part in [
        "读了 5 个文件",
        "main.py",
        "+9 −1",
        "-old",
        "+new",
        "还有 2 行",
        "读了 2 行",
        "退出码 0",
        "10 ms",
        "row4",
        "row6",
    ] {
        assert!(s.contains(part), "{part} missing in {s}");
    }
    assert!(!s.contains("+8") && !s.contains("row3"));
    assert!(!s.contains("Command took"), "{s}");
    feed.toggle_tool(0, 0);
    let s = view(&mut feed);
    assert_eq!(s.matches(".txt").count(), 6);
    feed.toggle_all();
    let s = view(&mut feed);
    assert!(s.contains("row1") && s.contains("+8"));
}

#[test]
fn thoughts_and_answers_end_a_lookup_run() {
    let mut feed = Feed::default();
    for id in 0..2 {
        feed.start_tool(&read(id, "inProgress"));
        feed.end_tool(&read(id, "completed"));
        feed.rows.push(Entry::Message(String::new(), "结论".into()));
    }
    let s = view(&mut feed);
    assert!(s.find("0.txt") < s.find("结论") && s.find("结论") < s.find("1.txt"));
    assert!(!s.contains("个文件"));
}

#[test]
fn compact_diff_skips_newline_metadata_before_counting_and_keeps_source_lines() {
    let mut feed = Feed::default();
    let patch = "-old\n\\ No newline at end of file\n+new\n\\ No newline at end of file\n+\\ No newline at end of file\n-\\ No newline at end of file\n+5\n+6\n+7\n+8\n+9\n";
    let change = json!({"id":99,"type":"fileChange","status":"completed",
        "changes":[{"path":"main.py","kind":{"type":"update"},"diff":patch}]});
    feed.start_tool(&change);
    feed.end_tool(&change);
    let collapsed = view(&mut feed);
    assert!(collapsed.contains("+7 −2"), "{collapsed}");
    assert!(
        collapsed.contains("+8") && !collapsed.contains("+9"),
        "{collapsed}"
    );
    assert!(collapsed.contains("还有 1 行"), "{collapsed}");
    assert!(
        collapsed.contains("+\\ No newline at end of file"),
        "{collapsed}"
    );
    assert!(
        collapsed.contains("-\\ No newline at end of file"),
        "{collapsed}"
    );
    // Both views retain the two literal +/- lines. Expanded rows also
    // carry the two metadata lines, each prefixed by the panel gutter.
    assert_eq!(
        collapsed.matches("\\ No newline at end of file").count(),
        2,
        "{collapsed}"
    );
    feed.toggle_all();
    let expanded = view(&mut feed);
    assert_eq!(
        expanded.matches("\\ No newline at end of file").count(),
        4,
        "{expanded}"
    );
    assert!(expanded.contains("+9"));
}

#[test]
fn added_file_may_contain_the_literal_metadata_text() {
    let mut feed = Feed::default();
    let change = json!({"id":100,"type":"fileChange","status":"completed",
        "changes":[{"path":"new.txt","kind":{"type":"add"},"diff":"\\ No newline at end of file\nnext"}]});
    feed.start_tool(&change);
    feed.end_tool(&change);
    let collapsed = view(&mut feed);
    assert!(
        collapsed.contains("+\\ No newline at end of file"),
        "{collapsed}"
    );
    assert!(collapsed.contains("+next"), "{collapsed}");
    assert!(collapsed.contains("+2 −0"), "{collapsed}");
}
