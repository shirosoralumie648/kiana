use kiana_hooks::{HookEvent, HookSource, HookTrust, HookTrustStatus, TrustHasher};
use serde_json::{Value, json};

fn command_hash(handler: &Value) -> String {
    TrustHasher::default()
        .hash(HookEvent::PreToolUse, Some("bash"), handler)
        .unwrap()
}

#[test]
fn hash_is_stable_and_normalized() {
    let implicit = json!({"if": "Bash(echo:*)", "command": " echo 雪  "});
    let explicit = json!({"type": "command", "if": "Bash(echo:*)", "command": " echo 雪  "});
    let expected = "e6bc0c2fcd980a5433975f30b7b233b5021cbffea1b38b8960a240b7d6c3902e";
    assert_eq!(command_hash(&implicit), expected);
    assert_eq!(command_hash(&explicit), expected);
    assert_eq!(
        command_hash(&json!({"command": "true"})),
        command_hash(&json!({"command": "true", "if": null}))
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
    assert_eq!(command_hash(&compact), command_hash(&formatted));
}

#[test]
fn hash_excludes_non_security_fields() {
    let handler = json!({"type": "command", "command": "echo hi"});
    for (field, value) in [
        ("timeout", json!(12)),
        ("statusMessage", json!("working")),
        ("once", json!(true)),
        ("async", json!(true)),
        ("asyncRewake", json!(true)),
    ] {
        let mut edited = handler.clone();
        edited[field] = value;
        assert_eq!(command_hash(&handler), command_hash(&edited), "{field}");
    }
}

#[test]
fn changed_content_produces_new_hash() {
    let original = json!({"command": "echo hi", "if": "Bash(echo:*)"});
    let original_hash = command_hash(&original);
    let trust = HookTrust::new(true, [original_hash.as_str()]);
    for (field, value) in [
        ("command", "echo ho"),
        ("command", "echo hi "),
        ("if", "Bash(printf:*)"),
    ] {
        let mut edited = original.clone();
        edited[field] = json!(value);
        let changed_hash = command_hash(&edited);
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
    let approval = command_hash(&user);
    assert_eq!(approval, command_hash(&project));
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
    let approved = command_hash(&handler);
    assert!(
        !HookTrust::new(true, [approved.as_str()])
            .load(HookSource::User, &hooks)
            .is_empty()
    );

    let v2 = TrustHasher::with_version(2);
    let new_hash = v2
        .hash(HookEvent::PreToolUse, Some("bash"), &handler)
        .unwrap();
    assert_ne!(approved, new_hash);
    let trust = HookTrust::with_hasher(true, [approved.as_str()], v2);
    for hash in [&approved, &new_hash] {
        assert_eq!(
            trust.check(HookSource::User, true, Some(hash)),
            HookTrustStatus::PendingApproval
        );
    }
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
    let empty_trust = HookTrust::with_hasher(true, [], v2);
    assert!(
        empty_trust
            .load(HookSource::User, &hooks)
            .diagnostics
            .iter()
            .all(|item| item.code != "hook_trust_version_mismatch")
    );
}
