#![cfg(unix)]

use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::Duration;

use serde_json::{Value, json};

struct HttpHost {
    child: Child,
    endpoint: String,
    token: String,
}

impl Drop for HttpHost {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl HttpHost {
    fn start(root: &Path) -> Self {
        let token = "host-git-test-token-example".to_owned();
        let mut child = Command::new(env!("CARGO_BIN_EXE_kiana-host"))
            .args([
                "--protocol",
                "http",
                "--listen",
                "127.0.0.1:0",
                "--print-ready-json",
                "--offline",
                "--no-extensions",
                "--cwd",
            ])
            .arg(root)
            .env(
                "KIANA_CODING_AGENT_DIR",
                root.parent().unwrap().join("agent"),
            )
            .env("KIANA_HOST_TOKEN", &token)
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let mut stdout = BufReader::new(child.stdout.take().unwrap());
        let mut ready = String::new();
        stdout.read_line(&mut ready).unwrap();
        let ready: Value = serde_json::from_str(&ready).expect("HTTP daemon readiness");
        let endpoint = ready["base_url"]
            .as_str()
            .unwrap()
            .trim_start_matches("http://")
            .to_owned();
        Self {
            child,
            endpoint,
            token,
        }
    }

    fn request(&self, method: &str, path: &str, body: Value, status: u16) -> Value {
        let mut wire = TcpStream::connect(&self.endpoint).unwrap();
        wire.set_read_timeout(Some(Duration::from_secs(10)))
            .unwrap();
        let payload = serde_json::to_vec(&body).unwrap();
        write!(wire, "{method} {path} HTTP/1.1\r\nHost: {}\r\nConnection: close\r\nAuthorization: Bearer {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n", self.endpoint, self.token, payload.len()).unwrap();
        wire.write_all(&payload).unwrap();
        let mut response = String::new();
        wire.read_to_string(&mut response).unwrap();
        assert!(
            response.starts_with(&format!("HTTP/1.1 {status} ")),
            "{method} {path}: {response}"
        );
        serde_json::from_str(response.split_once("\r\n\r\n").unwrap().1).unwrap()
    }

    fn git(&self, base: &str, method: &str, path: &str, body: Value, status: u16) -> Value {
        self.request(method, &format!("{base}/git/{path}"), body, status)
    }

    fn scope(&self, base: &str, scope: &str) -> Value {
        self.git(
            base,
            "GET",
            &format!("diff?scope={scope}"),
            Value::Null,
            200,
        )
    }

    fn hunk(&self, base: &str, path: &str, index: usize, action: &str) -> Value {
        let scope = if action == "unstage" {
            "staged"
        } else {
            "worktree"
        };
        let diff = self.scope(base, scope);
        let file = diff["groups"]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|group| group["files"].as_array().unwrap())
            .find(|file| file["path"] == path)
            .unwrap_or_else(|| panic!("path {path} missing from {diff}"));
        self.git(base, "POST", "hunk", json!({"path": file["path"], "hunk_id": file["hunks"][index]["hunk_id"], "action": action}), 200)
    }
}

fn fixture(root: &Path) {
    let git = root.join(".git");
    fs::create_dir_all(git.join("objects")).unwrap();
    fs::create_dir_all(git.join("refs/heads")).unwrap();
    fs::write(git.join("HEAD"), "ref: refs/heads/fixture\n").unwrap();
    fs::write(git.join("config"), "[core]\n bare = false\n repositoryformatversion = 0\n[user]\n name = IDE Review Fixture\n email = fixture@example.invalid\n").unwrap();
}

fn git_read(root: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .current_dir(root)
        .args(["--no-optional-locks", "--no-pager"])
        .args(args)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap()
}

#[test]
fn git_review_mutates_real_index_and_worktree_and_shields_commits() {
    let directory = tempfile::tempdir().unwrap();
    let workspace = directory.path().join("workspace");
    fs::create_dir(&workspace).unwrap();
    let root = workspace.as_path();
    fixture(root);
    let path = root.join("file name.txt");
    let original: String = (1..35)
        .map(|line| format!("original {line:02}\n"))
        .collect();
    fs::write(&path, &original).unwrap();
    let host = HttpHost::start(root);
    let spaces = host.request("GET", "/api/v1/spaces", Value::Null, 200);
    let base = format!("/api/v1/spaces/{}", spaces[0]["space_id"].as_str().unwrap());
    let committed = host.git(
        &base,
        "POST",
        "commit",
        json!({"message":"Add fixture", "files":["file name.txt"], "run_secret_shield":true}),
        200,
    );
    let initial = committed["sha"].as_str().unwrap();
    assert_eq!(git_read(root, &["show", "HEAD:file name.txt"]), original);
    let blame = host.git(&base, "GET", "blame?path=file+name.txt", Value::Null, 200);
    assert_eq!(blame[0]["start_line"], 1);
    assert_eq!(blame[0]["end_line"], 34);
    assert_eq!(blame[0]["sha"], initial);
    assert_eq!(blame[0]["author"], "IDE Review Fixture");
    assert!(blame[0]["timestamp"].as_str().unwrap().ends_with('Z'));
    assert_eq!(blame[0]["summary"], "Add fixture");

    let changed = original
        .replace("original 03", "review one")
        .replace("original 30", "review two");
    fs::write(&path, &changed).unwrap();
    let accept = host.hunk(&base, "file name.txt", 0, "accept");
    assert_eq!(
        git_read(root, &["show", ":file name.txt"]),
        original.replace("original 03", "review one")
    );
    let unstage = host.hunk(&base, "file name.txt", 0, "unstage");
    assert_eq!(git_read(root, &["show", ":file name.txt"]), original);
    host.git(
        &base,
        "POST",
        "undo",
        json!({"undo_id": unstage["undo_id"]}),
        200,
    );
    host.git(
        &base,
        "POST",
        "undo",
        json!({"undo_id": accept["undo_id"]}),
        200,
    );
    assert_eq!(git_read(root, &["show", ":file name.txt"]), original);
    let revert = host.hunk(&base, "file name.txt", 1, "revert");
    assert_eq!(
        fs::read_to_string(&path).unwrap(),
        original.replace("original 03", "review one")
    );
    host.git(
        &base,
        "POST",
        "undo",
        json!({"undo_id": revert["undo_id"]}),
        200,
    );
    assert_eq!(fs::read_to_string(&path).unwrap(), changed);

    let secret = "ghp_0123456789ABCDEFGHIJKLMNOPQRST";
    fs::write(
        root.join("credential.env"),
        format!("# test fixture\nSERVICE_TOKEN={secret}\n"),
    )
    .unwrap();
    let blocked = host.git(&base, "POST", "commit", json!({"message":"Reject credential", "files":["credential.env"], "run_secret_shield":true}), 422);
    assert_eq!(
        blocked,
        json!({"code": "E_SECRET_DETECTED", "locations": [{"path": "credential.env", "line": 2}]})
    );
    host.hunk(&base, "credential.env", 0, "stage");
    fs::write(root.join("credential.env"), "# clean working file\n").unwrap();
    let from_index = host.git(
        &base, "POST", "commit",
        json!({"message":"Reject staged credential", "files":["credential.env"], "run_secret_shield":true}),
        422,
    );
    assert_eq!(from_index, blocked);
    assert_eq!(git_read(root, &["rev-parse", "HEAD"]).trim(), initial);
    assert_eq!(
        host.git(&base, "GET", "blame?path=../outside", Value::Null, 403)["code"],
        "E_PATH_OUTSIDE_WORKSPACE"
    );
}

#[test]
fn git_review_retains_only_ten_undos_and_preserves_unselected_index_entries() {
    let directory = tempfile::tempdir().unwrap();
    let workspace = directory.path().join("workspace");
    fs::create_dir(&workspace).unwrap();
    let root = workspace.as_path();
    fixture(root);
    let subtree = root.join("subtree");
    fs::create_dir(&subtree).unwrap();
    fs::write(subtree.join("selected.txt"), "first\n").unwrap();
    let host = HttpHost::start(root);
    let spaces = host.request("GET", "/api/v1/spaces", Value::Null, 200);
    let base = format!("/api/v1/spaces/{}", spaces[0]["space_id"].as_str().unwrap());
    host.git(
        &base,
        "POST",
        "commit",
        json!({"message":"First", "files":["subtree/selected.txt"], "run_secret_shield":true}),
        200,
    );
    fs::write(root.join("unrelated.txt"), "staged separately\n").unwrap();
    host.hunk(&base, "unrelated.txt", 0, "stage");
    assert_eq!(
        git_read(root, &["show", ":unrelated.txt"]),
        "staged separately\n"
    );

    let nested = host.request("POST", "/api/v1/spaces/open", json!({"path": subtree}), 200);
    let base = format!("/api/v1/spaces/{}", nested["space_id"].as_str().unwrap());
    let path = subtree.join("selected.txt");
    let mut undo = Vec::new();
    for step in 0..11 {
        fs::write(&path, format!("edited {step}\n")).unwrap();
        undo.push(host.hunk(&base, "selected.txt", 0, "revert")["undo_id"].clone());
        assert_eq!(fs::read_to_string(&path).unwrap(), "first\n");
    }
    host.git(&base, "POST", "undo", json!({"undo_id": undo[0]}), 404);
    host.git(&base, "POST", "undo", json!({"undo_id": undo[10]}), 200);
    assert_eq!(fs::read_to_string(&path).unwrap(), "edited 10\n");
    host.git(&base, "POST", "undo", json!({"undo_id": undo[9]}), 409);
    host.hunk(&base, "selected.txt", 0, "stage");
    fs::write(&path, "unstaged working edit\n").unwrap();
    host.git(
        &base,
        "POST",
        "commit",
        json!({"message":"Nested", "files":["selected.txt"], "run_secret_shield":true}),
        200,
    );
    assert_eq!(
        git_read(root, &["show", "HEAD:subtree/selected.txt"]),
        "edited 10\n"
    );
    assert_eq!(fs::read_to_string(path).unwrap(), "unstaged working edit\n");
    assert_eq!(
        git_read(root, &["diff", "--cached", "--name-only"]),
        "unrelated.txt\n"
    );
}
