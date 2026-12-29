use std::error::Error as _;
use std::fs;
use std::path::Path;
use std::time::{Duration, SystemTime};

use base64::Engine as _;
use kiana_session_core::export::{
    ExportFormat, ExportOptions, export_from_file, export_from_file_with_format,
    export_to_markdown, export_to_plain_text,
};
use kiana_session_core::session_manager::SessionManager;

const MESSAGE: &str = "</script><img src=x onerror=alert(1)> {{CSS}} $$ $& $' ````\n原文";
const HEADER: &str =
    r#"{"type":"session","version":3,"id":"s1","cwd":"/tmp","unknown":{"extra":true}}"#;

fn fixture(path: &Path) {
    let quoted = kiana_json::js_string::js_quote(MESSAGE);
    fs::write(
        path,
        format!(
            "{HEADER}\n{{\"type\":\"message\",\"id\":\"u1\",\"parentId\":null,\"message\":{{\"role\":\"user\",\"content\":{quoted}}},\"future\":[1,{}]}}",
            r#"{"k":"v"}"#
        ),
    )
    .expect("write fixture");
}

fn options(path: &Path) -> Option<ExportOptions<'_>> {
    Some(ExportOptions {
        output_path: Some(path.to_string_lossy().into_owned()),
        theme_name: Some("dark".into()),
        ..ExportOptions::default()
    })
}

fn html_payload(html: &str) -> serde_json::Value {
    let (_, suffix) = html
        .split_once(r#"<script id="session-data" type="application/json">"#)
        .expect("session script");
    let (data, _) = suffix.split_once("</script>").expect("script end");
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(data)
        .expect("base64");
    serde_json::from_slice(&bytes).expect("session payload")
}

#[test]
fn html_preserves_literal_session_text_without_breaking_script_context() {
    let dir = tempfile::tempdir().expect("tempdir");
    let source = dir.path().join("source.jsonl");
    fixture(&source);
    let target = dir.path().join("export.html");
    export_from_file(source.to_str().expect("path"), options(&target)).expect("HTML export");
    let html = fs::read_to_string(target).expect("read HTML");

    assert!(!html.contains("</script><img src=x onerror=alert(1)>"));
    assert_eq!(html.matches("</script>").count(), 5);
    assert!(!html.contains("{{CSS}}"));
    assert_eq!(
        html_payload(&html)["entries"][0]["message"]["content"],
        MESSAGE
    );
}

#[test]
fn markdown_and_plain_text_retain_the_full_session_payload() {
    let dir = tempfile::tempdir().expect("tempdir");
    let source = dir.path().join("source.jsonl");
    fixture(&source);
    let manager = SessionManager::open(source.to_str().expect("path"), None, None).expect("open");
    let md = dir.path().join("export.md");
    let txt = dir.path().join("export.txt");
    export_to_markdown(&manager, None, options(&md)).expect("live Markdown");
    export_to_plain_text(&manager, None, options(&txt)).expect("live plaintext");
    let markdown = fs::read_to_string(md).expect("Markdown");
    let plain = fs::read_to_string(txt).expect("plaintext");

    assert!(markdown.contains(&format!("`````text\n{MESSAGE}\n`````")));
    assert!(plain.contains(MESSAGE));
    let markdown_data = markdown
        .rsplit_once("## Session data\n\n")
        .expect("metadata section")
        .1;
    let json = markdown_data.lines().nth(1).expect("JSON fenced payload");
    let payload: serde_json::Value = serde_json::from_str(json).expect("parse Markdown data");
    assert_eq!(payload["header"]["unknown"]["extra"], true);
    assert_eq!(payload["entries"][0]["future"][1]["k"], "v");
    assert_eq!(payload["entries"][0]["message"]["content"], MESSAGE);
    assert!(plain.ends_with(&format!("{json}\n\n")));

    let offline = dir.path().join("offline.md");
    export_from_file_with_format(
        source.to_str().expect("path"),
        ExportFormat::Markdown,
        options(&offline),
    )
    .expect("offline Markdown");
    assert_eq!(
        fs::read_to_string(offline).expect("read Markdown"),
        markdown
    );
}

#[test]
fn offline_export_migrates_legacy_sessions_in_memory_without_source_writes() {
    let dir = tempfile::tempdir().expect("tempdir");
    let source = dir.path().join("legacy.jsonl");
    let contents = concat!(
        "{\"type\":\"session\",\"id\":\"legacy\",\"cwd\":\"/tmp\",\"future\":true}\n",
        "{\"type\":\"message\",\"message\":{\"role\":\"hookMessage\",\"content\":\"historical\"}}\n",
        "{\"type\":\"compaction\",\"firstKeptEntryIndex\":1,\"summary\":\"summary\"}"
    );
    fs::write(&source, contents).expect("write source");
    let old_time = SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000);
    fs::File::open(&source)
        .expect("open source")
        .set_times(fs::FileTimes::new().set_modified(old_time))
        .expect("set mtime");
    let before = source
        .metadata()
        .expect("metadata")
        .modified()
        .expect("mtime");
    let target = dir.path().join("export.html");
    export_from_file(source.to_str().expect("path"), options(&target)).expect("export");

    let html = fs::read_to_string(target).expect("HTML");
    let data = html_payload(&html);
    assert_eq!(data["header"]["version"], 3);
    assert_eq!(data["header"]["future"], true);
    assert_eq!(data["entries"][0]["message"]["role"], "custom");
    assert_eq!(data["entries"][0]["parentId"], serde_json::Value::Null);
    assert!(data["entries"][0]["id"].is_string());
    assert_eq!(
        data["entries"][1]["firstKeptEntryId"],
        data["entries"][0]["id"]
    );
    assert_eq!(data["entries"][1]["parentId"], data["entries"][0]["id"]);
    assert_eq!(data["leafId"], data["entries"][1]["id"]);

    assert_eq!(fs::read_to_string(&source).expect("source"), contents);
    assert_eq!(
        source
            .metadata()
            .expect("metadata")
            .modified()
            .expect("mtime"),
        before
    );
    assert_eq!(fs::read_dir(dir.path()).expect("list output").count(), 2);
}

#[test]
fn offline_export_refuses_to_overwrite_the_input_or_a_hard_link() {
    let dir = tempfile::tempdir().expect("tempdir");
    let source = dir.path().join("source.jsonl");
    fixture(&source);
    let contents = fs::read(&source).expect("source");
    let before = source
        .metadata()
        .expect("metadata")
        .modified()
        .expect("mtime");
    let alias = dir.path().join("alias");
    fs::hard_link(&source, &alias).expect("hard link");
    for target in [&source, &alias] {
        let error = export_from_file(source.to_str().expect("path"), options(target))
            .expect_err("must reject alias");
        assert!(error.source().is_some());
        assert!(error.to_string().contains("input session file"));
    }
    assert_eq!(fs::read(&source).expect("source is unchanged"), contents);
    assert_eq!(
        source
            .metadata()
            .expect("metadata")
            .modified()
            .expect("mtime"),
        before
    );
}

#[test]
fn html_omits_prompt_note_body_but_preserves_tree_links() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("source.jsonl");
    fs::write(&source, format!("{HEADER}\n{}\n{}\n{}",
        r#"{"type":"message","id":"u","parentId":null,"message":{"role":"user","content":"hello"}}"#,
        r#"{"type":"custom_message","id":"n","parentId":"u","customType":"kiana.prompt.note.v1","display":false,"content":"SECRET_NOTE_PATH","details":{"message":"SECRET_NOTE_PATH"}}"#,
        r#"{"type":"message","id":"a","parentId":"n","message":{"role":"assistant","content":[]}}"#,
    )).unwrap();
    let target = dir.path().join("export.html");
    export_from_file(source.to_str().unwrap(), options(&target)).unwrap();
    let payload = html_payload(&fs::read_to_string(target).unwrap());
    assert!(!payload.to_string().contains("SECRET_NOTE_PATH"));
    assert_eq!(payload["entries"][1]["id"], "n");
    assert_eq!(payload["entries"][2]["parentId"], "n");
}
