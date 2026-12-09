#![cfg(target_os = "macos")]

use std::fs;
use std::net::TcpListener;
use std::path::Path;
use std::process::{self, Command, Output};

use kiana_sandbox::{SandboxManager, SandboxPolicy, SandboxType, SpawnOptions, StdioMode};
use tempfile::TempDir;

fn workspace() -> TempDir {
    tempfile::tempdir().expect("create test workspace")
}

fn seatbelt(workspace: &Path, network: bool) -> SandboxManager {
    let workspace = workspace.canonicalize().expect("resolve test workspace");
    let policy = SandboxPolicy::workspace_write(&workspace).with_network_access(network);
    SandboxManager::with_type(SandboxType::MacosSeatbelt, policy, workspace)
        .expect("select the system sandbox-exec")
}

async fn bash(manager: &SandboxManager, flags: &str, script: &str, params: &[&str]) -> Output {
    let options = SpawnOptions {
        cwd: Some(manager.cwd().to_path_buf()),
        stdin: StdioMode::Ignore,
        env: Some(vec![
            ("HOME".into(), manager.cwd().as_os_str().to_owned()),
            ("LC_ALL".into(), "C".into()),
            ("PATH".into(), "/usr/bin:/bin:/usr/sbin:/sbin".into()),
        ]),
        ..Default::default()
    };
    let args = [flags, script, "bash"]
        .into_iter()
        .chain(params.iter().copied())
        .map(str::to_owned)
        .collect::<Vec<_>>();
    manager
        .spawn("/bin/bash", &args, &options)
        .expect("launch Bash through sandbox-exec")
        .wait_with_output()
        .await
        .expect("wait for sandboxed Bash")
}

fn assert_success(output: &Output) {
    assert!(output.status.success(), "{output:?}");
}

async fn assert_denied(manager: &SandboxManager, script: &str, params: &[&str]) {
    // The marker confirms Bash ran even if sandbox-exec and Bash share exit code 1.
    let output = bash(manager, "-c", &format!("echo ok\n{script}"), params).await;
    assert_eq!(output.stdout, b"ok\n", "{script}: {output:?}");
    assert_eq!(output.status.code(), Some(1), "{script}: {output:?}");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("Operation not permitted") || stderr.contains("Permission denied"),
        "{script}: {stderr}"
    );
}

#[tokio::test]
async fn smoke_echo_runs() {
    let workspace = workspace();
    let manager = seatbelt(workspace.path(), false);
    let output = bash(&manager, "-lc", "echo ok", &[]).await;
    assert_success(&output);
    assert_eq!(output.stdout, b"ok\n");
}

#[tokio::test]
async fn can_read_system_files() {
    let workspace = workspace();
    let manager = seatbelt(workspace.path(), false);
    let output = bash(&manager, "-c", "/bin/cat /etc/hosts", &[]).await;
    assert_success(&output);
    assert_eq!(output.stdout, fs::read("/etc/hosts").expect("read hosts"));
}

#[tokio::test]
async fn cannot_write_outside_workspace() {
    // Use user-owned files to distinguish policy denial from host permissions.
    let home = fs::canonicalize(std::env::var_os("HOME").expect("HOME is set"))
        .expect("resolve home directory");
    assert!(!home.starts_with("/private/tmp") && !home.starts_with("/private/var/tmp"));
    let fixture = tempfile::tempdir_in(home).expect("create filesystem test fixture");
    let workspace = fixture.path().join("workspace");
    fs::create_dir(&workspace).expect("create test workspace");
    let outside = fixture.path().join("outside");
    fs::write(&outside, "original").expect("seed writable file outside workspace");
    let scratch = tempfile::tempdir_in("/private/tmp").expect("create shared scratch fixture");
    let scratch_file = scratch.path().join("x");
    fs::write(&scratch_file, "original").expect("seed host scratch file");
    let manager = seatbelt(&workspace, false);

    let output = bash(
        &manager,
        "-c",
        r#"printf scratch > "$TMPDIR/x" && printf workspace > inside && echo "$TMPDIR/x""#,
        &[],
    )
    .await;
    assert_success(&output);
    let private_file = std::str::from_utf8(&output.stdout).unwrap().trim_end();
    assert_eq!(
        fs::read(private_file).expect("read private scratch file"),
        b"scratch"
    );
    assert_eq!(
        fs::read(workspace.join("inside")).expect("read workspace file"),
        b"workspace"
    );

    assert_denied(
        &manager,
        r#"printf changed > "$1""#,
        &[outside.to_str().expect("UTF-8 outside path")],
    )
    .await;
    assert_eq!(fs::read(outside).expect("read outside file"), b"original");
    let scratch_file = scratch_file.to_str().unwrap();
    assert_denied(&manager, r#"/bin/cat "$1""#, &[scratch_file]).await;
    assert_denied(&manager, r#"printf changed > "$1""#, &[scratch_file]).await;
    assert_eq!(
        fs::read(scratch_file).expect("read host scratch file"),
        b"original"
    );

    let second = seatbelt(&workspace, false);
    assert_denied(&second, r#"/bin/cat "$1""#, &[private_file]).await;
}

#[tokio::test]
async fn protected_subpaths_denied() {
    let workspace = workspace();
    let manager = seatbelt(workspace.path(), false);
    for (dir, file) in [(".git", ".git/config"), (".kiana", ".kiana/state")] {
        fs::create_dir(workspace.path().join(dir)).expect("create protected directory");
        let path = workspace.path().join(file);
        fs::write(&path, "original").expect("seed protected file");

        assert_denied(&manager, r#"printf changed > "$1""#, &[file]).await;
        assert_eq!(fs::read(path).expect("read protected file"), b"original");
    }
}

#[tokio::test]
async fn network_gated() {
    let workspace = workspace();
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback listener");
    listener.set_nonblocking(true).expect("make accept bounded");
    let port = listener.local_addr().expect("loopback address").port();
    let port = port.to_string();
    let connect = r#"exec 3<>"/dev/tcp/127.0.0.1/$1""#;

    let blocked = seatbelt(workspace.path(), false);
    assert_denied(&blocked, connect, &[&port]).await;

    let allowed = seatbelt(workspace.path(), true);
    assert_success(&bash(&allowed, "-c", connect, &[&port]).await);
    listener.accept().expect("accept the sandboxed connection");
}

#[tokio::test]
async fn signals_limited() {
    let workspace = workspace();
    let manager = seatbelt(workspace.path(), false);
    let parent = process::id().to_string();
    let probe_parent = r#"kill -0 "$1""#;
    let control = Command::new("/bin/bash")
        .args(["-c", probe_parent, "bash", &parent])
        .output()
        .expect("run unsandboxed signal probe");
    assert_success(&control);

    assert_success(&bash(&manager, "-c", "kill -0 $$", &[]).await);
    assert_denied(&manager, probe_parent, &[&parent]).await;
}
