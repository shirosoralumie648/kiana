use std::io::{BufRead, BufReader, Write};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use kiana_json::js_object::stringify;
use serde_json::{Value, json};

const DEADLINE: Duration = Duration::from_secs(5);

#[test]
fn acp_stdio_initializes_and_opens_a_workspace() {
    let workspace = tempfile::tempdir().unwrap();
    let project = workspace.path().join(".kiana");
    std::fs::create_dir(&project).unwrap();
    // A project-scoped CA would prevent session creation if untrusted settings were applied.
    std::fs::write(
        project.join("settings.json"),
        r#"{"http":{"caFile":"nonexistent-project-ca.pem"}}"#,
    )
    .unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_kiana-host"))
        .args(["--protocol", "acp", "--offline", "--no-extensions", "--cwd"])
        .arg(workspace.path())
        .env("HOME", workspace.path())
        .env("USERPROFILE", workspace.path())
        .env("KIANA_CODING_AGENT_DIR", workspace.path().join("agent"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    let output = child.stdout.take().unwrap();
    let (tx, rx) = mpsc::channel();
    let reader = std::thread::spawn(move || {
        for line in BufReader::new(output).lines() {
            if tx.send(line).is_err() {
                break;
            }
        }
    });
    let mut request = |id, method, params| {
        let request = json!({"jsonrpc":"2.0","id":id,"method":method,"params":params});
        writeln!(input, "{}", stringify(&request)).unwrap();
        let line = rx.recv_timeout(DEADLINE).expect("ACP response").unwrap();
        let reply: Value = serde_json::from_str(&line).expect("stdout contains JSON-RPC only");
        assert_eq!(reply["id"], id, "{reply}");
        assert_eq!(reply["jsonrpc"], "2.0");
        reply
    };
    let initialized = request(1, "initialize", json!({"protocolVersion":1}));
    assert_eq!(initialized["result"]["protocolVersion"], 1, "{initialized}");
    let rejected = request(2, "session/new", json!({"cwd":".","mcpServers":[]}));
    assert!(rejected["error"].is_object(), "{rejected}");
    let opened = request(
        3,
        "session/new",
        json!({"cwd":workspace.path(),"mcpServers":[]}),
    );
    assert!(opened["result"]["sessionId"].is_string(), "{opened}");
    drop(input);

    let deadline = Instant::now() + DEADLINE;
    while child.try_wait().unwrap().is_none() {
        if Instant::now() >= deadline {
            child.kill().unwrap();
            let _ = child.wait();
            panic!("ACP did not exit after EOF");
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    let output = child.wait_with_output().unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(reader.join().is_ok());
    assert!(
        rx.try_recv().is_err(),
        "unexpected stdout after ACP responses"
    );
}
