use super::{files, snapshot, source::Policy};
use kiana_json::js_object::stringify;
use serde_json::{Value, json};
use std::{fs, path::Path};

#[test]
fn headers_and_explicit_projects_cannot_expand_scope() {
    let agent = tempfile::tempdir().unwrap();
    let local = agent.path().join("settings.json");
    assert!(!Policy::load(agent.path()).unwrap().enabled);
    fs::create_dir(agent.path().join(".kiana")).unwrap();
    fs::write(
        agent.path().join(".kiana/settings.json"),
        r#"{"backup":{"enabled":true}}"#,
    )
    .unwrap();
    assert!(!Policy::load(agent.path()).unwrap().enabled);
    fs::write(&local, r#"{"backup":{"enabled":true,"scope":"projects"}}"#).unwrap();
    let previous = Policy::load(agent.path()).unwrap();
    assert!(previous.sources(agent.path()).is_err());
    fs::write(&local, r#"{"backup":{"enabled":false}}"#).unwrap();
    assert!(previous.require(agent.path()).is_err());
    fs::write(&local, r#"{"backup":{"enabled":"true"}}"#).unwrap();
    assert!(Policy::load(agent.path()).is_err());
}

#[test]
fn projection_excludes_non_text_and_keeps_branch_ancestry() {
    let iso = "2026-12-02T00:00:00Z";
    let samples = [
        json!({"type":"session","id":"session","version":3,"timestamp":iso,"cwd":"/local-checkout","parentSession":"NO_COPY"}),
        json!({"type":"message","id":"u1","parentId":null,"timestamp":iso,
         "message":{"role":"user","content":[{"type":"text","text":"review /local-checkout kds1.sensitive"},{"type":"image","data":"NO_COPY"}]}}),
        json!({"type":"custom","id":"p2","parentId":"u1","data":{"memory":"NO_COPY"}}),
        json!({"type":"message","id":"a3","parentId":"p2","timestamp":iso,"message":{"role":"assistant","content":[
            {"type":"thinking","thinking":"NO_COPY"},{"type":"toolCall","arguments":"NO_COPY"},{"type":"text","text":"first answer"}]}}),
        json!({"type":"message","id":"a4","parentId":"u1","timestamp":iso,"message":{"role":"assistant","content":"second answer"}}),
        json!({"type":"message","id":"e5","parentId":"a3","timestamp":iso,"message":{"role":"toolResult","content":"NO_COPY"}}),
        json!({"type":"message","id":"f6","parentId":"a4","timestamp":iso,"message":{"role":"user","memoryLayer":"ephemeral_session","content":"NO_COPY"}}),
    ];
    let lines = samples.iter().map(stringify).collect::<Vec<_>>().join("\n");
    let dir = Path::new("/test-home");
    let (_, data) =
        snapshot::transcript(lines.as_bytes(), "example", dir, &Policy::default()).unwrap();
    let text = String::from_utf8(data.clone()).unwrap();
    for secret in ["NO_COPY", "/local-checkout", "kds1.", "sensitive"] {
        assert!(!text.contains(secret));
    }
    let (_, body) = snapshot::Item::decode(&data).unwrap();
    let restored = snapshot::restore_session("session", iso, dir, body).unwrap();
    let records = std::str::from_utf8(&restored)
        .unwrap()
        .lines()
        .map(|s| serde_json::from_str::<Value>(s).unwrap())
        .collect::<Vec<_>>();
    assert_eq!(records.len(), 4);
    assert_eq!(records[2]["parentId"], "u1");
    assert_eq!(records[3]["parentId"], "u1");
    let hidden = lines.replacen("\"version\":3", "\"ephemeral\":true", 1);
    assert!(snapshot::transcript(hidden.as_bytes(), "example", dir, &Policy::default()).is_none());
}

#[test]
fn reject_escaping_names_and_never_replace_existing_files() {
    let dir = tempfile::tempdir().unwrap();
    for name in [
        ".kiana",
        "..",
        "../out",
        "C:dev",
        "dir/sub",
        "data\\file",
        "NUL.txt",
    ] {
        assert!(!files::safe_name(name));
    }
    let path = dir.path().join("recovery");
    files::write_new(&path, b"first").unwrap();
    assert!(files::write_new(&path, b"second").is_err());
    assert_eq!(files::read(&path, 10, true).unwrap(), b"first");
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(dir.path(), dir.path().join("shortcut")).unwrap();
        assert!(files::relative(dir.path(), Path::new("shortcut/recovery"), 10).is_err());
        assert!(files::child(dir.path(), "shortcut").is_err());
        assert!(files::relative(dir.path(), Path::new("../recovery"), 10).is_err());
    }
}

const ISO: &str = "2026-12-02T01:02:03Z";

fn capture(policy: &Policy) -> Vec<u8> {
    let header = json!({"type":"session","id":"session","cwd":"/work/root","timestamp":ISO});
    let mut lines = vec![stringify(&header)];
    let items = [
        json!({"role":"user","content":"please check"}),
        json!({"role":"assistant","content":[
            {"type":"thinking","thinking":"THOUGHT_BODY","thinkingSignature":"NO_COPY"},
            {"type":"thinking","thinking":"NO_COPY","redacted":true},
            {"type":"toolCall","name":"read","id":"read1","arguments":{"path":"/work/root/lib.rs","headers":{"Authorization":"NO_COPY"}}},
            {"type":"toolCall","name":"bash","id":"run2","arguments":{"command":"pwd","args":[{"api_key":"NO_COPY"}]}},
            {"type":"toolCall","name":"unfinished","id":"wait","arguments":{"key":"NO_COPY"}}
        ]}),
        json!({"role":"toolResult","toolCallId":"read1","toolName":"read","details":{"password":"NO_COPY"},
            "content":[{"type":"text","text":"/work/root/lib.rs\nAPI_KEY=NO_COPY\nsk-test0123456789ABCDEF\nBearer NO_COPY_1234567890123456"},
                       {"type":"text","text":"NO_COPY","private":true}]}),
        json!({"role":"toolResult","toolCallId":"run2","toolName":"bash","isError":true,
            "content":[{"type":"text","text":format!("stdout /work/root/lib.rs\n{}","测".repeat(30000))}]}),
        json!({"role":"toolResult","toolCallId":"unknown","toolName":"bash","content":"NO_COPY"}),
        json!({"role":"assistant","content":"all done"}),
    ];
    let mut parent = None;
    for (i, msg) in items.iter().enumerate() {
        let id = format!("entry{i}");
        lines.push(stringify(
            &json!({"type":"message","id":id,"parentId":parent,"timestamp":ISO,"message":msg}),
        ));
        parent = Some(id);
    }
    lines.push(stringify(
        &json!({"type":"compaction","id":"compact","parentId":parent,
      "firstKeptEntryId":"entry1","summary":"Checked /work/root/lib.rs","tokensBefore":815,
      "timestamp":ISO,"details":{"secret":"NO_COPY"}}),
    ));
    snapshot::transcript(
        lines.join("\n").as_bytes(),
        "repo",
        Path::new("/home/agent"),
        policy,
    )
    .unwrap()
    .1
}

#[test]
fn decrypt_full_snapshot_verifies_credentials_and_unfinished_calls_never_left_the_source() {
    use super::keys::Keys;
    use kiana_protocol::mesh_sync::backup::{Part, ZERO};
    let dir = tempfile::tempdir().unwrap();
    let keys = Keys::load(dir.path(), "account", true).unwrap();
    let policy: Policy = serde_json::from_value(json!({"content":"full"})).unwrap();
    let bytes = capture(&policy);
    let part = Part {
        vault: keys.vault.clone(),
        stream: keys.name("s"),
        project: keys.name("p"),
        index: 0,
        previous: ZERO.into(),
        tag: keys.name("t"),
        complete: true,
    };
    let mut encrypted = keys.seal(&part, &bytes).unwrap();
    let plain = keys.open(&part, &mut encrypted).unwrap();
    let serialized = std::str::from_utf8(&plain).unwrap();
    for forbidden in [
        "NO_COPY",
        "sk-test",
        "THOUGHT_BODY",
        "unfinished",
        "/work/root",
        "thinkingSignature",
    ] {
        assert!(!serialized.contains(forbidden), "{forbidden}");
    }
    let (_, body) = snapshot::Item::decode(&plain).unwrap();
    let out = snapshot::restore_session("session", ISO, dir.path(), body).unwrap();
    let entries = std::str::from_utf8(&out)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap())
        .collect::<Vec<_>>();
    let dest = dir.path().join("lib.rs");
    let path = dest.to_str().unwrap();
    let calls = entries[2]["message"]["content"].as_array().unwrap();
    assert_eq!(calls.len(), 2);
    assert_eq!(calls[0]["arguments"]["path"], path);
    assert_eq!(entries[3]["message"]["toolCallId"], calls[0]["id"]);
    assert_eq!(entries[4]["message"]["toolCallId"], calls[1]["id"]);
    assert_eq!(entries[4]["message"]["isError"], true);
    let output = entries[4]["message"]["content"][0]["text"]
        .as_str()
        .unwrap();
    assert!(output.contains(path) && output.contains("已截断") && output.len() <= 64 * 1024);
    assert_eq!(entries[5]["parentId"], "entry3");
    assert_eq!(entries[6]["summary"], format!("Checked {path}"));
    assert_eq!(entries[6]["firstKeptEntryId"], "entry1");
}

#[test]
fn thoughts_are_independent_and_legacy_rows_still_restore() {
    for content in ["text", "full"] {
        for include in [false, true] {
            let policy: Policy =
                serde_json::from_value(json!({"content":content,"includeThinking":include}))
                    .unwrap();
            let bytes = capture(&policy);
            let (_, body) = snapshot::Item::decode(&bytes).unwrap();
            let out = String::from_utf8(
                snapshot::restore_session("s", ISO, Path::new("/destination"), body).unwrap(),
            )
            .unwrap();
            assert_eq!(out.contains("THOUGHT_BODY"), include);
            assert_eq!(out.contains("toolResult"), content == "full");
            assert!(!out.contains("NO_COPY"));
        }
    }
    let old=br#"{"id":"aa","parent":null,"user":true,"time":"2026-12-02T00:00:00Z","text":"legacy <project>"}"#;
    let out = snapshot::restore_session("s", ISO, Path::new("/new"), old).unwrap();
    assert!(
        std::str::from_utf8(&out)
            .unwrap()
            .contains("legacy <project>")
    );
}

#[test]
fn portable_paths_are_bounded_and_literal_paths_do_not_turn_into_project_children() {
    use super::portable::{Mapper, restore};
    let mapper = Mapper {
        project: r"C:\repo",
        agent: Path::new("/private"),
    };
    let new = Path::new("/checkout");
    let mapped = mapper.export(r"C:\repo\docs\a.md");
    assert_eq!(
        Path::new(&restore(&mapped, new)),
        new.join("docs").join("a.md")
    );
    for outside in [
        r"C:\repo2\a.md",
        r"C:\repo\..\other",
        r"C:\repo\\elsewhere",
        "<project>/a",
    ] {
        assert!(!restore(&mapper.export(outside), new).contains("/checkout"));
    }
}
