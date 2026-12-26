use super::*;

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
