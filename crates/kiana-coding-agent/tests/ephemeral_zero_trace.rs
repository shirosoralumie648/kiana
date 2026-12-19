//! Process-level coverage for the filesystem boundaries of a temporary login and session.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Output, Stdio};
use std::time::{Duration, SystemTime};

use tempfile::TempDir;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, Command};

const KEY: &str = "sk-ephemeral-fixture-only";
const LOGIN: &[&str] = &[
    "auth",
    "login",
    "--ephemeral",
    "--provider",
    "anthropic",
    "--api-key-stdin",
];
const RPC_REQUESTS: &[u8] = br#"{"id":"name","type":"set_session_name","name":"temporary title"}
{"id":"bash","type":"bash","command":"echo ephemeral > shell-output.txt"}
{"id":"switch","type":"switch_session","sessionPath":"./recordings/old.jsonl"}
{"id":"export","type":"export_html","outputPath":"./exported.html"}
{"id":"state","type":"get_state"}
"#;

struct Workspace(TempDir);

impl Workspace {
    fn new() -> Self {
        let dir = tempfile::tempdir().expect("create isolated workspace");
        for child in ["home", "agent", "project"] {
            fs::create_dir(dir.path().join(child)).expect("create workspace directories");
        }
        Self(dir)
    }

    fn path(&self, relative: &str) -> PathBuf {
        self.0.path().join(relative)
    }

    fn write(&self, relative: &str, contents: &str) {
        let path = self.path(relative);
        fs::create_dir_all(path.parent().expect("fixture parent")).expect("create fixture parent");
        fs::write(path, contents).expect("write fixture");
    }

    fn spawn(&self, binary: &str, args: &[&str]) -> Child {
        let home = self.path("home");
        let agent = self.path("agent");
        Command::new(binary)
            .args(args)
            .current_dir(self.path("project"))
            .env_clear()
            .env("HOME", &home)
            .env("USERPROFILE", &home)
            .env("APPDATA", home.join("appdata"))
            .env("LOCALAPPDATA", home.join("local-appdata"))
            .env("XDG_CONFIG_HOME", home.join("config"))
            .env("XDG_CACHE_HOME", home.join("cache"))
            .env("XDG_STATE_HOME", home.join("state"))
            .env("KIANA_AGENT_DIR", &agent)
            .env("KIANA_CODING_AGENT_DIR", &agent)
            .env(
                "KIANA_PACKAGE_DIR",
                Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/package_root"),
            )
            .env("KIANA_OFFLINE", "1")
            .env("KIANA_LOG", "trace")
            .env("KIANA_TELEMETRY", "1")
            .env("NO_COLOR", "1")
            .env("TERM", "dumb")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .expect("start kiana")
    }

    async fn run(&self, binary: &str, args: &[&str], input: &[u8]) -> Output {
        let mut child = self.spawn(binary, args);
        let mut stdin = child.stdin.take().expect("child stdin");
        stdin.write_all(input).await.expect("send request");
        drop(stdin);
        tokio::time::timeout(Duration::from_secs(20), child.wait_with_output())
            .await
            .expect("kiana timed out")
            .expect("wait for kiana")
    }

    async fn assert_login(&self) {
        let output = self
            .run(env!("CARGO_BIN_EXE_kiana"), LOGIN, KEY.as_bytes())
            .await;
        // Offline mode cannot authenticate a new key, even for an ephemeral session.
        assert!(!output.status.success());
        assert!(String::from_utf8_lossy(&output.stderr).contains("离线模式"));
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(!stdout.contains(KEY));
        assert!(!String::from_utf8_lossy(&output.stderr).contains(KEY));
    }

    async fn assert_memory_only_session(&self) {
        let output = run_rpc(self.spawn(
            env!("CARGO_BIN_EXE_kiana-rpc"),
            &[
                "--ephemeral",
                "--memory",
                "--session-dir",
                "./recordings",
                "--model",
                "openai/gpt-4o-mini",
                "--api-key",
                KEY,
            ],
        ))
        .await;
        let stdout = stdout(&output);
        let responses: BTreeMap<String, serde_json::Value> = stdout
            .lines()
            .filter_map(|line| kiana_json::parse(line).ok())
            .filter_map(|value| Some((value.get("id")?.as_str()?.to_owned(), value)))
            .collect();
        assert_eq!(responses["name"]["success"], true, "{stdout}");
        for (id, reason) in [
            (
                "bash",
                "Shell execution is disabled in an ephemeral session",
            ),
            (
                "switch",
                "Opening a saved session is disabled in an ephemeral session",
            ),
            ("export", "Cannot export in-memory session to HTML"),
        ] {
            let response = &responses[id];
            assert_eq!(response["success"], false, "{stdout}");
            assert_eq!(response["error"], reason, "{stdout}");
        }
        let state = &responses["state"];
        assert_eq!(state["success"], true, "{stdout}");
        assert_eq!(state["data"]["sessionName"], "temporary title", "{stdout}");
        assert!(state["data"].get("sessionFile").is_none(), "{stdout}");
    }

    fn snapshot(&self) -> Snapshot {
        let mut entries = Snapshot::new();
        collect_snapshot(self.0.path(), self.0.path(), &mut entries);
        entries
    }

    fn assert_unchanged(&self, before: &Snapshot) {
        let after = self.snapshot();
        let added: Vec<_> = after
            .keys()
            .filter(|path| !before.contains_key(*path))
            .collect();
        let removed: Vec<_> = before
            .keys()
            .filter(|path| !after.contains_key(*path))
            .collect();
        let modified: Vec<_> = before
            .iter()
            .filter_map(|(path, entry)| {
                (after.get(path).is_some_and(|new| new != entry)).then_some(path)
            })
            .collect();
        assert!(
            added.is_empty() && removed.is_empty() && modified.is_empty(),
            "ephemeral process changed isolated filesystem (added: {added:?}, removed: {removed:?}, modified: {modified:?})"
        );
    }
}

async fn run_rpc(mut child: Child) -> Output {
    let mut stdin = child.stdin.take().expect("child stdin");
    let mut stdout = BufReader::new(child.stdout.take().expect("child stdout"));
    tokio::time::timeout(Duration::from_secs(20), async move {
        stdin
            .write_all(b"{\"id\":\"new\",\"type\":\"new_session\"}\n")
            .await
            .expect("send new_session");
        let mut line = String::new();
        loop {
            line.clear();
            assert_ne!(
                stdout
                    .read_line(&mut line)
                    .await
                    .expect("read RPC response"),
                0,
                "RPC exited before new_session response"
            );
            if let Ok(response) = kiana_json::parse(&line)
                && response["id"] == "new"
            {
                assert_eq!(response["success"], true, "{line}");
                break;
            }
        }
        stdin
            .write_all(RPC_REQUESTS)
            .await
            .expect("send RPC requests");
        drop(stdin);
        let mut buffered = Vec::new();
        stdout
            .read_to_end(&mut buffered)
            .await
            .expect("read remaining RPC output");
        let mut output = child.wait_with_output().await.expect("wait for kiana-rpc");
        output.stdout = buffered;
        output
    })
    .await
    .expect("kiana-rpc timed out")
}

fn stdout(output: &Output) -> &str {
    assert!(output.status.success(), "{output:?}");
    std::str::from_utf8(&output.stdout).expect("kiana stdout is UTF-8")
}

type Snapshot = BTreeMap<PathBuf, Entry>;

#[derive(PartialEq, Eq)]
enum Entry {
    Directory,
    File {
        contents: Vec<u8>,
        modified: SystemTime,
        permissions: fs::Permissions,
    },
    Symlink(PathBuf),
}

fn collect_snapshot(root: &Path, directory: &Path, entries: &mut Snapshot) {
    for item in fs::read_dir(directory).expect("read snapshot directory") {
        let item = item.expect("read snapshot entry");
        let path = item.path();
        let meta = item.metadata().expect("stat snapshot entry");
        let value = if meta.is_dir() {
            collect_snapshot(root, &path, entries);
            Entry::Directory
        } else if meta.is_symlink() {
            Entry::Symlink(fs::read_link(&path).expect("read snapshot symlink"))
        } else {
            assert!(meta.is_file(), "unexpected snapshot entry {path:?}");
            Entry::File {
                contents: fs::read(&path).expect("read snapshot file"),
                modified: meta.modified().expect("read snapshot modification time"),
                permissions: meta.permissions(),
            }
        };
        entries.insert(
            path.strip_prefix(root)
                .expect("relative snapshot path")
                .to_owned(),
            value,
        );
    }
}

#[tokio::test]
async fn ephemeral_login_and_named_rpc_session_leave_isolated_directories_empty() {
    let workspace = Workspace::new();
    let before = workspace.snapshot();

    workspace.assert_login().await;
    workspace.assert_unchanged(&before);
    workspace.assert_memory_only_session().await;
    workspace.assert_unchanged(&before);
}

#[tokio::test]
async fn ephemeral_login_and_rpc_session_preserve_existing_state() {
    let workspace = Workspace::new();
    workspace.write(
        "agent/settings.json",
        r#"{"apiKeys":{"anthropic":"sk-legacy-fixture"},"credentials":{"store":"file"},"memory":{"enabled":true,"autoExtract":true}}"#,
    );
    workspace.write(
        "agent/auth.json",
        r#"{"anthropic":{"type":"api_key","key":"sk-saved-fixture"}}"#,
    );
    workspace.write("agent/logs/kiana.log", "existing log\n");
    workspace.write("agent/device.key", "existing device-key fixture\n");
    workspace.write(
        "project/recordings/old.jsonl",
        "{\"type\":\"session\",\"version\":3,\"id\":\"existing\"}\n",
    );
    workspace.write(
        "project/.kiana/memory/MEMORY.md",
        "existing project memory\n",
    );
    workspace.write("home/.kiana/memory/MEMORY.md", "existing user memory\n");
    let before = workspace.snapshot();

    workspace.assert_login().await;
    workspace.assert_unchanged(&before);
    workspace.assert_memory_only_session().await;
    workspace.assert_unchanged(&before);
}

#[tokio::test]
async fn ephemeral_rejects_persistent_subcommands_with_global_flags_on_either_side() {
    let workspace = Workspace::new();
    let before = workspace.snapshot();
    for args in [
        &["--ephemeral", "work", "list"][..],
        &["--ephemeral", "uninstall", "some-package"],
        &["--offline", "--ephemeral", "--no-config", "doctor", "--env"],
        &["doctor", "--ephemeral", "--env"],
    ] {
        let output = workspace.run(env!("CARGO_BIN_EXE_kiana"), args, &[]).await;
        assert_eq!(output.status.code(), Some(1), "{output:?}");
        assert!(output.stdout.is_empty(), "{output:?}");
        assert!(
            String::from_utf8_lossy(&output.stderr).contains("unavailable with --ephemeral"),
            "{output:?}"
        );
    }
    workspace.assert_unchanged(&before);
}

#[tokio::test]
async fn ephemeral_print_disables_local_host_commands_and_ignores_disk_configuration() {
    let workspace = Workspace::new();
    for path in [
        "agent/auth.json",
        "agent/models.json",
        "agent/settings.json",
        "project/.kiana/settings.json",
    ] {
        workspace.write(path, "{malformed");
    }
    let before = workspace.snapshot();
    for (message, refusal) in [
        (
            "/doctor",
            "/doctor is not available in non-interactive mode",
        ),
        (
            "/worktree list",
            "/worktree is unavailable with --ephemeral",
        ),
        ("/work status", "/work is unavailable with --ephemeral"),
        ("/agents", "/agents is unavailable with --ephemeral"),
    ] {
        let output = workspace
            .run(
                env!("CARGO_BIN_EXE_kiana"),
                &[
                    "--ephemeral",
                    "--api-key-stdin",
                    "--model",
                    "openai/gpt-4o-mini",
                    "-p",
                    message,
                ],
                KEY.as_bytes(),
            )
            .await;
        assert_eq!(output.status.code(), Some(2), "{output:?}");
        assert!(output.stdout.is_empty(), "{output:?}");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(stderr.contains(refusal), "{stderr}");
        assert!(!stderr.contains(KEY));
    }
    workspace.assert_unchanged(&before);
}
