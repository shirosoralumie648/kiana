use std::fs;
use std::path::{Path, PathBuf};

use serde_json::json;

use super::super::tests::TempDir;
use super::*;

fn setup() -> (TempDir, TempDir, Ide) {
    let dir = TempDir::new();
    let agent_dir = TempDir::new();
    let ide = Ide::with_agent_dir(dir.path(), agent_dir.path()).unwrap();
    ide.space(ide.default_space_id())
        .unwrap()
        .set_trusted(true)
        .unwrap();
    (dir, agent_dir, ide)
}

fn write_session(agent_dir: &Path, cwd: &Path, id: &str, lines: &[Value]) -> PathBuf {
    let root = kiana_session::workspace_home::root(agent_dir, None);
    let dir = kiana_session::workspace_home::directory(&root, cwd).unwrap();
    fs::create_dir_all(&dir).unwrap();
    let path = dir.join("session.jsonl");
    let header = json!({
        "type": "session",
        "version": 3,
        "id": id,
        "timestamp": "2026-01-01T00:00:00.000Z",
        "cwd": cwd.to_string_lossy(),
    });
    let mut text = kiana_json::js_object::stringify(&header);
    text.push('\n');
    for line in lines {
        text.push_str(&kiana_json::js_object::stringify(line));
        text.push('\n');
    }
    fs::write(&path, text).unwrap();
    path
}

#[test]
fn record_reads_the_workspace_home_session_file() {
    let (dir, agent_dir, ide) = setup();
    let lines = vec![json!({
        "type": "message",
        "id": "a1",
        "parentId": null,
        "timestamp": "1970-01-01T00:00:00.001Z",
        "message": { "role": "user", "content": "hi" }
    })];
    let path = write_session(agent_dir.path(), dir.path(), "sess-home", &lines);
    let expected = kiana_session::workspace_home::directory(
        &kiana_session::workspace_home::root(agent_dir.path(), None),
        dir.path(),
    )
    .unwrap()
    .join("session.jsonl");
    assert_eq!(path, expected);
    let value = respond(
        &ide,
        ide.default_space_id(),
        agent_dir.path(),
        Some("session_id=sess-home"),
    )
    .unwrap();
    assert_eq!(value["step_count"], 1);
}

#[test]
fn record_projects_messages_and_truncates_tool_result_content() {
    let (dir, agent_dir, ide) = setup();
    let big = "x".repeat(40_000);
    let lines = vec![
        json!({
            "type": "message",
            "id": "a1",
            "parentId": null,
            "timestamp": "1970-01-01T00:00:00.001Z",
            "message": {
                "role": "assistant",
                "content": [{
                    "type": "toolCall",
                    "id": "call-1",
                    "name": "bash",
                    "arguments": { "command": "echo hi" }
                }]
            }
        }),
        json!({
            "type": "message",
            "id": "t1",
            "parentId": "a1",
            "timestamp": "1970-01-01T00:00:00.002Z",
            "message": {
                "role": "toolResult",
                "toolCallId": "call-1",
                "toolName": "bash",
                "content": [{ "type": "text", "text": big }],
                "isError": false,
                "timestamp": 2,
                "durationMs": 12
            }
        }),
    ];
    write_session(agent_dir.path(), dir.path(), "sess-1", &lines);
    let value = respond(
        &ide,
        ide.default_space_id(),
        agent_dir.path(),
        Some("session_id=sess-1"),
    )
    .unwrap();
    assert_eq!(value["session_id"], "sess-1");
    assert_eq!(value["step_count"], 2);
    assert_eq!(value["skipped_lines"], 0);
    let entries = value["entries"].as_array().unwrap();
    assert_eq!(entries[0]["entry_id"], "a1");
    assert_eq!(entries[0]["kind"], "message");
    assert_eq!(entries[0]["timestamp_ms"], 1);
    assert_eq!(entries[0]["payload"]["role"], "assistant");
    let tool = &entries[1]["payload"];
    assert_eq!(tool["role"], "toolResult");
    assert_eq!(tool["content_total_bytes"], 40_000);
    assert_eq!(tool["content_total_lines"], 1);
    assert_eq!(tool["content_truncated"], true);
    assert!(
        tool["message"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .len()
            <= 32768
    );
    assert_eq!(tool["message"]["isError"], false);
    assert_eq!(tool["message"]["durationMs"], 12);

    let small = respond(
        &ide,
        ide.default_space_id(),
        agent_dir.path(),
        Some("session_id=sess-1&max_bytes=10"),
    )
    .unwrap();
    assert_eq!(
        small["entries"][1]["payload"]["message"]["content"][0]["text"],
        "xxxxxxxxxx"
    );
    assert_eq!(small["entries"][1]["payload"]["content_truncated"], true);

    let full = respond(
        &ide,
        ide.default_space_id(),
        agent_dir.path(),
        Some("session_id=sess-1&step=t1"),
    )
    .unwrap();
    assert_eq!(full["entry_id"], "t1");
    assert_eq!(full["content"].as_str().unwrap().len(), 40_000);
    assert_eq!(full["content_total_bytes"], 40_000);
    assert_eq!(full["content_truncated"], false);

    let missing = respond(
        &ide,
        ide.default_space_id(),
        agent_dir.path(),
        Some("session_id=sess-1&step=nope"),
    )
    .unwrap_err();
    assert_eq!(missing.status(), StatusCode::NOT_FOUND);
}

#[test]
fn record_classifies_approval_and_background_task_entries() {
    let (dir, agent_dir, ide) = setup();
    let lines = vec![
        json!({
            "type": "custom",
            "customType": "kiana.approval.request",
            "data": {
                "approvalId": "ap-1",
                "workId": 1,
                "runId": "run-1",
                "toolCallId": "call-1",
                "tool": "bash",
                "prompt": "run ls",
                "reason": "rule",
                "argsDigest": "sha",
                "resourceScope": { "tool": "bash" },
                "policyVersion": 1,
                "permissionMode": "default",
                "createdAtMs": 1,
                "expiresAtMs": 2
            },
            "id": "r1",
            "parentId": null,
            "timestamp": "1970-01-01T00:00:00.001Z"
        }),
        json!({
            "type": "custom",
            "customType": "kiana.approval.decision",
            "data": {
                "approvalId": "ap-1",
                "decision": "denied",
                "decidedBy": "user",
                "decidedAtMs": 2,
                "reason": "no"
            },
            "id": "d1",
            "parentId": "r1",
            "timestamp": "1970-01-01T00:00:00.002Z"
        }),
        json!({
            "type": "custom",
            "customType": "kiana.approval.execution",
            "data": { "approvalId": "ap-1", "phase": "dispatch", "atMs": 5, "data": {} },
            "id": "e1",
            "parentId": "d1",
            "timestamp": "1970-01-01T00:00:00.003Z"
        }),
        json!({
            "type": "custom_message",
            "customType": "kiana.background-task",
            "content": "后台任务完成",
            "display": true,
            "details": { "taskId": "task-1" },
            "id": "bg1",
            "parentId": null,
            "timestamp": "1970-01-01T00:00:00.004Z"
        }),
        json!({
            "type": "compaction",
            "id": "c1",
            "parentId": null,
            "timestamp": "1970-01-01T00:00:00.005Z",
            "summary": "compacted"
        }),
        json!({
            "type": "model_change",
            "id": "m1",
            "parentId": null,
            "timestamp": "1970-01-01T00:00:00.006Z",
            "provider": "p",
            "modelId": "m"
        }),
    ];
    write_session(agent_dir.path(), dir.path(), "sess-2", &lines);
    let value = respond(
        &ide,
        ide.default_space_id(),
        agent_dir.path(),
        Some("session_id=sess-2"),
    )
    .unwrap();
    let entries = value["entries"].as_array().unwrap();
    assert_eq!(entries.len(), 6);
    assert_eq!(entries[0]["kind"], "approval_request");
    assert_eq!(entries[0]["payload"]["approvalId"], "ap-1");
    assert_eq!(entries[1]["kind"], "approval_decision");
    assert_eq!(entries[1]["payload"]["decision"], "denied");
    assert_eq!(entries[2]["kind"], "approval_execution");
    assert_eq!(entries[2]["payload"]["phase"], "dispatch");
    assert_eq!(entries[3]["kind"], "background_task");
    assert_eq!(
        entries[3]["payload"]["custom_type"],
        "kiana.background-task"
    );
    assert_eq!(entries[3]["payload"]["content"], "后台任务完成");
    assert_eq!(entries[3]["payload"]["details"]["taskId"], "task-1");
    assert_eq!(entries[4]["kind"], "compaction");
    assert_eq!(entries[5]["kind"], "model_change");
    let step = respond(
        &ide,
        ide.default_space_id(),
        agent_dir.path(),
        Some("session_id=sess-2&step=bg1"),
    )
    .unwrap();
    assert!(step["content"].as_str().unwrap().contains("后台任务完成"));
}

#[test]
fn record_rejects_untrusted_spaces_bad_ids_and_unknown_sessions() {
    let dir = TempDir::new();
    let agent_dir = TempDir::new();
    let ide = Ide::with_agent_dir(dir.path(), agent_dir.path()).unwrap();
    let untrusted = respond(
        &ide,
        ide.default_space_id(),
        agent_dir.path(),
        Some("session_id=sess-1"),
    )
    .unwrap_err();
    assert_eq!(untrusted.status(), StatusCode::FORBIDDEN);

    ide.space(ide.default_space_id())
        .unwrap()
        .set_trusted(true)
        .unwrap();
    for query in ["session_id=../secret", "session_id=a..b", "session_id=", ""] {
        let err = respond(&ide, ide.default_space_id(), agent_dir.path(), Some(query)).unwrap_err();
        assert_eq!(err.status(), StatusCode::BAD_REQUEST, "{query}");
    }
    let missing = respond(
        &ide,
        ide.default_space_id(),
        agent_dir.path(),
        Some("session_id=sess-unknown"),
    )
    .unwrap_err();
    assert_eq!(missing.status(), StatusCode::NOT_FOUND);
}

#[test]
fn record_hides_thinking_and_keeps_non_text_blocks_when_truncating() {
    let (dir, agent_dir, ide) = setup();
    let big = "x".repeat(100);
    let lines = vec![
        json!({
            "type": "message",
            "id": "a1",
            "parentId": null,
            "timestamp": "1970-01-01T00:00:00.001Z",
            "message": {
                "role": "assistant",
                "reasoning": "secret-reasoning",
                "thinking": "secret-thinking",
                "content": [
                    { "type": "thinking", "thinking": "secret" },
                    { "type": "text", "text": "hi" }
                ]
            }
        }),
        json!({
            "type": "message",
            "id": "t1",
            "parentId": "a1",
            "timestamp": "1970-01-01T00:00:00.002Z",
            "message": {
                "role": "toolResult",
                "toolCallId": "call-1",
                "toolName": "bash",
                "content": [
                    { "type": "text", "text": big },
                    { "type": "image", "data": "png" }
                ],
                "isError": false
            }
        }),
    ];
    write_session(agent_dir.path(), dir.path(), "sess-4", &lines);
    let value = respond(
        &ide,
        ide.default_space_id(),
        agent_dir.path(),
        Some("session_id=sess-4&max_bytes=10"),
    )
    .unwrap();
    let entries = value["entries"].as_array().unwrap();
    let assistant = entries[0]["payload"]["message"]["content"]
        .as_array()
        .unwrap();
    assert_eq!(assistant.len(), 1);
    assert_eq!(assistant[0]["type"], "text");
    let message = &entries[0]["payload"]["message"];
    assert!(message.get("reasoning").is_none());
    assert!(message.get("thinking").is_none());
    let content = entries[1]["payload"]["message"]["content"]
        .as_array()
        .unwrap();
    assert!(content.iter().any(|block| block["type"] == "image"));
    let text = content
        .iter()
        .find(|block| block["type"] == "text")
        .unwrap();
    assert_eq!(text["text"], "xxxxxxxxxx");
}

#[test]
fn record_skips_malformed_lines_and_handles_a_thousand_steps() {
    let (dir, agent_dir, ide) = setup();
    let lines: Vec<Value> = (0..1000)
        .map(|index| {
            json!({
                "type": "message",
                "id": format!("m{index}"),
                "parentId": null,
                "timestamp": "1970-01-01T00:00:00.001Z",
                "message": { "role": "user", "content": "hi" }
            })
        })
        .collect();
    let path = write_session(agent_dir.path(), dir.path(), "sess-3", &lines);
    let mut text = fs::read_to_string(&path).unwrap();
    text.push_str("not json\n");
    text.push('\n');
    fs::write(&path, text).unwrap();

    let value = respond(
        &ide,
        ide.default_space_id(),
        agent_dir.path(),
        Some("session_id=sess-3"),
    )
    .unwrap();
    assert_eq!(value["step_count"], 1000);
    assert_eq!(value["skipped_lines"], 1);
    assert_eq!(value["entries"].as_array().unwrap().len(), 1000);
    assert!(!kiana_json::js_object::stringify(&value).is_empty());
}
