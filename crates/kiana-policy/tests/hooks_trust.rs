use kiana_policy::hooks::{HookEvent, HookSource, HookTrust, HookTrustStatus, TrustHasher};
use serde_json::{Value, json};

fn handler_hash(handler: &Value) -> String {
    TrustHasher::default()
        .hash(HookEvent::PreToolUse, Some("bash"), handler)
        .unwrap()
}

#[test]
fn hash_is_stable_and_normalized() {
    let implicit = json!({"if": "Bash(echo:*)", "command": " echo 雪  "});
    let explicit = json!({"type": "command", "if": "Bash(echo:*)", "command": " echo 雪  "});
    let expected = "a3ae63dbe75f1acd6c885e533dbc1c36788881d2d253a397525beaf191fd4f72";
    assert_eq!(TrustHasher::HASH_VERSION, 2);
    assert_eq!(handler_hash(&implicit), expected);
    assert_eq!(handler_hash(&explicit), expected);
    assert_eq!(
        handler_hash(&json!({"command": "true"})),
        handler_hash(&json!({"command": "true", "if": null}))
    );
}

#[test]
fn hash_is_key_order_and_whitespace_insensitive() {
    let compact =
        kiana_json::parse(r#"{"type":"command","if":"Bash(echo:*)","command":"echo hi"}"#).unwrap();
    let formatted = kiana_json::parse(
        r#"{
          "command": "echo hi",
          "if": "Bash(echo:*)",
          "type": "command"
        }"#,
    )
    .unwrap();
    assert_eq!(handler_hash(&compact), handler_hash(&formatted));
}

#[test]
fn hash_excludes_status_message() {
    for handler in [
        json!({"command": "echo hi"}),
        json!({"type": "http", "url": "https://example.test/hook"}),
        json!({"type": "prompt", "prompt": "Check input"}),
    ] {
        let mut edited = handler.clone();
        edited["statusMessage"] = json!("Working");
        assert_eq!(handler_hash(&handler), handler_hash(&edited));
    }
}

#[test]
fn command_execution_options_require_reapproval() {
    let handler = json!({"type": "command", "command": "echo hi"});
    let approved = handler_hash(&handler);
    let trust = HookTrust::new(true, [approved.as_str()]);
    for (field, value) in [
        ("timeout", json!(12)),
        ("once", json!(true)),
        ("async", json!(true)),
        ("asyncRewake", json!(true)),
        ("enforcement", json!("enforcing")),
        ("on_failure", json!("block")),
    ] {
        let mut edited = handler.clone();
        edited[field] = value;
        let hooks = json!({"PreToolUse": [{"matcher": "bash", "hooks": [edited]}]});
        assert_ne!(approved, handler_hash(&edited), "{field}");
        let load = trust.load(HookSource::Project, &hooks);
        assert!(load.is_empty(), "{field}");
        assert_eq!(load.diagnostics[0].code, "pendingApproval", "{field}");
    }
}

#[test]
fn http_fields_and_prompt_model_require_reapproval() {
    let http = json!({"type": "http", "url": "https://example.test/hook"});
    let prompt = json!({"type": "prompt", "prompt": "Check input"});
    for (handler, field, value) in [
        (&http, "headers", json!({"X-Hook-Name": "check"})),
        (&http, "allowedEnvVars", json!(["HOOK_CONTEXT"])),
        (&http, "once", json!(true)),
        (&http, "if", json!("Bash(echo:*)")),
        (&http, "enforcement", json!("enforcing")),
        (&prompt, "model", json!("review-model")),
        (&prompt, "on_failure", json!("block")),
    ] {
        let original = handler_hash(handler);
        let mut edited = handler.clone();
        edited[field] = value;
        let hooks = json!({"PreToolUse": [{"matcher": "bash", "hooks": [edited]}]});
        let load = HookTrust::new(true, [original.as_str()]).load(HookSource::Project, &hooks);
        assert_ne!(original, handler_hash(&edited), "{field}");
        assert!(load.is_empty(), "{field}");
        assert_eq!(load.diagnostics[0].code, "pendingApproval", "{field}");
    }
}

#[test]
fn http_hash_canonicalizes_header_and_environment_order() {
    let first = kiana_json::parse(
        r#"{"type":"http","url":"https://example.test/hook",
             "headers":{"X-Hook-Id":"a","X-Hook-Mode":"b"},
             "allowedEnvVars":["HOOK_ID","HOOK_MODE"]}"#,
    )
    .unwrap();
    let reordered = kiana_json::parse(
        r#"{"type":"http","url":"https://example.test/hook",
             "headers":{"X-Hook-Mode":"b","X-Hook-Id":"a"},
             "allowed_env_vars":["HOOK_MODE","HOOK_ID","HOOK_MODE"]}"#,
    )
    .unwrap();
    assert_eq!(handler_hash(&first), handler_hash(&reordered));

    let differently_cased_headers = |headers: &str| {
        kiana_json::parse(&format!(
            r#"{{"type":"http","url":"https://example.test/hook","headers":{headers}}}"#
        ))
        .unwrap()
    };
    let first = differently_cased_headers(r#"{"X-Hook-Id":"a","x-hook-id":"b"}"#);
    let reordered = differently_cased_headers(r#"{"x-hook-id":"b","X-Hook-Id":"a"}"#);
    assert_ne!(handler_hash(&first), handler_hash(&reordered));
}

#[test]
fn changed_content_produces_new_hash() {
    let original = json!({"command": "echo hi", "if": "Bash(echo:*)"});
    let original_hash = handler_hash(&original);
    let trust = HookTrust::new(true, [original_hash.as_str()]);
    for (field, value) in [
        ("command", "echo ho"),
        ("command", "echo hi "),
        ("if", "Bash(printf:*)"),
    ] {
        let mut edited = original.clone();
        edited[field] = json!(value);
        let changed_hash = handler_hash(&edited);
        assert_ne!(changed_hash, original_hash);
        assert_eq!(
            trust.check(HookSource::Project, true, Some(&changed_hash)),
            HookTrustStatus::PendingApproval
        );
    }
}

#[test]
fn identical_content_shares_hash() {
    let user = json!({"type": "command", "command": "echo hi"});
    let project = json!({"type": "command", "command": "echo hi"});
    let approval = handler_hash(&user);
    assert_eq!(approval, handler_hash(&project));
    let trust = HookTrust::new(true, [approval.as_str()]);
    for (source, handler) in [(HookSource::User, user), (HookSource::Project, project)] {
        let hooks = json!({"PreToolUse": [{"matcher": "bash", "hooks": [handler]}]});
        let load = trust.load(source, &hooks);
        assert!(!load.is_empty());
        assert!(load.diagnostics.is_empty());
    }
}

#[test]
fn hash_version_change_invalidates_entries() {
    let handler = json!({"type": "command", "command": "echo hi"});
    let hooks = json!({"PreToolUse": [{"matcher": "bash", "hooks": [handler]}]});
    let approved = handler_hash(&handler);
    assert!(
        !HookTrust::new(true, [approved.as_str()])
            .load(HookSource::User, &hooks)
            .is_empty()
    );

    let v1 = TrustHasher::with_version(1);
    let old_hash = v1
        .hash(HookEvent::PreToolUse, Some("bash"), &handler)
        .unwrap();
    assert_ne!(approved, old_hash);
    let trust = HookTrust::new(true, [old_hash.as_str()]);
    assert_eq!(
        trust.check(HookSource::User, true, Some(&approved)),
        HookTrustStatus::PendingApproval
    );
    let load = trust.load(HookSource::User, &hooks);
    assert!(load.is_empty());
    assert_eq!(
        load.diagnostics
            .iter()
            .map(|item| (item.code.as_str(), item.path.as_str()))
            .collect::<Vec<_>>(),
        [
            ("hook_trust_version_mismatch", "hookTrust"),
            ("pendingApproval", "hooks.PreToolUse.0.hooks.0")
        ]
    );
    let reapproved = HookTrust::new(true, [approved.as_str(), old_hash.as_str()]);
    let load = reapproved.load(HookSource::User, &hooks);
    assert!(!load.is_empty());
    assert!(load.diagnostics.is_empty());

    let empty_trust = HookTrust::with_hasher(true, [], v1);
    assert!(
        empty_trust
            .load(HookSource::User, &hooks)
            .diagnostics
            .iter()
            .all(|item| item.code != "hook_trust_version_mismatch")
    );
}
