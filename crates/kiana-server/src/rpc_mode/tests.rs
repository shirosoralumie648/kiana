use super::wire::value_line_on_large_stack;
use serde_json::Value;

#[tokio::test]
async fn very_deep_values_are_built_reordered_and_dropped_on_the_large_stack() {
    let mut value = Value::Null;
    for _ in 0..20_000 {
        value = Value::Array(vec![value]);
    }
    // 构造、重排、序列化与递归 Drop 都在 64 MiB 栈线程上；主线程只拿到一行字符串。
    let response = value_line_on_large_stack(None, "get_messages", move || {
        let mut data = serde_json::Map::new();
        data.insert("messages".to_string(), value);
        Ok(Value::Object(data))
    })
    .await
    .expect("deep value must serialize");
    let line = response.raw_line.expect("raw line");
    assert!(line.starts_with("{\"type\":\"response\",\"command\":\"get_messages\""));
    assert!(line.contains("\"messages\":"));
    assert!(line.ends_with("}\n"));
}

#[tokio::test]
async fn long_linear_trees_are_not_rejected_by_a_depth_cap() {
    // 每条 entry 产生 entry + children 两层；1024 条大约 2048 层，旧实现的
    // 1024 上限会误拒这类正常长会话。
    let mut node = Value::Object(serde_json::Map::new());
    for _ in 0..1024 {
        let mut object = serde_json::Map::new();
        object.insert("entry".to_string(), Value::Null);
        object.insert("children".to_string(), Value::Array(vec![node]));
        node = Value::Object(object);
    }
    let response = value_line_on_large_stack(None, "get_tree", move || {
        let mut data = serde_json::Map::new();
        data.insert("tree".to_string(), Value::Array(vec![node]));
        data.insert("leafId".to_string(), Value::Null);
        Ok(Value::Object(data))
    })
    .await
    .expect("long tree must serialize");
    assert!(response.raw_line.is_some());
}
