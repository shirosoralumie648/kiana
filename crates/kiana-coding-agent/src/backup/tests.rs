use super::{
    archives, files,
    keys::Keys,
    restore::{self, Reader, Status},
    snapshot,
    source::Policy,
};
use kiana_json::js_object::stringify;
use kiana_protocol::mesh_sync::backup::{Head, Part, ZERO};
use kiana_session_core::session_manager::get_default_session_dir_path;
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    fs,
    path::Path,
    sync::atomic::{AtomicUsize, Ordering},
};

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

fn user_body() -> String {
    format!(
        "{}\n",
        stringify(&json!({"id":"u1","parent":null,"time":ISO,"user":true,"text":"hello"}))
    )
}

fn assistant_calls(calls: &[(&str, &str, Value)]) -> Value {
    let calls = calls
        .iter()
        .map(|(id, name, arguments)| json!({"id":id,"name":name,"arguments":arguments}))
        .collect::<Vec<_>>();
    json!({"kind":"assistant","calls":calls,"thinking":[]})
}

fn tool_body(calls: &[(&str, &str, Value)]) -> String {
    let mut body = format!(
        "{}\n",
        stringify(&json!({"id":"u1","parent":null,"time":ISO,"user":true,"text":"run tools"}))
    );
    body.push_str(&format!(
        "{}\n",
        stringify(
            &json!({"id":"a1","parent":"u1","time":ISO,"user":false,"text":"working",
            "history":assistant_calls(calls)})
        )
    ));
    for (id, name, _) in calls {
        body.push_str(&format!(
            "{}\n",
            stringify(
                &json!({"id":format!("t-{id}"),"parent":"a1","time":ISO,"user":false,
                "text":"done","history":{"kind":"tool","id":id,"name":name,"failed":false}})
            )
        ));
    }
    body
}

fn session_data(project: &str, id: &str, body: &str) -> Vec<u8> {
    let mut bytes = snapshot::Item::Session {
        project: project.into(),
        id: id.into(),
        created: ISO.into(),
    }
    .encode();
    bytes.extend_from_slice(body.as_bytes());
    bytes
}

fn artifact_data(project: &str, name: &str, body: &[u8]) -> Vec<u8> {
    let mut bytes = snapshot::Item::Artifact {
        project: project.into(),
        name: name.into(),
    }
    .encode();
    bytes.extend_from_slice(body);
    bytes
}

fn head(keys: &Keys, stream: &str, project: &str, updated_at: u64) -> Head {
    Head {
        vault: keys.vault.clone(),
        stream: keys.name(stream),
        project: keys.name(&format!("project/{project}")),
        tag: keys.name("tag"),
        parts: 1,
        committed: 1,
        length: 0,
        updated_at,
    }
}

fn part(keys: &Keys, head: &Head) -> Part {
    Part {
        vault: keys.vault.clone(),
        project: head.project.clone(),
        stream: head.stream.clone(),
        index: 0,
        previous: ZERO.into(),
        tag: keys.name("part"),
        complete: true,
    }
}

struct FakeReader {
    heads: Vec<Head>,
    first: BTreeMap<String, super::Result<(Part, Vec<u8>)>>,
    rest: BTreeMap<String, super::Result<Vec<u8>>>,
    first_calls: AtomicUsize,
    rest_calls: AtomicUsize,
}

impl FakeReader {
    fn new() -> Self {
        Self {
            heads: Vec::new(),
            first: BTreeMap::new(),
            rest: BTreeMap::new(),
            first_calls: AtomicUsize::new(0),
            rest_calls: AtomicUsize::new(0),
        }
    }

    fn add(&mut self, keys: &Keys, head: Head, first: Vec<u8>, rest: super::Result<Vec<u8>>) {
        self.first
            .insert(head.stream.clone(), Ok((part(keys, &head), first)));
        self.rest.insert(head.stream.clone(), rest);
        self.heads.push(head);
    }
}

#[async_trait::async_trait]
impl Reader for FakeReader {
    fn heads(&self) -> Vec<Head> {
        self.heads.clone()
    }

    async fn first(&self, head: &Head, _keys: &Keys) -> super::Result<(Part, Vec<u8>)> {
        self.first_calls.fetch_add(1, Ordering::SeqCst);
        match self.first.get(&head.stream) {
            Some(Ok((part, data))) => Ok((part.clone(), data.clone())),
            Some(Err(error)) => Err(error.clone()),
            None => Err("缺少测试分片。".into()),
        }
    }

    async fn rest(
        &self,
        head: &Head,
        _keys: &Keys,
        _first: (Part, Vec<u8>),
    ) -> super::Result<Vec<u8>> {
        self.rest_calls.fetch_add(1, Ordering::SeqCst);
        match self.rest.get(&head.stream) {
            Some(Ok(data)) => Ok(data.clone()),
            Some(Err(error)) => Err(error.clone()),
            None => Err("缺少测试分片。".into()),
        }
    }
}

fn tree(root: &Path) -> BTreeMap<String, Vec<u8>> {
    fn walk(base: &Path, dir: &Path, out: &mut BTreeMap<String, Vec<u8>>) {
        for entry in fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            let rel = path
                .strip_prefix(base)
                .unwrap()
                .to_string_lossy()
                .into_owned();
            if path.is_dir() {
                out.insert(rel, b"<dir>".to_vec());
                walk(base, &path, out);
            } else {
                out.insert(rel, fs::read(&path).unwrap());
            }
        }
    }
    let mut out = BTreeMap::new();
    walk(root, root, &mut out);
    out
}

fn session_bucket(dir: &Path, cwd: &Path) -> std::path::PathBuf {
    let folder = get_default_session_dir_path(&cwd.to_string_lossy(), &dir.to_string_lossy());
    let name = Path::new(&folder).file_name().unwrap();
    dir.join("sessions").join(name)
}

#[tokio::test]
async fn trial_reports_corrupt_second_backup_and_leaves_directories_untouched() {
    let keydir = tempfile::tempdir().unwrap();
    let keys = Keys::load(keydir.path(), "account", true).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let cwd = tempfile::tempdir().unwrap();
    let scratch = tempfile::tempdir().unwrap();

    let good = session_data("repo", "sess-1", &user_body());
    let broken = session_data("repo", "sess-2", &user_body());
    let h1 = head(&keys, "stream-1", "repo", 200);
    let h2 = head(&keys, "stream-2", "repo", 100);
    let mut reader = FakeReader::new();
    reader.add(&keys, h1.clone(), good.clone(), Ok(good));
    reader.add(&keys, h2.clone(), broken, Err("分片校验失败。".into()));

    let sessions = session_bucket(dir.path(), cwd.path());
    fs::create_dir_all(&sessions).unwrap();
    fs::write(sessions.join("existing.jsonl"), b"existing session").unwrap();
    fs::write(cwd.path().join("work.txt"), b"work tree").unwrap();
    let restored = dir.path().join("restored/repo/old.md");
    fs::create_dir_all(restored.parent().unwrap()).unwrap();
    fs::write(&restored, b"old deliverable").unwrap();
    let before = tree(dir.path());
    let cwd_before = tree(cwd.path());

    let report = restore::trial_in(dir.path(), cwd.path(), &reader, &keys, None, scratch.path())
        .await
        .unwrap();

    assert_eq!(report.items.len(), 2);
    assert_eq!(report.items[0].status, Status::Restorable);
    assert_eq!(report.items[0].label.as_deref(), Some("sess-1"));
    assert_eq!(report.items[0].stream, h1.stream);
    assert_eq!(report.items[1].status, Status::Failed);
    assert_eq!(report.items[1].label.as_deref(), Some("sess-2"));
    assert_eq!(report.items[1].stream, h2.stream);
    assert!(report.items[1].detail.contains("分片校验失败"));
    assert!(report.items[1].hint.contains("kiana backup status"));
    assert!(report.items[1].hint.contains("kiana backup now"));
    assert!(report.temp_cleaned);
    assert_eq!(fs::read_dir(scratch.path()).unwrap().count(), 0);
    assert_eq!(reader.first_calls.load(Ordering::SeqCst), 2);
    assert_eq!(reader.rest_calls.load(Ordering::SeqCst), 2);
    assert_eq!(tree(dir.path()), before);
    assert_eq!(tree(cwd.path()), cwd_before);
    assert!(!dir.path().join(".backup.lock").exists());

    let notes = report.notes.join("\n");
    for phrase in [
        "没有修改现有会话",
        "不会执行历史命令",
        "不会启动定时任务",
        "不会重发外部请求",
        "不代表外部动作曾经成功",
        "不代表任务可以直接续跑",
    ] {
        assert!(notes.contains(phrase), "{phrase}");
    }
    let text = report.text();
    assert!(text.contains("无法打开"));
    assert!(text.contains("sess-2"));
    assert!(text.contains("临时文件：已清理"));
    let json: Value = serde_json::from_str(&report.json()).unwrap();
    assert_eq!(json["items"][1]["status"], "failed");
    assert_eq!(json["items"][1]["statusLabel"], "无法打开");
    assert_eq!(json["tempCleaned"], true);
    assert!(
        json["notIncluded"]
            .as_array()
            .unwrap()
            .iter()
            .any(|value| value.as_str().is_some_and(|s| s.contains("交付文件")))
    );
    assert!(
        json["notes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|value| value.as_str().is_some_and(|s| s.contains("续跑")))
    );
}

#[tokio::test]
async fn trial_explains_text_only_backup_and_missing_deliverables() {
    let keydir = tempfile::tempdir().unwrap();
    let keys = Keys::load(keydir.path(), "account", true).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let cwd = tempfile::tempdir().unwrap();
    let scratch = tempfile::tempdir().unwrap();
    let data = session_data("repo", "sess-1", &user_body());
    let h = head(&keys, "stream-1", "repo", 100);
    let mut reader = FakeReader::new();
    reader.add(&keys, h, data.clone(), Ok(data));

    let report = restore::trial_in(dir.path(), cwd.path(), &reader, &keys, None, scratch.path())
        .await
        .unwrap();

    assert_eq!(report.items[0].status, Status::Restorable);
    assert!(report.items[0].hint.contains("backup.content 设为 full"));
    assert!(
        report.items[0]
            .hint
            .contains("backup.scope 设为 sessionsAndArtifacts 或 projects")
    );
    let included = report.not_included.join("\n");
    assert!(included.contains("交付文件（deliverables）"));
    assert!(included.contains("会话归档内容"));
    assert!(included.contains("工具记录（本备份只有会话文字）"));
    assert!(included.contains("定时任务"));
    let hints = report.hints.join("\n");
    assert!(hints.contains("backup.content 设为 full"));
    assert!(hints.contains("backup.scope 设为 sessionsAndArtifacts 或 projects"));
    assert!(hints.contains("另行运行 kiana backup restore"));
    let text = report.text();
    assert!(text.contains("未包含："));
    assert!(text.contains("只有会话文字"));
    assert!(text.contains("另行运行 kiana backup restore"));
}

#[test]
fn trial_without_recovery_key_explains_next_steps() {
    let dir = tempfile::tempdir().unwrap();
    let error = match Keys::load(dir.path(), "account", false) {
        Ok(_) => panic!("不应在本机创建密钥"),
        Err(error) => error,
    };
    let hint = restore::key_hint(dir.path(), "account", error);
    assert!(hint.contains("本机没有可用的备份密钥"));
    assert!(hint.contains("kiana backup key export"));
    assert!(hint.contains("kiana backup key import"));
    assert!(hint.contains("kiana backup restore --dry-run"));
    assert!(!super::keys::local(dir.path(), "account"));
}

#[tokio::test]
async fn trial_reports_newer_formats_as_incompatible() {
    let keydir = tempfile::tempdir().unwrap();
    let keys = Keys::load(keydir.path(), "account", true).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let cwd = tempfile::tempdir().unwrap();
    let scratch = tempfile::tempdir().unwrap();
    let mut reader = FakeReader::new();

    let header = format!(
        "{}\n{}",
        stringify(
            &json!({"kind":"session","project":"repo","id":"sess-new","created":ISO,
            "formatVersion":2})
        ),
        user_body()
    );
    let h1 = head(&keys, "new-item", "repo", 400);
    reader.add(
        &keys,
        h1,
        header.as_bytes().to_vec(),
        Ok(header.as_bytes().to_vec()),
    );

    let unknown = format!(
        "{}\n{}",
        stringify(&json!({"kind":"workspace","project":"repo","id":"ws-1","created":ISO})),
        user_body()
    );
    let h2 = head(&keys, "unknown-kind", "repo", 300);
    reader.add(
        &keys,
        h2,
        unknown.as_bytes().to_vec(),
        Ok(unknown.as_bytes().to_vec()),
    );

    let mut future_turn = snapshot::Item::Session {
        project: "repo".into(),
        id: "sess-turn".into(),
        created: ISO.into(),
    }
    .encode();
    future_turn.extend_from_slice(
        format!(
            "{}\n",
            stringify(
                &json!({"id":"u1","parent":null,"time":ISO,"user":true,"text":"hi",
                "future":true})
            )
        )
        .as_bytes(),
    );
    let h3 = head(&keys, "newer-turn", "repo", 200);
    reader.add(&keys, h3, future_turn.clone(), Ok(future_turn));

    let mut newer_archive = snapshot::Item::Session {
        project: "repo".into(),
        id: "sess-archive".into(),
        created: ISO.into(),
    }
    .encode();
    newer_archive.extend_from_slice(user_body().as_bytes());
    newer_archive.push(archives::SEPARATOR);
    newer_archive.extend_from_slice(
        stringify(&json!({"owner":{"kind":"cloud"},"id":"archive-1","body":"x"})).as_bytes(),
    );
    let h4 = head(&keys, "newer-archive", "repo", 100);
    reader.add(&keys, h4, newer_archive.clone(), Ok(newer_archive));

    let report = restore::trial_in(dir.path(), cwd.path(), &reader, &keys, None, scratch.path())
        .await
        .unwrap();

    assert_eq!(report.items.len(), 4);
    for check in &report.items {
        assert_eq!(
            check.status,
            Status::Incompatible,
            "{}",
            check.label.as_deref().unwrap_or("")
        );
        assert!(check.hint.contains("升级 Kiana"));
    }
    assert_eq!(report.items[0].label.as_deref(), Some("sess-new"));
    assert_eq!(report.items[1].label.as_deref(), Some("ws-1"));
    assert_eq!(report.items[2].label.as_deref(), Some("sess-turn"));
    assert_eq!(report.items[3].label.as_deref(), Some("sess-archive"));
    let text = report.text();
    assert!(text.contains("版本不兼容"));
    assert!(text.contains("升级 Kiana"));
}

#[tokio::test]
async fn trial_never_runs_commands_schedules_or_requests() {
    let keydir = tempfile::tempdir().unwrap();
    let keys = Keys::load(keydir.path(), "account", true).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let cwd = tempfile::tempdir().unwrap();
    let scratch = tempfile::tempdir().unwrap();

    let marker = cwd.path().join("must-not-exist.txt");
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let url = format!("http://{}/ping", listener.local_addr().unwrap());
    let command = format!("touch {}", marker.display());
    let body = tool_body(&[
        ("c1", "bash", json!({"command": command})),
        ("c2", "http_request", json!({"url": url})),
    ]);
    let data = session_data("repo", "sess-tools", &body);
    let h = head(&keys, "stream-tools", "repo", 100);
    let mut reader = FakeReader::new();
    reader.add(&keys, h, data.clone(), Ok(data));

    let cron = dir.path().join("cron/jobs.json");
    fs::create_dir_all(cron.parent().unwrap()).unwrap();
    fs::write(&cron, b"{\"jobs\":[\"daily\"]}").unwrap();
    let before = tree(dir.path());

    let report = restore::trial_in(dir.path(), cwd.path(), &reader, &keys, None, scratch.path())
        .await
        .unwrap();

    assert_eq!(report.items.len(), 1);
    assert_eq!(report.items[0].status, Status::Restorable);
    assert!(report.items[0].detail.contains("成功读取、解密并解析"));
    assert!(!marker.exists());
    assert!(listener.accept().is_err());
    assert_eq!(fs::read(&cron).unwrap(), b"{\"jobs\":[\"daily\"]}");
    assert_eq!(tree(dir.path()), before);
    assert_eq!(reader.first_calls.load(Ordering::SeqCst), 1);
    assert_eq!(reader.rest_calls.load(Ordering::SeqCst), 1);
    let notes = report.notes.join("\n");
    for phrase in [
        "不会执行历史命令",
        "不会启动定时任务",
        "不会重发外部请求",
        "不代表外部动作曾经成功",
        "不代表任务可以直接续跑",
    ] {
        assert!(notes.contains(phrase), "{phrase}");
    }
    let text = report.text();
    assert!(text.contains("另行运行 kiana backup restore"));
    assert!(text.contains("正式恢复后仍需自行核对并重新选择"));
}

#[tokio::test]
async fn trial_reports_conflicts_without_overwriting_existing_files() {
    let keydir = tempfile::tempdir().unwrap();
    let keys = Keys::load(keydir.path(), "account", true).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let cwd = tempfile::tempdir().unwrap();
    let scratch = tempfile::tempdir().unwrap();

    let session = session_data("repo", "sess-1", &user_body());
    let artifact = artifact_data("repo", "deliverables/report.md", b"# new report\n");
    let hs = head(&keys, "stream-session", "repo", 200);
    let ha = head(&keys, "stream-artifact", "repo", 100);
    let mut reader = FakeReader::new();
    reader.add(&keys, hs, session.clone(), Ok(session));
    reader.add(&keys, ha, artifact.clone(), Ok(artifact));

    let sessions = session_bucket(dir.path(), cwd.path());
    fs::create_dir_all(&sessions).unwrap();
    let old_session = sessions.join("sess-1.jsonl");
    fs::write(&old_session, b"existing session bytes").unwrap();
    let old_file = dir.path().join("restored/repo/deliverables/report.md");
    fs::create_dir_all(old_file.parent().unwrap()).unwrap();
    fs::write(&old_file, b"old report").unwrap();
    let before = tree(dir.path());

    let report = restore::trial_in(dir.path(), cwd.path(), &reader, &keys, None, scratch.path())
        .await
        .unwrap();

    assert_eq!(report.items.len(), 2);
    assert_eq!(report.items[0].status, Status::Conflict);
    assert_eq!(report.items[1].status, Status::Conflict);
    assert!(report.items[0].hint.contains("--copy"));
    assert!(report.items[0].hint.contains("--skip-existing"));
    assert_eq!(fs::read(&old_session).unwrap(), b"existing session bytes");
    assert_eq!(fs::read(&old_file).unwrap(), b"old report");
    assert_eq!(tree(dir.path()), before);
    assert!(report.text().contains("冲突"));
    assert!(report.hints.join("\n").contains("--copy"));
}

#[tokio::test]
async fn trial_reports_missing_archives_and_accepts_included_ones() {
    let keydir = tempfile::tempdir().unwrap();
    let keys = Keys::load(keydir.path(), "account", true).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let cwd = tempfile::tempdir().unwrap();
    let scratch = tempfile::tempdir().unwrap();

    let archive_id = format!("o{}-{}", "a".repeat(24), "b".repeat(32));
    let uri = format!("artifact://{archive_id}");
    let body = tool_body(&[("c1", "read_archive", json!({"uri": uri}))]);
    let missing = session_data("repo", "sess-missing", &body);
    let mut included = snapshot::Item::Session {
        project: "repo".into(),
        id: "sess-included".into(),
        created: ISO.into(),
    }
    .encode();
    included.extend_from_slice(body.as_bytes());
    included.push(archives::SEPARATOR);
    included.extend_from_slice(
        stringify(&json!({"owner":{"kind":"agent"},"id":archive_id,"body":"ARCHIVE_BODY"}))
            .as_bytes(),
    );
    let h1 = head(&keys, "stream-missing", "repo", 200);
    let h2 = head(&keys, "stream-included", "repo", 100);
    let mut reader = FakeReader::new();
    reader.add(&keys, h1, missing.clone(), Ok(missing));
    reader.add(&keys, h2, included.clone(), Ok(included));

    let report = restore::trial_in(dir.path(), cwd.path(), &reader, &keys, None, scratch.path())
        .await
        .unwrap();

    assert_eq!(report.items.len(), 2);
    assert_eq!(report.items[0].status, Status::Missing);
    assert!(report.items[0].detail.contains(&archive_id));
    assert!(report.items[0].hint.contains("backup.content 设为 full"));
    assert!(
        report.items[0]
            .hint
            .contains("backup.scope 设为 sessionsAndArtifacts 或 projects")
    );
    assert_eq!(report.items[1].status, Status::Restorable);
    assert!(report.items[1].hint.is_empty());
    assert!(report.text().contains("缺失"));
    assert!(report.hints.join("\n").contains("backup.content 设为 full"));
}

#[tokio::test]
async fn restore_plans_before_writing_and_keeps_distinct_sources() {
    let keys_dir = tempfile::tempdir().unwrap();
    let keys = Keys::load(keys_dir.path(), "account", true).unwrap();
    let agent = tempfile::tempdir().unwrap();
    let roots = tempfile::tempdir().unwrap();
    let first = roots.path().join("one/project");
    let second = roots.path().join("two/project");
    fs::create_dir_all(&first).unwrap();
    fs::create_dir_all(&second).unwrap();
    let first = fs::canonicalize(first).unwrap();
    let second = fs::canonicalize(second).unwrap();
    let a = session_data("project", "session-a", &user_body());
    let b = session_data("project", "session-b", &user_body());
    let ha = head(&keys, "source-a", "project", 200);
    let hb = head(&keys, "source-b", "project", 100);
    let mut reader = FakeReader::new();
    reader.add(&keys, ha.clone(), a.clone(), Ok(a));
    reader.add(&keys, hb.clone(), b.clone(), Ok(b));
    let output = crate::Output::capture();
    let scratch = tempfile::tempdir().unwrap();
    let preview = restore::trial_in(agent.path(), &first, &reader, &keys, None, scratch.path())
        .await
        .unwrap();
    let json: Value = serde_json::from_str(&preview.json()).unwrap();
    assert_eq!(json["destinations"].as_array().unwrap().len(), 2);
    assert_eq!(json["destinations"][0]["stream"], ha.stream);
    assert_eq!(
        json["destinations"][0]["directory"],
        first.to_str().unwrap()
    );
    assert_eq!(json["destinations"][0]["sessions"], 1);
    assert!(
        restore::run_in(
            agent.path(),
            &first,
            &reader,
            &keys,
            &["--skip-existing"],
            &output,
            false
        )
        .await
        .is_err()
    );
    assert!(!agent.path().join("sessions").exists());

    let ma = format!("--map={}={}", ha.stream, first.display());
    let mb = format!("--map={}={}", hb.stream, second.display());
    assert!(
        restore::run_in(
            agent.path(),
            &first,
            &reader,
            &keys,
            &[&ma, "--skip-existing"],
            &output,
            false
        )
        .await
        .is_err()
    );
    assert!(!agent.path().join("sessions").exists());
    let (files, plan) = restore::run_in(
        agent.path(),
        &first,
        &reader,
        &keys,
        &[&ma, &mb, "--skip-existing"],
        &output,
        false,
    )
    .await
    .unwrap();
    assert_eq!(files.len(), 2);
    assert_eq!(plan.len(), 2);
    for (file, stream) in files.iter().zip([&ha.stream, &hb.stream]) {
        let text = fs::read_to_string(file).unwrap();
        assert!(text.contains("kiana.backup.source.v1"));
        assert!(text.contains(stream));
    }
    for (cwd, expected) in [(&first, "session-a"), (&second, "session-b")] {
        let bucket = session_bucket(agent.path(), cwd);
        let list = kiana_session_core::session_manager::SessionManager::list(
            &cwd.to_string_lossy(),
            Some(&bucket.to_string_lossy()),
            None,
            None,
        )
        .await
        .unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].id, expected);
    }

    let child = std::process::Command::new(std::env::current_exe().unwrap())
        .arg("restore_global_listing_child")
        .arg("--nocapture")
        .env(kiana_core::config::ENV_AGENT_DIR, agent.path())
        .env(
            kiana_core::config::ENV_SESSION_DIR,
            agent.path().join("sessions"),
        )
        .env("Z778_GLOBAL_LIST_CHILD", "1")
        .output()
        .unwrap();
    assert!(
        child.status.success(),
        "global listing failed: {}",
        String::from_utf8_lossy(&child.stderr)
    );
    assert!(String::from_utf8_lossy(&child.stdout).contains("z778 global listing checked"));
    let merged_agent = tempfile::tempdir().unwrap();
    let (files, _) = restore::run_in(
        merged_agent.path(),
        &first,
        &reader,
        &keys,
        &["--merge", "--skip-existing"],
        &output,
        false,
    )
    .await
    .unwrap();
    assert_eq!(files.len(), 2);
    let bucket = session_bucket(merged_agent.path(), &first);
    let list = kiana_session_core::session_manager::SessionManager::list(
        &first.to_string_lossy(),
        Some(&bucket.to_string_lossy()),
        None,
        None,
    )
    .await
    .unwrap();
    assert_eq!(list.len(), 2);
    for (file, stream) in files.iter().zip([&ha.stream, &hb.stream]) {
        assert!(fs::read_to_string(file).unwrap().contains(stream));
    }
}

#[tokio::test]
async fn restore_does_not_collapse_different_projects_with_the_same_session_id() {
    let keys_dir = tempfile::tempdir().unwrap();
    let keys = Keys::load(keys_dir.path(), "account", true).unwrap();
    let agent = tempfile::tempdir().unwrap();
    let root = tempfile::tempdir().unwrap();
    let a_dir = root.path().join("atlas");
    let b_dir = root.path().join("garden");
    fs::create_dir_all(&a_dir).unwrap();
    fs::create_dir_all(&b_dir).unwrap();
    let a = session_data("atlas", "same-id", &user_body());
    let b = session_data("garden", "same-id", &user_body());
    let ha = head(&keys, "atlas", "atlas", 200);
    let hb = head(&keys, "garden", "garden", 100);
    let mut reader = FakeReader::new();
    reader.add(&keys, ha.clone(), a.clone(), Ok(a));
    reader.add(&keys, hb.clone(), b.clone(), Ok(b));
    let ma = format!("--map={}={}", ha.stream, a_dir.display());
    let mb = format!("--map={}={}", hb.stream, b_dir.display());
    let output = crate::Output::capture();
    let (files, plan) = restore::run_in(
        agent.path(),
        &a_dir,
        &reader,
        &keys,
        &[&ma, &mb, "--skip-existing"],
        &output,
        false,
    )
    .await
    .unwrap();
    assert_eq!(files.len(), 2);
    assert_eq!(
        plan.iter()
            .map(|row| row.project.as_str())
            .collect::<Vec<_>>(),
        ["atlas", "garden"]
    );
    assert_ne!(files[0].parent(), files[1].parent());
}

#[tokio::test]
async fn restore_global_listing_child() {
    if std::env::var_os("Z778_GLOBAL_LIST_CHILD").is_none() {
        return;
    }
    let list = kiana_session_core::session_manager::SessionManager::list_all(None, None)
        .await
        .unwrap();
    let ids = list
        .iter()
        .map(|row| row.id.as_str())
        .collect::<std::collections::BTreeSet<_>>();
    assert_eq!(
        ids,
        std::collections::BTreeSet::from(["session-a", "session-b"])
    );
    println!("z778 global listing checked");
}

#[test]
fn restore_interactive_cancel_before_writing() {
    use std::io::Write;
    let root = tempfile::tempdir().unwrap();
    let mut child = std::process::Command::new(std::env::current_exe().unwrap())
        .arg("restore_interactive_cancel_child")
        .arg("--nocapture")
        .env("Z778_CANCEL_CHILD", root.path())
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(b"q\n").unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(
        output.status.success(),
        "cancel child failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(String::from_utf8_lossy(&output.stdout).contains("z778 cancellation checked"));
}

#[tokio::test]
async fn restore_interactive_cancel_child() {
    let Some(root) = std::env::var_os("Z778_CANCEL_CHILD") else {
        return;
    };
    let root = std::path::PathBuf::from(root);
    let key_dir = root.join("keys");
    let agent = root.join("agent");
    let project = root.join("project");
    fs::create_dir_all(&key_dir).unwrap();
    fs::create_dir_all(&agent).unwrap();
    fs::create_dir_all(&project).unwrap();
    let keys = Keys::load(&key_dir, "account", true).unwrap();
    let mut reader = FakeReader::new();
    for (name, project) in [("a", "atlas"), ("b", "garden")] {
        let data = session_data(project, name, &user_body());
        let head = head(&keys, name, project, 1);
        reader.add(&keys, head, data.clone(), Ok(data));
    }
    let output = crate::Output::capture();
    assert!(
        restore::run_in(&agent, &project, &reader, &keys, &[], &output, true)
            .await
            .is_err()
    );
    assert!(!agent.join("sessions").exists());
    assert_eq!(reader.rest_calls.load(Ordering::SeqCst), 0);
    println!("z778 cancellation checked");
}

#[tokio::test]
async fn restore_selected_stream_ignores_unrelated_unreadable_backup() {
    let key_dir = tempfile::tempdir().unwrap();
    let keys = Keys::load(key_dir.path(), "account", true).unwrap();
    let agent = tempfile::tempdir().unwrap();
    let project = tempfile::tempdir().unwrap();
    let good = session_data("atlas", "good-session", &user_body());
    let a = head(&keys, "good", "atlas", 200);
    let b = head(&keys, "broken", "garden", 100);
    let mut reader = FakeReader::new();
    reader.add(&keys, a.clone(), good.clone(), Ok(good));
    reader.heads.push(b.clone());
    reader
        .first
        .insert(b.stream.clone(), Err("首片损坏".into()));
    let output = crate::Output::capture();
    let (files, plan) = restore::run_in(
        agent.path(),
        project.path(),
        &reader,
        &keys,
        &[&a.stream, "--skip-existing"],
        &output,
        false,
    )
    .await
    .unwrap();
    assert_eq!(files.len(), 1);
    assert_eq!(plan[0].stream, a.stream);
    assert_eq!(reader.first_calls.load(Ordering::SeqCst), 2);

    let empty_agent = tempfile::tempdir().unwrap();
    let error = restore::run_in(
        empty_agent.path(),
        project.path(),
        &reader,
        &keys,
        &["atlas", "--skip-existing"],
        &output,
        false,
    )
    .await
    .err()
    .unwrap();
    assert!(error.contains("无法识别备份"));
    assert!(error.contains("不能确认"));
    assert!(error.contains(&b.stream));
    assert!(!empty_agent.path().join("sessions").exists());
}

#[tokio::test]
async fn restore_later_read_failure_reports_previously_saved_file() {
    let key_dir = tempfile::tempdir().unwrap();
    let keys = Keys::load(key_dir.path(), "account", true).unwrap();
    let agent = tempfile::tempdir().unwrap();
    let project = tempfile::tempdir().unwrap();
    let a = session_data("atlas", "good-session", &user_body());
    let b = session_data("garden", "bad-session", &user_body());
    let mut reader = FakeReader::new();
    reader.add(&keys, head(&keys, "good", "atlas", 200), a.clone(), Ok(a));
    reader.add(
        &keys,
        head(&keys, "bad", "garden", 100),
        b,
        Err("后续分片损坏".into()),
    );
    let error = restore::run_in(
        agent.path(),
        project.path(),
        &reader,
        &keys,
        &["--merge", "--skip-existing"],
        &crate::Output::capture(),
        false,
    )
    .await
    .err()
    .unwrap();
    assert!(error.contains("此前已恢复 1 项"));
    assert!(error.contains("good-session.jsonl"));
    assert!(error.contains("后续分片损坏"));
    assert_eq!(
        fs::read_dir(session_bucket(agent.path(), project.path()))
            .unwrap()
            .count(),
        1
    );
}
