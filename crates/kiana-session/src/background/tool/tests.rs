use super::*;

fn stream(chunks: &[&str]) -> String {
    let mut previous = String::new();
    let mut written = String::new();
    for chunk in chunks {
        stream_snapshot_with(|text| written.push_str(text), &mut previous, chunk);
    }
    written
}

#[test]
fn appends_only_the_new_tail_of_a_growing_snapshot() {
    assert_eq!(stream(&["", "a", "ab", "abc"]), "abc");
}

#[test]
fn rolling_truncated_snapshots_append_only_new_output() {
    // 窗口丢掉头部后，新快照不再以上一份快照为前缀；按后缀/前缀重叠找回新增尾巴。
    assert_eq!(stream(&["abcdef", "cdefgh", "efghij"]), "abcdefghij");
}

#[test]
fn rewritten_snapshots_do_not_lose_output() {
    // 完全重写且没有重叠：整段追加，宁可重复也不丢输出。
    assert_eq!(stream(&["abc", "xyz"]), "abcxyz");
}

#[test]
fn overlapping_snapshots_respect_utf8_boundaries() {
    assert_eq!(stream(&["一二三四", "二三四五"]), "一二三四五");
    // 新快照完全包含在旧快照尾部：没有新增内容。
    assert_eq!(stream(&["a一二三", "二三"]), "a一二三");
}

#[test]
fn longest_overlap_is_exact() {
    assert_eq!(suffix_prefix_overlap("abcabc", "abcx"), 3);
    assert_eq!(suffix_prefix_overlap("xyz", "abc"), 0);
    assert_eq!(suffix_prefix_overlap("", "abc"), 0);
    assert_eq!(suffix_prefix_overlap("abc", ""), 0);
}

struct SharedExecutor;

impl AgentToolExecute for SharedExecutor {
    fn concurrency_safety(&self, _params: &JsonValue) -> Option<ConcurrencySafety> {
        Some(ConcurrencySafety::Shared)
    }

    fn execute<'a>(
        &'a self,
        _tool_call_id: &'a str,
        _params: JsonValue,
        _signal: Option<&'a CancellationToken>,
        _on_update: Option<AgentToolUpdateCallback>,
    ) -> BoxFuture<'a, Result<AgentToolResult<JsonValue>, AgentToolError>> {
        Box::pin(async {
            Ok(AgentToolResult {
                content: Vec::new(),
                details: JsonValue::Null,
                structured_content: None,
                usage: None,
                is_error: None,
                terminate: None,
            })
        })
    }
}

#[test]
fn background_calls_are_exclusive_even_when_inner_is_shared() {
    let inner = AgentTool {
        name: "bash".to_owned(),
        label: "bash".to_owned(),
        description: "fixture".to_owned(),
        parameters: serde_json::json!({"type": "object"}),
        constrained_sampling: None,
        output_schema: None,
        prepare_arguments: None,
        execution_mode: None,
        replay: None,
        execute: Arc::new(SharedExecutor),
    };
    let wrapped = wrap_bash_background(inner, None, "parent".to_owned());
    assert_eq!(
        wrapped.concurrency_safety(&serde_json::json!({"command": "ls", "background": true})),
        ConcurrencySafety::Exclusive
    );
    assert_eq!(
        wrapped.concurrency_safety(&serde_json::json!({"command": "ls", "background": false})),
        ConcurrencySafety::Shared
    );
    assert_eq!(
        wrapped.concurrency_safety(&serde_json::json!({"command": "ls"})),
        ConcurrencySafety::Shared
    );
}
