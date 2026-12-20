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
    let (_, data) = snapshot::transcript(lines.as_bytes(), "example", dir).unwrap();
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
    assert!(snapshot::transcript(hidden.as_bytes(), "example", dir).is_none());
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
