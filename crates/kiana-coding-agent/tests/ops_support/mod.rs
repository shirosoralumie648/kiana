#![allow(dead_code)]

use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

pub struct Workspace {
    temp: tempfile::TempDir,
    pub agent: PathBuf,
    pub cwd: PathBuf,
}

impl Workspace {
    pub fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let agent = temp.path().join("agent");
        let cwd = temp.path().join("project");
        fs::create_dir(&agent).unwrap();
        fs::create_dir(&cwd).unwrap();
        Self { temp, agent, cwd }
    }

    pub fn root(&self) -> &Path {
        self.temp.path()
    }

    pub fn command(&self) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_kiana"));
        command
            .current_dir(&self.cwd)
            .env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap())
            .env("HOME", self.root())
            .env("USERPROFILE", self.root())
            .env("KIANA_CODING_AGENT_DIR", &self.agent)
            .env("KIANA_PACKAGE_DIR", fixture("package_root"))
            .env("KIANA_OFFLINE", "1")
            .env("KIANA_SANDBOX", "none")
            .env("TERM", "xterm-256color")
            .env("FORCE_COLOR", "0")
            .stdin(Stdio::null());
        if let Some(system_root) = std::env::var_os("SystemRoot") {
            command.env("SystemRoot", system_root);
        }
        command
    }

    pub fn run(&self, args: &[&str]) -> Output {
        run(self.command().args(args))
    }

    pub fn project_sessions(&self) -> PathBuf {
        PathBuf::from(
            kiana_session_core::session_manager::get_default_session_dir_path(
                &self.cwd.to_string_lossy(),
                &self.agent.to_string_lossy(),
            ),
        )
    }
}

pub fn launch(command: &mut Command) -> (Child, File, File) {
    let stdout = tempfile::tempfile().unwrap();
    let stderr = tempfile::tempfile().unwrap();
    let child = command
        .stdout(stdout.try_clone().unwrap())
        .stderr(stderr.try_clone().unwrap())
        .spawn()
        .unwrap();
    (child, stdout, stderr)
}

pub fn finish(mut child: Child, stdout: File, stderr: File) -> Output {
    let started = Instant::now();
    loop {
        if let Some(status) = child.try_wait().unwrap() {
            return Output {
                status,
                stdout: read_output(stdout),
                stderr: read_output(stderr),
            };
        }
        if started.elapsed() >= Duration::from_secs(10) {
            let _ = child.kill();
            let _ = child.wait();
            panic!("kiana exceeded the 10 second process timeout");
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn read_output(mut file: File) -> Vec<u8> {
    use std::io::{Seek, SeekFrom};
    file.seek(SeekFrom::Start(0)).unwrap();
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes).unwrap();
    bytes
}

pub fn run(command: &mut Command) -> Output {
    let (child, stdout, stderr) = launch(command);
    finish(child, stdout, stderr)
}

pub fn code(output: &Output, expected: i32) {
    assert_eq!(
        output.status.code(),
        Some(expected),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
    );
}

pub fn json_output(output: &Output) -> Value {
    serde_json::from_slice(&output.stdout).unwrap_or_else(|error| {
        panic!(
            "{error}\nstdout: {}\nstderr: {}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        )
    })
}

pub fn fixture(path: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(path)
}

pub fn session(path: &Path, id: &str, date: &str, version: u32) -> Vec<u8> {
    session_for_cwd(path, id, date, version, Path::new("/examples/demo"))
}

pub fn session_for_cwd(path: &Path, id: &str, date: &str, version: u32, cwd: &Path) -> Vec<u8> {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let entries = [
        json!({"type":"session", "id":id, "cwd":cwd, "timestamp":date, "version":version}),
        json!({"type":"message", "id":"m1", "parentId":null, "timestamp":date,
            "message":{"role":"user","content":"fixture","timestamp":1}}),
        json!({"type":"message", "id":"m2", "parentId":"m1", "timestamp":date,
            "message":{"role":"assistant","content":[],"timestamp":2,
                "api":"openai-completions","provider":"openai","model":"fixture-model",
                "stopReason":"stop","usage":{"input":2,"output":1,"cacheRead":0,"cacheWrite":0,
                    "totalTokens":3,"cost":{"input":0,"output":0,"cacheRead":0,"cacheWrite":0,"total":0}}}}),
        json!({"type":"future_entry", "id":"future", "parentId":"m1", "timestamp":date}),
    ];
    let mut bytes = Vec::new();
    for entry in &entries {
        bytes.extend(kiana_json::js_object::stringify(entry).bytes());
        bytes.push(b'\n');
    }
    fs::write(path, &bytes).unwrap();
    bytes
}

#[cfg(unix)]
pub fn install_old(root: &Path, version: &str) {
    use std::os::unix::fs::{PermissionsExt, symlink};
    let release = root.join("releases").join(version);
    fs::create_dir_all(release.join("bin")).unwrap();
    let binary = release.join("bin/kiana");
    fs::write(&binary, format!("#!/bin/sh\nprintf '%s\\n' '{version}'\n")).unwrap();
    fs::set_permissions(&binary, fs::Permissions::from_mode(0o755)).unwrap();
    if !root.join("current").exists() {
        symlink(Path::new("releases").join(version), root.join("current")).unwrap();
    }
}

pub const UPDATE_KEY_ID: &str = "kiana-test-release";
// Fixture manifests are signed with the RFC 8032 Ed25519 test 1 key.
pub const UPDATE_PUBLIC_KEY: &str =
    "d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a";

pub fn update_command(workspace: &Workspace, root: &Path, manifest: &str) -> Command {
    let mut command = workspace.command();
    command
        .env(
            "KIANA_RELEASE_UPDATE_KEYS",
            format!("{UPDATE_KEY_ID}={UPDATE_PUBLIC_KEY}"),
        )
        .args(["update", "--self", "--install-root"])
        .arg(root)
        .args(["--manifest", manifest]);
    command
}

pub fn platform_archive() -> String {
    let platform = match (std::env::consts::OS, std::env::consts::ARCH) {
        ("linux", "x86_64") => "linux-x86_64.tar.gz",
        ("macos", "x86_64") => "macos-x86_64.tar.gz",
        ("macos", "aarch64") => "macos-aarch64.tar.gz",
        ("windows", "x86_64") => "windows-x86_64.zip",
        _ => panic!("platform fixture unavailable"),
    };
    format!("kiana-v1.0.1-{platform}")
}
