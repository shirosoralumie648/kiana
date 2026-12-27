use super::*;

fn view(feed: &mut Feed) -> String {
    let lines = feed.viewport(Theme::Plain, 80, 50, &mut 0).lines;
    assert!(lines.iter().all(|l| visible_width(l) <= 80));
    lines.join("\n")
}

fn strip_ansi(text: &str) -> String {
    let mut out = String::new();
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\x1b' && chars.peek() == Some(&'[') {
            chars.next();
            for ch in chars.by_ref() {
                if ch.is_ascii_alphabetic() {
                    break;
                }
            }
        } else {
            out.push(ch);
        }
    }
    out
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
    let s = strip_ansi(&view(&mut feed));
    for part in [
        "读了 5 个文件",
        "main.py",
        "+9 −1",
        "- old",
        "+ new",
        "还有 8 行",
        "读了 2 行",
        "退出码 0",
        "10 ms",
        "row4",
        "row6",
    ] {
        assert!(s.contains(part), "{part} missing in {s}");
    }
    assert!(!s.contains("+ 8") && !s.contains("row3"), "{s}");
    assert!(!s.contains("Command took"), "{s}");
    feed.toggle_tool(0, 0);
    let s = view(&mut feed);
    assert_eq!(s.matches(".txt").count(), 6);
    feed.toggle_all();
    let s = strip_ansi(&view(&mut feed));
    assert!(s.contains("row1") && s.contains("+ 8"), "{s}");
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
    let collapsed = strip_ansi(&view(&mut feed));
    assert!(collapsed.contains("+7 −2"), "{collapsed}");
    assert!(
        collapsed.contains("- old")
            && collapsed.contains("+ new")
            && collapsed.contains("还有 7 行"),
        "{collapsed}"
    );
    assert!(
        !collapsed.contains("+ 8") && !collapsed.contains("\\ No newline at end of file"),
        "{collapsed}"
    );
    feed.toggle_all();
    let expanded = strip_ansi(&view(&mut feed));
    assert_eq!(
        expanded.matches("\\ No newline at end of file").count(),
        2,
        "{expanded}"
    );
    assert!(
        expanded.contains("+ \\ No newline at end of file")
            && expanded.contains("- \\ No newline at end of file")
            && expanded.contains("+ 9"),
        "{expanded}"
    );
}

#[test]
fn added_file_may_contain_the_literal_metadata_text() {
    let mut feed = Feed::default();
    let change = json!({"id":100,"type":"fileChange","status":"completed",
        "changes":[{"path":"new.txt","kind":{"type":"add"},"diff":"\\ No newline at end of file\nnext"}]});
    feed.start_tool(&change);
    feed.end_tool(&change);
    let collapsed = strip_ansi(&view(&mut feed));
    assert!(
        collapsed.contains("+ \\ No newline at end of file"),
        "{collapsed}"
    );
    assert!(collapsed.contains("+ next"), "{collapsed}");
    assert!(collapsed.contains("+2 −0"), "{collapsed}");
}

#[test]
fn unified_diff_shows_real_line_numbers_context_and_hides_headers() {
    let mut feed = Feed::default();
    let patch =
        "--- notes.md\n+++ notes.md\n@@ -1,5 +1,5 @@\n one\n two\n-three\n+THREE\n four\n five\n";
    let change = json!({"id":101,"type":"fileChange","status":"completed",
        "changes":[{"path":"notes.md","kind":{"type":"update"},"diff":patch}]});
    feed.start_tool(&change);
    feed.end_tool(&change);
    let collapsed = strip_ansi(&view(&mut feed));
    for part in [
        "+1 −1",
        "1 1   one",
        "2 2   two",
        "3   - three",
        " 3 + THREE",
        "4 4   four",
        "5 5   five",
    ] {
        assert!(collapsed.contains(part), "{part} missing in {collapsed}");
    }
    assert!(
        !collapsed.contains("@@")
            && !collapsed.contains("--- notes.md")
            && !collapsed.contains("+++ notes.md"),
        "{collapsed}"
    );
}

#[test]
fn newline_change_at_end_of_file_is_explained_in_chinese() {
    let mut feed = Feed::default();
    let patch =
        "--- notes.md\n+++ notes.md\n@@ -1,1 +1,1 @@\n-last\n+last\n\\ No newline at end of file\n";
    let change = json!({"id":102,"type":"fileChange","status":"completed",
        "changes":[{"path":"notes.md","kind":{"type":"update"},"diff":patch}]});
    feed.start_tool(&change);
    feed.end_tool(&change);
    let collapsed = strip_ansi(&view(&mut feed));
    assert!(collapsed.contains("文件末尾换行有变化"), "{collapsed}");
    assert!(
        !collapsed.contains("\\ No newline at end of file"),
        "{collapsed}"
    );
}

#[test]
fn compact_multiblock_diff_keeps_one_removed_and_added_line_per_block() {
    let mut feed = Feed::default();
    let patch = "--- big.txt\n+++ big.txt\n@@ -1,8 +1,8 @@\n a\n b\n-c\n-d\n-e\n+C\n+D\n+E\n f\n g\n@@ -20,8 +20,8 @@\n t\n u\n-v\n-w\n-x\n+V\n+W\n+X\n y\n z\n";
    let change = json!({"id":103,"type":"fileChange","status":"completed",
        "changes":[{"path":"big.txt","kind":{"type":"update"},"diff":patch}]});
    feed.start_tool(&change);
    feed.end_tool(&change);
    let collapsed = strip_ansi(&view(&mut feed));
    for part in ["- c", "+ C", "- v", "+ V"] {
        assert!(collapsed.contains(part), "{part} missing in {collapsed}");
    }
    assert_eq!(collapsed.matches("还有 4 行").count(), 2, "{collapsed}");
}

#[test]
fn preview_failure_is_explained_instead_of_showing_a_fragment() {
    let mut feed = Feed::default();
    let change = json!({"id":104,"type":"fileChange","status":"completed",
        "changes":[{"path":"notes.md","kind":{"type":"update"},"diff":null,
            "previewError":"匹配失败：找不到要替换的文字"}]});
    feed.start_tool(&change);
    feed.end_tool(&change);
    let collapsed = strip_ansi(&view(&mut feed));
    assert!(
        collapsed.contains("无法预览 notes.md：匹配失败：找不到要替换的文字"),
        "{collapsed}"
    );
    assert!(!collapsed.contains("- "), "{collapsed}");
    feed.toggle_all();
    let expanded = strip_ansi(&view(&mut feed));
    assert!(
        expanded.contains("无法预览：匹配失败：找不到要替换的文字"),
        "{expanded}"
    );
}
