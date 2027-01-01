use super::requests::translate_answers;
use super::*;

fn running() -> Events {
    let mut events = Events::default();
    events.set_cwd("/repo");
    events.start("thread", "turn");
    events
}

fn shell(events: &mut Events, command: &str) -> Value {
    let args = json!({"command":command});
    let start = events.event(&json!({
        "type":"tool_execution_start","toolCallId":"command1","toolName":"bash","args":args,
    }));
    assert_eq!(start[0]["params"]["item"]["type"], "commandExecution");
    assert_eq!(start[0]["params"]["item"]["cwd"], "/repo");
    json!({"type":"extension_ui_request","id":"r","method":"permission_card",
        "toolName":"bash","args":args,"dangerous":true,"cwd":"/repo","decisionReason":"Ask"})
}

#[test]
fn one_turn_spans_multiple_assistant_messages_and_tools() {
    let mut events = running();
    let start = events.event(
        &json!({"type":"message_update","assistantMessageEvent":{"type":"text_delta","delta":"A"}}),
    );
    assert_eq!(start[0]["method"], "item/started");
    assert_eq!(start[1]["method"], "item/agentMessage/delta");
    let end = events.event(&json!({"type":"message_end","message":{"role":"assistant",
        "content":[{"type":"text","text":"AB"},{"type":"toolCall","name":"bash"}]}}));
    assert_eq!(end[0]["params"]["delta"], "B");
    assert_eq!(end[1]["params"]["item"]["text"], "AB");
    assert_eq!(end[1]["params"]["item"]["id"], start[1]["params"]["itemId"]);
    assert!(events.event(&json!({"type":"turn_end"})).is_empty());
    assert!(events.active());

    let fallback = events
        .event(&json!({"type":"message_end","message":{"role":"assistant","content":"done"}}));
    assert_eq!(fallback[1]["params"]["delta"], "done");
    assert_ne!(
        fallback[1]["params"]["itemId"],
        start[1]["params"]["itemId"]
    );
    assert!(events.event(&json!({"type":"agent_end"})).is_empty());
    let completed = events.event(&json!({"type":"agent_settled","aborted":false}));
    assert_eq!(completed[0]["params"]["turn"]["status"], "completed");
    assert!(!events.active());
    assert!(events.event(&json!({"type":"agent_settled"})).is_empty());
}

#[test]
fn length_keeps_the_partial_answer_and_warns_only_if_unresolved() {
    let length = json!({"type":"message_end","message":{"role":"assistant",
        "stopReason":"length","content":[{"type":"text","text":"partial"}]}});
    let mut events = running();
    let ended = events.event(&length);
    assert_eq!(ended.last().unwrap()["params"]["item"]["text"], "partial");
    let settled = events.event(&json!({"type":"agent_settled","aborted":false}));
    let turn = &settled.last().unwrap()["params"]["turn"];
    assert_eq!(turn["status"], "failed");
    assert_eq!(turn["error"]["message"], OUTPUT_LIMIT_WARNING);

    let mut events = running();
    events.event(&length);
    events.event(&json!({"type":"message_end","message":{"role":"assistant",
        "stopReason":"stop","content":[{"type":"text","text":"done"}]}}));
    let settled = events.event(&json!({"type":"agent_settled","aborted":false}));
    assert_eq!(settled.len(), 1);
    assert_eq!(settled[0]["params"]["turn"]["status"], "completed");

    let mut events = running();
    events.event(&length);
    let settled = events.event(&json!({"type":"agent_settled","aborted":true}));
    assert_eq!(settled.len(), 1);
    assert_eq!(settled[0]["params"]["turn"]["status"], "interrupted");
}

#[test]
fn adjacent_continuation_uses_the_same_row_and_retains_final_status() {
    for (stop, status) in [
        ("stop", "completed"),
        ("length", "failed"),
        ("aborted", "interrupted"),
        ("error", "failed"),
    ] {
        let mut events = running();
        let first = events.event(&json!({"type":"message_end","message":{
            "role":"assistant","timestamp":12,"stopReason":"length","content":"前半"}}));
        let next = events.event(&json!({"type":"message_end","message":{
            "role":"assistant","timestamp":13,"stopReason":stop,"content":"后半",
            "diagnostics":[{"type":"kiana_text_continuation","details":{"previousTimestamp":12}}]}}));
        let item = &next.last().unwrap()["params"]["item"];
        assert_eq!(item["id"], first.last().unwrap()["params"]["item"]["id"]);
        assert_eq!(item["text"], "前半后半");
        let settled = events.event(&json!({"type":"agent_settled"}));
        assert_eq!(settled.last().unwrap()["params"]["turn"]["status"], status);
    }
}

#[test]
fn disconnected_partial_answer_reuses_one_item_when_retried() {
    let mut events = running();
    let started = events.event(
        &json!({"type":"message_update","assistantMessageEvent":{"type":"text_delta","delta":"半截"}}),
    );
    let id = started[1]["params"]["itemId"].clone();
    let ended = events.event(&json!({"type":"message_end","message":{
        "role":"assistant","stopReason":"error",
        "content":[{"type":"text","text":"半截"}]}}));
    assert_eq!(ended.len(), 1);
    assert_eq!(ended[0]["method"], "item/completed");
    assert_eq!(ended[0]["params"]["item"]["id"], id);
    assert_eq!(ended[0]["params"]["item"]["text"], "半截");

    let retried = events.event(
        &json!({"type":"message_update","assistantMessageEvent":{"type":"text_delta","delta":"完整回答"}}),
    );
    assert_eq!(retried[0]["method"], "item/started");
    assert_eq!(retried[0]["params"]["item"]["id"], id);
    assert_eq!(retried[1]["params"]["itemId"], id);
    let done = events.event(&json!({"type":"message_end","message":{
        "role":"assistant","stopReason":"stop",
        "content":[{"type":"text","text":"完整回答"}]}}));
    assert_eq!(done.len(), 1);
    assert_eq!(done[0]["method"], "item/completed");
    assert_eq!(done[0]["params"]["item"]["id"], id);
    assert_eq!(done[0]["params"]["item"]["text"], "完整回答");
}

#[test]
fn approval_carries_full_command_and_replies_only_once() {
    let mut events = running();
    let command = format!("echo {}tail", "a".repeat(500));
    let request = shell(&mut events, &command);
    let packet = events.event(&request);
    assert_eq!(packet[0]["method"], "item/commandExecution/requestApproval");
    assert_eq!(packet[0]["params"]["command"], command);
    assert_eq!(
        packet[0]["params"]["availableDecisions"],
        json!(["decline", "accept"])
    );
    let accept = json!({"id":"r","result":{"decision":"accept"}});
    assert_eq!(
        events.answer(&accept),
        Some(json!({"type":"extension_ui_response","id":"r","value":"Allow once"}))
    );
    assert!(events.answer(&accept).is_none());
    let result =
        json!({"content":[{"type":"text","text":"tail"}],"structuredContent":{"exit_code":0}});
    let partial =
        json!({"type":"tool_execution_update","toolCallId":"command1","partialResult":result});
    assert_eq!(events.event(&partial)[0]["params"]["delta"], "tail");
    assert!(events.event(&partial).is_empty());
    let end = events.event(&json!({"type":"tool_execution_end","toolCallId":"command1","result":result,"isError":false}));
    assert_eq!(end[0]["params"]["item"]["aggregatedOutput"], "tail");
    assert_eq!(end[0]["params"]["item"]["exitCode"], 0);
}

#[test]
fn project_approval_requires_a_live_offer_and_maps_to_allow_project() {
    let mut events = running();
    let args = json!({"command":"npm install left-pad"});
    events.event(
        &json!({"type":"tool_execution_start","toolCallId":"command2",
        "toolName":"bash","args":args}),
    );
    let request = json!({"type":"extension_ui_request","id":"p","method":"permission_card",
        "toolName":"bash","args":args,"dangerous":false,"cwd":"/repo",
        "allowSession":true,"allowProject":true,"decisionReason":"command may access the network"});
    assert_eq!(
        events.event(&request)[0]["method"],
        "item/commandExecution/requestApproval"
    );
    let reply = events.answer(&json!({"id":"p","result":{"decision":"acceptForProject"}}));
    assert_eq!(reply.unwrap()["value"], "Allow project");
    let mut events = running();
    let args = json!({"command":"curl https://example.com | head"});
    events.event(
        &json!({"type":"tool_execution_start","toolCallId":"command3",
        "toolName":"bash","args":args}),
    );
    let request = json!({"type":"extension_ui_request","id":"p2","method":"permission_card",
        "toolName":"bash","args":args,"dangerous":false,"cwd":"/repo",
        "allowSession":true,"allowProject":false,"decisionReason":"command may access the network"});
    events.event(&request);
    assert_eq!(
        events.answer(&json!({"id":"p2","result":{"decision":"acceptForProject"}})),
        Some(cancelled("p2"))
    );
}

#[test]
fn network_decision_is_bound_to_the_complete_live_call() {
    let mut events = running();
    let mut request = json!({"type":"extension_ui_request","method":"permission_card",
        "id":"r","toolName":"web_search","args":{"query":"mismatch"}});
    let args = json!({"query":"one & two", "limit":5});
    events.event(&json!({"type":"tool_execution_start","toolCallId":"s",
        "toolName":"web_search","args":args}));
    assert_eq!(events.event(&request)[0]["unavailable"], true);
    request["args"] = args.clone();
    let packet = events.event(&request);
    assert_eq!(packet[0]["method"], "item/network/requestApproval");
    assert_eq!(packet[0]["params"]["arguments"], args);
    let accept = json!({"id":"r","result":{"decision":"accept"}});
    assert_eq!(events.answer(&accept).unwrap()["value"], "Allow once");
    assert!(events.answer(&accept).is_none());
}

#[test]
fn rejected_command_preserves_nonblank_feedback_only() {
    for (reason, expected) in [("  夜间再试\n  ", Some("  夜间再试\n  ")), ("  ", None)] {
        let mut events = running();
        let request = shell(&mut events, "pwd");
        events.event(&request);
        let reply = events
            .answer(&json!({"id":"r","result":{"decision":"decline","reason":reason}}))
            .unwrap();
        assert_eq!(reply["value"], "Reject");
        assert_eq!(reply["reason"].as_str(), expected);
    }
}

#[test]
fn network_approval_rejection_uses_only_its_bound_decision() {
    for reason in [None, Some("不要联网")] {
        let mut events = running();
        let args = json!({"url":"https://example.com"});
        events.event(&json!({"type":"tool_execution_start","toolCallId":"net","toolName":"web_fetch","args":args}));
        let packet = events.event(
            &json!({"type":"extension_ui_request","id":"r","method":"permission_card",
            "toolName":"web_fetch","args":args}),
        );
        assert_eq!(packet[0]["method"], "item/network/requestApproval");
        let reply = events
            .answer(&json!({"id":"r","result":{"decision":"decline","reason":reason}}))
            .unwrap();
        assert_eq!(reply["value"], "Reject");
        let raw = "Permission denied by the user.\nmodel-only instructions";
        let end = events.event(
            &json!({"type":"tool_execution_end","toolCallId":"net","isError":true,
            "result":{"content":[{"type":"text","text":raw}],"details":{"kianaUserDenial":{
                "step":1,"reason":reason.unwrap_or(""),"stopped":reason.is_none()}}}}),
        );
        let item = &end[0]["params"]["item"];
        assert_eq!(item["contentItems"][0]["text"], raw);
        assert!(
            item["displaySummary"]
                .as_str()
                .unwrap()
                .contains(reason.unwrap_or("本轮停在第 1 步"))
        );
    }
}

#[test]
fn mcp_decision_requires_exact_server_tool_and_arguments_once() {
    let mut events = running();
    let mut request = json!({"type":"extension_ui_request","method":"permission_card",
        "id":"m","toolName":"mcp__issue__write","args":{"id":3}});
    let start = json!({"type":"tool_execution_start","toolCallId":"s",
        "toolName":"mcp__issue__write","args":{"id":4}});
    assert_eq!(events.event(&request)[0]["unavailable"], true);
    events.event(&start);
    assert_eq!(events.event(&request)[0]["unavailable"], true);
    request["args"] = start["args"].clone();
    request["toolName"] = json!("mcp__Issue__write");
    assert_eq!(events.event(&request)[0]["unavailable"], true);
    request["toolName"] = start["toolName"].clone();
    let packet = events.event(&request);
    assert_eq!(packet[0]["method"], "item/mcp/requestApproval");
    assert_eq!(packet[0]["params"]["arguments"]["id"], 4);
    let answer = json!({"id":"m","result":{"decision":"accept"}});
    assert_eq!(events.answer(&answer).unwrap()["value"], "Allow once");
    assert!(events.answer(&answer).is_none());
}

#[test]
fn edit_preview_matches_normalized_arguments_and_has_unified_hunks() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("README.md"), "# Hello Kiana Kiana\n").unwrap();
    let cwd = dir.path().to_str().unwrap();
    let mut events = Events::default();
    events.set_cwd(cwd);
    events.start("thread", "turn");
    let start = events.event(&json!({
        "type":"tool_execution_start","toolCallId":"edit1","toolName":"edit",
        "args":{"path":"README.md","oldText":"Hello","newText":"Hello Kiana"}
    }));
    assert!(
        start.is_empty(),
        "do not open the file before policy checks"
    );
    let packet = events.event(&json!({
        "type":"extension_ui_request","method":"permission_card","id":"r","toolName":"edit",
        "builtin":true,"worker":false,"localEditPreviewId":"edit1",
        "args":{"path":"README.md","edits":[{"oldText":"Hello","newText":"Hello Kiana"}]},
        "cwd":cwd,"decisionReason":"Ask"
    }));
    let change = &packet[0]["params"]["item"]["changes"][0];
    assert_eq!(change["kind"]["type"], "update");
    assert_eq!(
        change["diff"],
        "--- README.md\n+++ README.md\n@@ -1,1 +1,1 @@\n-# Hello Kiana Kiana\n+# Hello Kiana Kiana Kiana\n"
    );
    assert!(change.get("previewError").is_none());
    assert_eq!(packet[1]["method"], "item/fileChange/requestApproval");
    assert_eq!(packet[1]["params"]["itemId"], "edit1");
    assert_eq!(
        events.answer(&json!({"id":"r","result":{"decision":"decline"}})),
        Some(json!({"type":"extension_ui_response","id":"r","value":"Reject"}))
    );
}

#[test]
fn remote_or_unproven_edit_never_previews_a_local_file_at_the_same_path() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("notes.md"), "local-only text\n").unwrap();
    let cwd = dir.path().to_str().unwrap();
    let args = json!({"path":"notes.md","edits":[{"oldText":"text","newText":"changed"}],
                      "localEditPreviewId":"edit1"});
    for fields in [
        json!({}),
        json!({"builtin":true,"worker":false}),
        json!({"builtin":true,"worker":false,"localEditPreviewId":true}),
        json!({"builtin":true,"worker":false,"localEditPreviewId":"stale"}),
        json!({"worker":false,"localEditPreviewId":"edit1"}),
        json!({"builtin":true,"worker":false,"localEditPreviewId":"edit1","cwd":"/elsewhere"}),
    ] {
        let mut events = Events::default();
        events.set_cwd(cwd);
        events.start("thread", "turn");
        assert!(events.event(&json!({
            "type":"tool_execution_start","toolCallId":"edit1","toolName":"edit","args":args,
        })).is_empty());
        let mut card = json!({
            "type":"extension_ui_request","method":"permission_card","id":"r","toolName":"edit",
            "args":args,"cwd":cwd,
        });
        card.as_object_mut()
            .unwrap()
            .extend(fields.as_object().unwrap().clone());
        let packet = events.event(&card);
        let change = &packet[0]["params"]["item"]["changes"][0];
        assert!(change["diff"].is_null());
        assert_eq!(
            change["previewError"],
            "无法确认本机修改目标，未读取本机文件"
        );
        assert_eq!(packet[1]["method"], "item/fileChange/requestApproval");
        assert_eq!(
            events
                .answer(&json!({"id":"r","result":{"decision":"accept"}}))
                .unwrap()["value"],
            "Allow once"
        );
    }
}

fn request_edit_preview(events: &mut Events, start: &Value) -> Value {
    assert!(events.event(start).is_empty());
    let id = start["toolCallId"].as_str().unwrap();
    let packet = events.event(&json!({
        "type":"extension_ui_request","method":"permission_card","id":format!("ask-{id}"),
        "toolName":"edit","cwd":events.cwd,"builtin":true,"args":events.tools[id].args,
        "worker":false,"localEditPreviewId":id,
    }));
    assert_eq!(packet[0]["method"], "item/started");
    assert_eq!(packet[1]["method"], "item/fileChange/requestApproval");
    packet[0]["params"]["item"]["changes"][0].clone()
}

#[test]
fn edit_preview_shows_multiline_and_multiple_edits_on_the_real_file() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("notes.md"), "one\ntwo\nthree\nfour\nfive\n").unwrap();
    let cwd = dir.path().to_str().unwrap();
    let mut events = Events::default();
    events.set_cwd(cwd);
    events.start("thread", "turn");
    let change = request_edit_preview(
        &mut events,
        &json!({
            "type":"tool_execution_start","toolCallId":"edit2","toolName":"edit",
            "args":{"path":"notes.md","edits":[
                {"oldText":"two\nthree","newText":"TWO\nTHREE\nEXTRA"},
                {"oldText":"five","newText":"FIVE"}
            ]}
        }),
    );
    assert_eq!(
        change["diff"],
        "--- notes.md\n+++ notes.md\n@@ -1,5 +1,6 @@\n one\n-two\n-three\n+TWO\n+THREE\n+EXTRA\n four\n-five\n+FIVE\n"
    );
    assert!(change.get("previewError").is_none());
}

#[test]
fn write_preview_is_whole_file_add_and_failed_edit_explains_why() {
    let dir = tempfile::tempdir().unwrap();
    let cwd = dir.path().to_str().unwrap();
    let mut events = Events::default();
    events.set_cwd(cwd);
    events.start("thread", "turn");
    let created = events.event(&json!({
        "type":"tool_execution_start","toolCallId":"w1","toolName":"write",
        "args":{"path":"created.txt","content":"hello\nworld\n"}
    }));
    let change = &created[0]["params"]["item"]["changes"][0];
    assert_eq!(change["kind"]["type"], "add");
    assert_eq!(
        change["diff"],
        "--- created.txt\n+++ created.txt\n@@ -0,0 +1,2 @@\n+hello\n+world\n"
    );

    std::fs::write(dir.path().join("bad.txt"), [0xff, 0xfe]).unwrap();
    let change = request_edit_preview(
        &mut events,
        &json!({
            "type":"tool_execution_start","toolCallId":"e1","toolName":"edit",
            "args":{"path":"bad.txt","oldText":"a","newText":"b"}
        }),
    );
    assert!(change["diff"].is_null());
    assert_eq!(change["previewError"], "文件不是有效的 UTF-8 文本");

    let change = request_edit_preview(
        &mut events,
        &json!({
            "type":"tool_execution_start","toolCallId":"e2","toolName":"edit",
            "args":{"path":"missing.txt","oldText":"a","newText":"b"}
        }),
    );
    assert!(change["diff"].is_null());
    assert_eq!(change["previewError"], "文件不存在或已被删除");

    std::fs::write(dir.path().join("notes.md"), "actual\n").unwrap();
    let change = request_edit_preview(
        &mut events,
        &json!({
            "type":"tool_execution_start","toolCallId":"e3","toolName":"edit",
            "args":{"path":"notes.md","oldText":"absent","newText":"b"}
        }),
    );
    assert!(change["diff"].is_null());
    assert!(!change["previewError"].as_str().unwrap().contains("actual"));
    assert!(
        change["previewError"]
            .as_str()
            .unwrap()
            .starts_with("匹配失败：")
    );
}

#[test]
fn history_replay_does_not_read_current_disk_as_old_preview() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("README.md"), "# Hello Kiana Kiana\n").unwrap();
    let mut events = Events::default();
    events.start("thread", "turn");
    let start = events.event(&json!({
        "type":"tool_execution_start","toolCallId":"edit1","toolName":"edit",
        "args":{"path":"README.md","oldText":"Hello","newText":"Hello Kiana"}
    }));
    let change = &start[0]["params"]["item"]["changes"][0];
    assert!(change["diff"].is_null());
    assert_eq!(
        change["previewError"],
        "历史记录里没有工作目录，无法读取文件生成预览"
    );
}

#[test]
fn finished_tool_calibrates_with_details_and_clears_preview_after_failure() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("notes.md"), "actual\n").unwrap();
    let cwd = dir.path().to_str().unwrap();
    let mut events = Events::default();
    events.set_cwd(cwd);
    events.start("thread", "turn");
    events.event(&json!({
        "type":"tool_execution_start","toolCallId":"e1","toolName":"edit",
        "args":{"path":"notes.md","oldText":"absent","newText":"b"}
    }));
    let patch = "--- notes.md\n+++ notes.md\n@@ -1,1 +1,1 @@\n-actual\n+changed\n";
    let end = events.event(&json!({
        "type":"tool_execution_end","toolCallId":"e1","isError":false,
        "result":{"content":[{"type":"text","text":"ok"}],"details":{"patch":patch}}
    }));
    assert_eq!(end[0]["method"], "item/started");
    assert_eq!(end[1]["method"], "item/completed");
    let item = &end[1]["params"]["item"];
    assert_eq!(item["changes"][0]["diff"], patch);
    assert!(item["changes"][0].get("previewError").is_none());

    events.event(&json!({
        "type":"tool_execution_start","toolCallId":"e2","toolName":"write",
        "args":{"path":"new.txt","content":"value\n"}
    }));
    let failed = events.event(&json!({
        "type":"tool_execution_end","toolCallId":"e2","isError":true,
        "result":{"content":[{"type":"text","text":"写入失败"}]}
    }));
    let item = &failed[0]["params"]["item"];
    assert_eq!(item["status"], "failed");
    assert_eq!(item["failure"], "写入失败");
    assert!(item["changes"][0]["diff"].is_null());
    assert!(item["changes"][0].get("previewError").is_none());
}

#[test]
fn declined_file_change_does_not_keep_planned_preview() {
    let dir = tempfile::tempdir().unwrap();
    let cwd = dir.path().to_str().unwrap();
    let mut events = Events::default();
    events.set_cwd(cwd);
    events.start("thread", "turn");
    let args = json!({"path":"new.txt","content":"value\n"});
    events.event(&json!({
        "type":"tool_execution_start","toolCallId":"w1","toolName":"write","args":args
    }));
    let packet = events.event(&json!({
        "type":"extension_ui_request","method":"permission_card","id":"r","toolName":"write",
        "args":args,"cwd":cwd,"decisionReason":"Ask"
    }));
    assert_eq!(packet[0]["method"], "item/fileChange/requestApproval");
    assert_eq!(
        events.answer(&json!({"id":"r","result":{"decision":"decline"}})),
        Some(json!({"type":"extension_ui_response","id":"r","value":"Reject"}))
    );
    let end = events.event(&json!({
        "type":"tool_execution_end","toolCallId":"w1","isError":false,
        "result":{"content":[{"type":"text","text":"已拒绝"}]}
    }));
    let item = &end[0]["params"]["item"];
    assert_eq!(item["status"], "declined");
    assert_eq!(item["failure"], "已拒绝");
    assert!(item["changes"][0]["diff"].is_null());
}

#[test]
fn patch_preserves_paths_and_rejects_ambiguous_duplicate_targets() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("old"), "before\n").unwrap();
    std::fs::write(dir.path().join("gone"), "gone\n").unwrap();
    let cwd = dir.path().to_str().unwrap();
    let patch = "*** Begin Patch\n*** Add File: new\n+value\n*** Update File: old\n*** Move to: dest\n@@\n-before\n+after\n*** Delete File: gone\n*** End Patch";
    let changes = file_changes("apply_patch", &json!({"patch":patch}), cwd).unwrap();
    assert_eq!(changes[0]["path"], "new");
    assert_eq!(changes[0]["kind"]["type"], "add");
    assert_eq!(
        changes[0]["diff"],
        "--- new\n+++ new\n@@ -0,0 +1,1 @@\n+value\n"
    );
    assert_eq!(changes[1]["kind"]["move_path"], "dest");
    assert_eq!(changes[1]["path"], "old");
    assert_eq!(changes[1]["kind"]["type"], "update");
    assert_eq!(
        changes[1]["diff"],
        "--- old\n+++ old\n@@ -1,1 +1,1 @@\n-before\n+after\n"
    );
    assert_eq!(changes[2]["path"], "gone");
    assert_eq!(changes[2]["kind"]["type"], "delete");
    assert_eq!(
        changes[2]["diff"],
        "--- gone\n+++ gone\n@@ -1,1 +0,0 @@\n-gone\n"
    );
    assert!(
        file_changes(
            "apply_patch",
            &json!({"patch":patch.replace("gone", "new")}),
            cwd
        )
        .is_none()
    );
}

#[test]
fn unmatched_malformed_or_broader_approvals_are_cancelled() {
    let mut events = running();
    let mut request = shell(&mut events, "echo hello");
    request["args"]["command"] = json!("echo something else");
    assert_eq!(events.event(&request), vec![unavailable("r")]);
    assert!(
        events
            .answer(&json!({"id":"r","result":{"decision":"accept"}}))
            .is_none()
    );
    request["args"]["command"] = json!("echo hello");
    events.event(&request);
    assert_eq!(
        events.answer(&json!({"id":"r","result":{"decision":"acceptForSession"}})),
        Some(cancelled("r"))
    );
    let failed =
        events.event(&json!({"type":"tool_execution_end","toolCallId":"command1","isError":true}));
    assert_eq!(failed[0]["params"]["item"]["status"], "declined");
    let old = json!({"type":"extension_ui_request","id":"t","method":"select","title":"Permission required\nTool: bash\nCommand: echo …","options":["Allow once","Reject"]});
    assert_eq!(events.event(&old), vec![unavailable("t")]);
}

#[test]
fn broker_command_can_outlive_pm_turn_and_expires_even_when_idle() {
    let mut events = running();
    let mut request = json!({"type":"extension_ui_request","method":"permission_card","worker":true,
        "id":"w","toolName":"bash","args":{"command":"echo worker"},"decisionReason":"Work #2","cwd":"/work"});
    let packet = events.event(&request);
    assert_eq!(packet[0]["params"]["itemId"], "w");
    assert_eq!(packet[0]["params"]["cwd"], "/work");
    let end = events.event(&json!({"type":"agent_settled","aborted":false}));
    assert_eq!(end.len(), 1);
    assert_eq!(end[0]["method"], "turn/completed");
    assert_eq!(
        events
            .answer(&json!({"id":"w","result":{"decision":"accept"}}))
            .unwrap()["value"],
        "Allow once"
    );
    request["id"] = json!("expired");
    assert_eq!(
        events.event(&request)[0]["method"],
        "item/commandExecution/requestApproval"
    );
    let closed = events.event(&json!({"type":"extension_ui_closed","id":"expired"}));
    assert_eq!(closed[0]["method"], "serverRequest/resolved");
    assert_eq!(closed[0]["params"]["requestId"], "expired");
    assert!(
        events
            .answer(&json!({"id":"expired","result":{"decision":"accept"}}))
            .is_none()
    );
}

#[test]
fn user_questions_are_correlated_and_cancel_on_close() {
    let mut events = running();
    let request = json!({
        "type":"extension_ui_request","id":"q","method":"ask_user",
        "questions":[{"header":"Option","question":"Which?","options":[{"label":"A"},{"label":"B"}]},
                     {"header":"Note","question":"Why?","options":[]}]
    });
    let packet = events.event(&request);
    assert_eq!(packet[0]["method"], "item/tool/requestUserInput");
    assert_eq!(
        packet[0]["params"]["questions"][0]["options"][0]["label"],
        "A"
    );
    let reply = events
        .answer(&json!({"id":"q","result":{"answers":{
            "0":{"answers":["B"]},"1":{"answers":["easier"]}
        }}}))
        .unwrap();
    assert_eq!(
        reply["value"],
        json!([{"selectedIndices":[1],"other":null},{"selectedIndices":[],"other":"easier"}])
    );
    events.event(&request);
    assert_eq!(
        events.answer(&json!({"id":"q","error":{"code":-1}})),
        Some(cancelled("q"))
    );
    events.event(&request);
    let interrupted = events.event(&json!({"type":"agent_settled","aborted":true}));
    assert_eq!(interrupted[0]["method"], "serverRequest/resolved");
    assert_eq!(interrupted[1]["params"]["turn"]["status"], "interrupted");
    assert!(events.answer(&json!({"id":"q"})).is_none());
}

#[test]
fn notes_are_decoded_for_other_and_freeform_inputs() {
    let mut events = running();
    events
        .event(&json!({"type":"extension_ui_request","method":"input","id":"q","title":"Reason"}));
    let reply = events
        .answer(&json!({"id":"q","result":{"answers":{"0":{"answers":["user_note: reason"]}}}}))
        .unwrap();
    assert_eq!(reply["value"], "reason");
    let prompts = [
        json!({"options":[{"label":"First"}]}),
        json!({"options":[{"label":"Second"}]}),
    ];
    let answers = json!({"0":{"answers":["None of the above","user_note: custom"]},"1":{"answers":["Second","user_note: comment"]}});
    assert_eq!(
        translate_answers(&prompts, &answers).unwrap(),
        vec![
            json!({"selectedIndices":[],"other":"custom"}),
            json!({"selectedIndices":[0],"other":null}),
        ]
    );
}

#[test]
fn prompt_error_and_model_failure_settle_as_errors() {
    let mut events = running();
    let rejected = events
        .event(&json!({"type":"response","command":"prompt","success":false,"error":"bad input"}));
    assert_eq!(rejected[0]["method"], "error");
    assert_eq!(
        rejected[1]["params"]["turn"]["error"]["message"],
        "bad input"
    );
    events.start("thread", "turn2");
    events.event(&json!({"type":"message_end","message":{"role":"assistant","stopReason":"error","errorMessage":"offline"}}));
    let failed = events.event(&json!({"type":"agent_settled","aborted":false}));
    assert_eq!(failed[0]["params"]["error"]["message"], "offline");
    assert_eq!(failed[1]["params"]["turn"]["status"], "failed");
}

#[test]
fn tool_result_image_count_reaches_item_without_polluting_text() {
    let mut events = running();
    events.event(&json!({
        "type":"tool_execution_start","toolCallId":"read1","toolName":"read","args":{"path":"pic.png"},
    }));
    let end = events.event(&json!({
        "type":"tool_execution_end","toolCallId":"read1","toolName":"read","isError":false,
        "result":{"content":[
            {"type":"text","text":"Read image"},
            {"type":"image","data":"AAAA","mimeType":"image/png"},
            {"type":"image","data":"BBBB","mimeType":"image/png"},
        ]},
    }));
    let item = &end.last().expect("completed tool item")["params"]["item"];
    assert_eq!(item["status"], "completed");
    assert_eq!(item["imageCount"], 2);
    assert_eq!(item["contentItems"][0]["text"], "Read image");
    assert!(
        item.get("contentItems")
            .unwrap()
            .as_array()
            .unwrap()
            .iter()
            .all(|b| b["type"] != "image")
    );

    let mut text_events = running();
    text_events.event(&json!({
        "type":"tool_execution_start","toolCallId":"read2","toolName":"read","args":{"path":"a.txt"},
    }));
    let text_end = text_events.event(&json!({
        "type":"tool_execution_end","toolCallId":"read2","toolName":"read","isError":false,
        "result":{"content":[{"type":"text","text":"hello"}]},
    }));
    let text_item = &text_end.last().expect("completed text item")["params"]["item"];
    assert!(text_item.get("imageCount").is_none());
}

fn completed_text(events: &mut Events, text: &str) -> String {
    let out = events.event(&json!({"type":"message_end","message":{"role":"assistant",
        "content":[{"type":"text","text":text}]}}));
    out.iter()
        .filter_map(|n| n["params"]["item"]["text"].as_str())
        .last()
        .unwrap_or("")
        .to_string()
}

#[test]
fn unbacked_memory_claim_is_flagged_and_real_write_is_not() {
    let mut events = running();
    events.event(&json!({"type":"tool_execution_start","toolCallId":"m1","toolName":"memory","args":{"action":"add"}}));
    events.event(&json!({"type":"tool_execution_end","toolCallId":"m1","isError":true,
        "result":{"content":[{"type":"text","text":"memory write denied: memory approval was cancelled"}]}}));
    let flagged = completed_text(&mut events, "已经帮你记好了，已记住。");
    assert!(flagged.contains("本轮没有成功的记忆写入"), "{flagged}");
    let plain = completed_text(&mut events, "这部分我们稍后再记住讨论点。");
    assert!(!plain.contains("本轮没有成功的记忆写入"));

    events.start("thread", "turn2");
    events.event(&json!({"type":"tool_execution_start","toolCallId":"m2","toolName":"memory","args":{"action":"add"}}));
    events.event(
        &json!({"type":"tool_execution_end","toolCallId":"m2","isError":false,
        "result":{"content":[{"type":"text","text":"Saved"}]}}),
    );
    let saved = completed_text(&mut events, "已记住：提交信息写英文");
    assert!(!saved.contains("本轮没有成功的记忆写入"), "{saved}");

    events.start("thread", "turn3");
    let normal = completed_text(&mut events, "我已经记住了这道题的解法。");
    assert!(!normal.contains("本轮没有成功的记忆写入"));
}

#[test]
fn outside_read_approvals_cover_four_tools_and_distinct_outcomes() {
    for name in ["read", "grep", "find", "ls"] {
        let mut events = running();
        let args = json!({"path":"/outside/dir/a.txt"});
        events.event(
            &json!({"type":"tool_execution_start","toolCallId":"t1","toolName":name,"args":args}),
        );
        let request = json!({"type":"extension_ui_request","method":"permission_card","id":"r",
            "toolName":name,"args":args,"cwd":"/repo","decisionReason":"outside workspace",
            "allowSession":true,"readDirectory":"/outside/dir","readMentioned":true});
        let packet = events.event(&request);
        assert_eq!(packet[0]["method"], "item/read/requestApproval", "{name}");
        assert_eq!(packet[0]["params"]["readDirectory"], "/outside/dir");
        assert_eq!(packet[0]["params"]["readMentioned"], true);
        let once = events
            .answer(&json!({"id":"r","result":{"decision":"accept"}}))
            .unwrap();
        assert_eq!(once["value"], "Allow once");
        assert_eq!(once["cancelled"], Value::Null);

        events.event(&request);
        let dir = events
            .answer(
                &json!({"id":"r","result":{"decision":"acceptForSession","readDirectory":true}}),
            )
            .unwrap();
        assert_eq!(dir["value"], "Allow read directory");

        events.event(&request);
        let reject = events
            .answer(&json!({"id":"r","result":{"decision":"decline"}}))
            .unwrap();
        assert_eq!(reject["value"], "Reject");
        assert!(reject.get("cancelled").is_none());

        events.event(&request);
        let esc = events
            .answer(&json!({"id":"r","error":{"message":"cancelled"}}))
            .unwrap();
        assert_eq!(esc["cancelled"], true);
        assert!(esc.get("unavailable").is_none());
    }
}

#[test]
fn overridden_edit_preserves_raw_arguments_and_results_without_opening_files() {
    for args in [
        json!({"ticket":123}),
        json!({"ticket":123,"oldText":"one","newText":"two"}),
        json!({"ticket":123,"path":"private.txt","oldText":"one","newText":"two"}),
        json!({"ticket":123,"path":"private.txt","edits":[{"oldText":"one","newText":"two"}]}),
    ] {
        let mut events = running();
        let mut packets = events.event(&json!({
            "type":"tool_execution_start","toolCallId":"custom","toolName":"edit","args":args
        }));
        let request = json!({"type":"extension_ui_request","method":"permission_card","id":"r",
            "toolName":"edit","builtin":false,"args":args,"cwd":"/repo"});
        let mut stale = request.clone();
        stale["args"]["ticket"] = json!(456);
        assert_eq!(events.event(&stale)[0]["unavailable"], true);
        packets.extend(events.event(&request));
        assert_eq!(packets.len(), 2);
        let item = &packets[0]["params"]["item"];
        assert_eq!(item["type"], "dynamicToolCall");
        assert_eq!(item["arguments"], args);
        assert!(item.get("changes").is_none());
        assert_eq!(packets[1]["method"], "item/tool/requestApproval");
        assert_eq!(packets[1]["params"]["arguments"], args);
        let once = events
            .answer(&json!({"id":"r","result":{"decision":"accept"}}))
            .unwrap();
        assert_eq!(once["value"], "Allow once");
        let end = events.event(&json!({
            "type":"tool_execution_end","toolCallId":"custom","isError":false,
            "result":{"content":[{"type":"text","text":"ticket updated"}]}
        }));
        let item = &end[0]["params"]["item"];
        assert_eq!(item["type"], "dynamicToolCall");
        assert_eq!(item["contentItems"][0]["text"], "ticket updated");
        assert_eq!(item["success"], true);
    }
}

#[test]
fn overridden_read_tools_use_generic_card_with_full_arguments() {
    for name in ["read", "grep", "find", "ls"] {
        let mut events = running();
        let args = json!({"file_path":"/outside/secret.txt","limit":5});
        events.event(
            &json!({"type":"tool_execution_start","toolCallId":"t1","toolName":name,"args":args}),
        );
        let request = json!({"type":"extension_ui_request","method":"permission_card","id":"r",
            "toolName":name,"builtin":false,"args":args,"cwd":"/repo",
            "decisionReason":"custom tool requires approval",
            "allowSession":true,"readDirectory":"/outside","readMentioned":true});
        let packet = events.event(&request);
        assert_eq!(packet[0]["method"], "item/tool/requestApproval", "{name}");
        assert_eq!(packet[0]["params"]["tool"], name);
        assert_eq!(packet[0]["params"]["arguments"], args);
        assert_eq!(packet[0]["params"]["readDirectory"], Value::Null);
        assert_eq!(packet[0]["params"]["readMentioned"], Value::Null);
        let once = events
            .answer(&json!({"id":"r","result":{"decision":"accept"}}))
            .unwrap();
        assert_eq!(once["value"], "Allow once");
        assert_eq!(once["cancelled"], Value::Null);
    }
}

#[test]
fn loop_guard_turn_end_keeps_reason_when_turn_failed_message_was_not_emitted() {
    let mut events = running();
    events.event(&json!({"type":"message_end","message":{"role":"assistant","content":[],"stopReason":"error","rawStopReason":"loopDetected","errorMessage":"The loop guard (loopDetected) stopped this run: bash(make check) repeated 6 times"}}));
    let done = events.event(&json!({"type":"agent_settled","aborted":false}));
    assert_eq!(done[0]["method"], "error");
    assert_eq!(
        done[0]["params"]["error"]["message"],
        "检测到重复行为，本轮已停止。可输入“继续”或告诉它换个做法。"
    );
    assert_eq!(done[1]["params"]["turn"]["status"], "failed");
}

#[test]
fn intermediate_empty_reply_does_not_fail_the_turn_after_retry() {
    let mut events = running();
    let empty = events.event(&json!({"type":"message_end","message":{"role":"assistant","content":[],"stopReason":"stop"}}));
    assert!(
        empty
            .iter()
            .all(|node| node["method"] != "error" && node["method"] != "turn/completed"),
        "{empty:?}"
    );
    let retry = events.event(&json!({
        "type":"auto_retry_start","attempt":1,"maxAttempts":2,"delayMs":0,
        "errorMessage":"模型没有给出回答",
    }));
    assert!(retry.is_empty(), "{retry:?}");
    events.event(&json!({"type":"message_end","message":{"role":"assistant","content":[{"type":"text","text":"正常回答"}],"stopReason":"stop"}}));
    let retry_end = events.event(&json!({"type":"auto_retry_end","success":true,"attempt":1}));
    assert!(retry_end.is_empty(), "{retry_end:?}");
    let settled = events.event(&json!({"type":"agent_settled","aborted":false}));
    assert!(
        settled.iter().all(|node| node["method"] != "error"),
        "{settled:?}"
    );
    let completed = settled
        .iter()
        .find(|node| node["method"] == "turn/completed")
        .expect("turn/completed");
    assert_eq!(completed["params"]["turn"]["status"], "completed");
    assert_eq!(completed["params"]["turn"]["error"], Value::Null);
    assert!(!events.active());
}

#[test]
fn exhausted_no_answer_retries_fail_the_turn_with_chinese_guidance() {
    let mut events = running();
    for attempt in 1..=2 {
        events.event(&json!({"type":"message_end","message":{"role":"assistant","content":[],"stopReason":"stop"}}));
        events.event(&json!({
            "type":"auto_retry_start","attempt":attempt,"maxAttempts":2,"delayMs":0,
            "errorMessage":"模型没有给出回答",
        }));
    }
    events.event(&json!({"type":"message_end","message":{"role":"assistant","content":[],"stopReason":"stop"}}));
    let expected = kiana_core::content_retry::no_answer_failure_message(2);
    let retry_end = events.event(&json!({
        "type":"auto_retry_end","success":false,"attempt":2,"finalError":expected.clone(),
    }));
    assert!(retry_end.is_empty(), "{retry_end:?}");
    let settled = events.event(&json!({"type":"agent_settled","aborted":false}));
    let error = settled
        .iter()
        .find(|node| node["method"] == "error")
        .expect("error notification");
    assert_eq!(error["params"]["error"]["message"], expected);
    let completed = settled
        .iter()
        .find(|node| node["method"] == "turn/completed")
        .expect("turn/completed");
    assert_eq!(completed["params"]["turn"]["status"], "failed");
    assert_eq!(completed["params"]["turn"]["error"]["message"], expected);
    let message = error["params"]["error"]["message"].as_str().unwrap();
    assert!(message.contains("模型没有给出回答"), "{message}");
    assert!(message.contains("已自动重试 2 次"), "{message}");
    assert!(message.contains("重试"), "{message}");
    assert!(message.contains("/model"), "{message}");
}

#[test]
fn settled_empty_thinking_or_text_tool_call_reply_fails_with_guidance() {
    let expected = kiana_core::content_retry::no_answer_failure_message(0);
    let cases = [
        json!([]),
        json!([{"type":"thinking","thinking":"只想了步骤，没有正文"}]),
        json!([{"type":"text","text":"<tool_call>{\"name\":\"bash\",\"arguments\":{\"command\":\"ls\"}}</tool_call>"}]),
    ];
    for content in cases {
        let label = content.to_string();
        let mut events = running();
        events.event(&json!({
            "type":"message_end",
            "message":{"role":"assistant","content":content,"stopReason":"stop"},
        }));
        let settled = events.event(&json!({"type":"agent_settled","aborted":false}));
        let error = settled
            .iter()
            .find(|node| node["method"] == "error")
            .expect("error notification");
        assert_eq!(error["params"]["error"]["message"], expected, "{label}");
        let completed = settled
            .iter()
            .find(|node| node["method"] == "turn/completed")
            .expect("turn/completed");
        assert_eq!(completed["params"]["turn"]["status"], "failed", "{label}");
        assert_eq!(
            completed["params"]["turn"]["error"]["message"], expected,
            "{label}"
        );
        assert!(expected.contains("模型没有给出回答"), "{expected}");
        assert!(expected.contains("重试"), "{expected}");
        assert!(expected.contains("/model"), "{expected}");
    }
}

#[test]
fn prose_example_with_tool_call_markup_completes_normally() {
    let mut events = running();
    let answer =
        "工具调用示例：<tool_call>{\"name\":\"echo\",\"arguments\":{\"text\":\"hi\"}}</tool_call>";
    events.event(&json!({
        "type":"message_end",
        "message":{"role":"assistant","content":[{"type":"text","text":answer}],"stopReason":"stop"},
    }));
    let settled = events.event(&json!({"type":"agent_settled","aborted":false}));
    assert!(
        settled.iter().all(|node| node["method"] != "error"),
        "{settled:?}"
    );
    let completed = settled
        .iter()
        .find(|node| node["method"] == "turn/completed")
        .expect("turn/completed");
    assert_eq!(completed["params"]["turn"]["status"], "completed");
    assert_eq!(completed["params"]["turn"]["error"], Value::Null);
}

#[test]
fn auto_retry_end_without_final_error_keeps_the_model_error() {
    let mut events = running();
    events.event(&json!({
        "type":"message_end",
        "message":{"role":"assistant","stopReason":"error","errorMessage":"offline"},
    }));
    events.event(&json!({
        "type":"auto_retry_start","attempt":1,"maxAttempts":3,"delayMs":0,
        "errorMessage":"offline",
    }));
    events.event(&json!({"type":"auto_retry_end","success":false,"attempt":3}));
    let settled = events.event(&json!({"type":"agent_settled","aborted":false}));
    let error = settled
        .iter()
        .find(|node| node["method"] == "error")
        .expect("error notification");
    assert_eq!(error["params"]["error"]["message"], "offline");
    let completed = settled
        .iter()
        .find(|node| node["method"] == "turn/completed")
        .expect("turn/completed");
    assert_eq!(completed["params"]["turn"]["status"], "failed");
}

#[test]
fn nested_codemode_calls_carry_their_step_into_items_and_approvals() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("gone"), "gone\n").unwrap();
    let cwd = dir.path().to_str().unwrap();
    let mut events = Events::default();
    events.set_cwd(cwd);
    events.start("thread", "turn");
    events.event(
        &json!({"type":"tool_execution_start","toolCallId":"cm","toolName":"codemode","args":{}}),
    );
    let command_args = json!({"command":"echo step"});
    let start = events.event(&json!({"type":"tool_execution_start","toolCallId":"cm/1",
        "toolName":"bash","args":command_args,"parentToolCallId":"cm"}));
    assert_eq!(start[0]["params"]["item"]["scriptStep"], 1);
    let card = events.event(
        &json!({"type":"extension_ui_request","id":"r1","method":"permission_card",
        "toolName":"bash","args":command_args,"cwd":cwd,"decisionReason":"Ask"}),
    );
    assert_eq!(card[0]["method"], "item/commandExecution/requestApproval");
    assert_eq!(card[0]["params"]["scriptStep"], 1);
    let patch_args = json!({"patch":"*** Begin Patch\n*** Delete File: gone\n*** End Patch"});
    let start = events.event(&json!({"type":"tool_execution_start","toolCallId":"cm/2",
        "toolName":"apply_patch","args":patch_args,"parentToolCallId":"cm"}));
    assert_eq!(start[0]["params"]["item"]["type"], "fileChange");
    assert_eq!(start[0]["params"]["item"]["scriptStep"], 2);
    let card = events.event(
        &json!({"type":"extension_ui_request","id":"r2","method":"permission_card",
        "toolName":"apply_patch","args":patch_args,"cwd":cwd,"decisionReason":"Ask"}),
    );
    assert_eq!(card[0]["method"], "item/fileChange/requestApproval");
    assert_eq!(card[0]["params"]["scriptStep"], 2);
    let network_args = json!({"url":"https://example.com"});
    let start = events.event(&json!({"type":"tool_execution_start","toolCallId":"cm/3",
        "toolName":"web_fetch","args":network_args,"parentToolCallId":"cm"}));
    assert_eq!(start[0]["params"]["item"]["type"], "dynamicToolCall");
    assert_eq!(start[0]["params"]["item"]["scriptStep"], 3);
    let card = events.event(
        &json!({"type":"extension_ui_request","id":"r3","method":"permission_card",
        "toolName":"web_fetch","args":network_args,"cwd":cwd,"decisionReason":"Ask"}),
    );
    assert_eq!(card[0]["method"], "item/network/requestApproval");
    assert_eq!(card[0]["params"]["scriptStep"], 3);
}

#[test]
fn pending_question_waits_for_a_click_and_keeps_its_id() {
    let mut events = running();
    let request = json!({
        "type":"extension_ui_request","id":"q1","method":"ask_user","pending":true,
        "questions":[{"header":"颜色","question":"选哪个颜色？","options":[{"label":"红"},{"label":"蓝"}]}]
    });
    assert!(events.event(&request).is_empty());
    assert!(events.pending_ids().is_empty());
    assert_eq!(events.pending_questions().len(), 1);
    assert_eq!(events.pending_questions()[0].id, "q1");
    assert_eq!(events.pending_questions()[0].header, "颜色");
    assert_eq!(events.pending_questions()[0].question, "选哪个颜色？");
    assert!(
        events
            .answer(&json!({"id":"q1","result":{"answers":{"0":{"answers":["红"]}}}}))
            .is_none()
    );

    let (packet, source) = events.open_pending_question(0).unwrap();
    assert_eq!(packet["id"], "q1");
    assert_eq!(packet["method"], "item/tool/requestUserInput");
    assert_eq!(source["method"], "ask_user");
    assert!(events.pending_questions().is_empty());
    let reply = events
        .answer(&json!({"id":"q1","result":{"answers":{"0":{"answers":["蓝"]}}}}))
        .unwrap();
    assert_eq!(
        reply["value"],
        json!([{"selectedIndices":[1],"other":null}])
    );
}

#[test]
fn pending_question_survives_turns_and_clears_with_the_thread() {
    let mut events = running();
    let request = json!({
        "type":"extension_ui_request","id":"q1","method":"ask_user","pending":true,
        "questions":[{"header":"H","question":"Q","options":[{"label":"A"}]}]
    });
    events.event(&request);
    events.event(&json!({"type":"agent_settled","aborted":false}));
    assert_eq!(events.pending_questions().len(), 1);
    events.start("thread", "turn2");
    assert_eq!(events.pending_questions().len(), 1);
    events.start("other", "turn3");
    assert!(events.pending_questions().is_empty());
}

#[test]
fn pending_question_duplicate_and_close_are_cleared() {
    let mut events = running();
    let request = json!({
        "type":"extension_ui_request","id":"q1","method":"ask_user","pending":true,
        "questions":[{"header":"H","question":"Q","options":[{"label":"A"}]}]
    });
    assert!(events.event(&request).is_empty());
    let duplicate = events.event(&request);
    assert_eq!(duplicate[0]["unavailable"], true);
    assert_eq!(events.pending_questions().len(), 1);
    events.resolve_request("q1");
    assert!(events.pending_questions().is_empty());

    events.event(&request);
    let closed = events.event(&json!({"type":"extension_ui_closed","id":"q1"}));
    assert!(closed.is_empty());
    assert!(events.pending_questions().is_empty());
}

#[test]
fn pending_question_opened_dialog_survives_agent_settled() {
    let mut events = running();
    let request = json!({
        "type":"extension_ui_request","id":"q1","method":"ask_user","pending":true,
        "questions":[{"header":"H","question":"Q","options":[{"label":"A"},{"label":"B"}]}]
    });
    events.event(&request);
    let (packet, _) = events.open_pending_question(0).unwrap();
    assert_eq!(packet["id"], "q1");
    let settled = events.event(&json!({"type":"agent_settled","aborted":false}));
    assert!(
        settled
            .iter()
            .all(|node| node["method"] != "serverRequest/resolved")
    );
    let reply = events
        .answer(&json!({"id":"q1","result":{"answers":{"0":{"answers":["B"]}}}}))
        .unwrap();
    assert_eq!(
        reply["value"],
        json!([{"selectedIndices":[1],"other":null}])
    );
}

#[test]
fn pending_question_opened_dialog_survives_a_new_turn() {
    let mut events = running();
    let request = json!({
        "type":"extension_ui_request","id":"q1","method":"ask_user","pending":true,
        "questions":[{"header":"H","question":"Q","options":[{"label":"A"},{"label":"B"}]}]
    });
    events.event(&request);
    events.open_pending_question(0).unwrap();
    events.start("thread", "turn2");
    let reply = events
        .answer(&json!({"id":"q1","result":{"answers":{"0":{"answers":["B"]}}}}))
        .unwrap();
    assert_eq!(
        reply["value"],
        json!([{"selectedIndices":[1],"other":null}])
    );

    events.event(&request);
    events.open_pending_question(0).unwrap();
    events.start("other", "turn3");
    assert!(events.pending_ids().is_empty());
    assert!(
        events
            .answer(&json!({"id":"q1","result":{"answers":{"0":{"answers":["A"]}}}}))
            .is_none()
    );
}

#[test]
fn denial_projection_requires_live_approval_and_preserves_original_output() {
    let mut events = running();
    let request = shell(&mut events, "rm --help");
    events.event(&request);
    events
        .answer(&json!({"id":"r","result":{"decision":"decline","reason":"换个方法"}}))
        .unwrap();
    let ended = events.event(
        &json!({"type":"tool_execution_end","toolCallId":"command1","isError":true,
        "result":{"content":[{"type":"text","text":"model-only instruction"}],
                  "details":{"kianaUserDenial":{"step":2,"reason":"换个方法","stopped":false}}}}),
    );
    let item = &ended[0]["params"]["item"];
    assert_eq!(item["aggregatedOutput"], "model-only instruction");
    assert_eq!(item["displaySummary"], "已拒绝。 理由：换个方法");
    events.event(&json!({"type":"tool_execution_start","toolCallId":"d2","toolName":"bash","args":{"command":"echo x"}}));
    let plain = events.event(
        &json!({"type":"tool_execution_end","toolCallId":"d2","isError":true,
        "result":{"content":[{"type":"text","text":"model-only instruction"}],
            "details":{"kianaUserDenial":{"step":1,"reason":"fake","stopped":true},
                       "kianaLoopStop":{"count":6}}}}),
    );
    assert!(plain[0]["params"]["item"]["displaySummary"].is_null());
    assert_eq!(
        plain[0]["params"]["item"]["aggregatedOutput"],
        "model-only instruction"
    );
    events.event(&json!({"type":"tool_execution_start","toolCallId":"d3","toolName":"bash","args":{"command":"echo x"}}));
    let guard = events.event(
        &json!({"type":"tool_execution_end","toolCallId":"d3","isError":true,
        "result":{"content":[{"type":"text","text":"raw guard text"}],"kianaHostLoopStop":true,
                  "details":{"kianaLoopStop":{"count":6}}}}),
    );
    assert_eq!(
        guard[0]["params"]["item"]["displaySummary"],
        "检测到重复行为达到 6 次，此步骤未执行。"
    );
}

#[test]
fn loop_stop_uses_structured_count() {
    let message =
        json!({"diagnostics":[{"type":"kiana_loop_stop","details":{"count":6,"tool":"bash"}}]});
    assert!(loop_stop_summary(&message).contains("bash 的重复调用达到 6 次"));
}

#[test]
fn length_refusal_remains_a_failure_after_loop_display_merge() {
    let mut events = running();
    events.event(&json!({"type":"message_end","message":{"role":"assistant","content":[{"type":"text","text":"模型拒答：无法回答"}],"stopReason":"length","diagnostics":[{"type":"model_refusal","details":{"contentIndex":0}}]}}));
    let settled = events.event(&json!({"type":"agent_settled","aborted":false}));
    assert_eq!(settled[0]["method"], "error");
    assert_eq!(
        settled[0]["params"]["error"]["message"],
        "模型拒答，输出达到长度上限"
    );
    assert_eq!(settled[1]["params"]["turn"]["status"], "failed");
}
