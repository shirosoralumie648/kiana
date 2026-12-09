#![cfg(unix)]

use serde_json::{Value, json};
use std::{
    fs,
    io::{BufRead, BufReader, Read, Write},
    net::{SocketAddr, TcpStream},
    os::unix::process::ExitStatusExt,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::mpsc,
    thread,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

const TOKEN: &str = "rel-s3-rust-local-fixture-token";
const TIMEOUT: Duration = Duration::from_secs(5);

struct Workspace {
    root: PathBuf,
    project: PathBuf,
    agent: PathBuf,
}

impl Workspace {
    fn new() -> Self {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root =
            std::env::temp_dir().join(format!("kiana-rel-s3-rust-{}-{unique}", std::process::id()));
        let project = root.join("workspace");
        let agent = root.join("agent");
        fs::create_dir(&root).unwrap();
        let fixture = Self {
            root,
            project,
            agent,
        };
        fs::create_dir(&fixture.project).unwrap();
        fs::create_dir(&fixture.agent).unwrap();
        fs::write(
            fixture.agent.join("trust.json"),
            json!({ (fixture.project.to_str().unwrap()): true }).to_string(),
        )
        .unwrap();
        fixture
    }
}

impl Drop for Workspace {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

struct HttpHost {
    child: Child,
    address: SocketAddr,
}

impl HttpHost {
    fn start(bin: &Path, fixture: &Workspace, port: u16) -> Self {
        let child = Command::new(bin)
            .env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap_or_default())
            .env("TERM", "xterm-256color")
            .env("COLORTERM", "truecolor")
            .args([
                "--protocol",
                "http",
                "--listen",
                &format!("127.0.0.1:{port}"),
                "--print-ready-json",
                "--offline",
                "--no-extensions",
                "--cwd",
            ])
            .arg(&fixture.project)
            .env("KIANA_HOST_TOKEN", TOKEN)
            .env("KIANA_CODING_AGENT_DIR", &fixture.agent)
            .env("KIANA_CONTINUITY_DIR", fixture.root.join("continuity"))
            .env("HOME", &fixture.root)
            .env("XDG_CONFIG_HOME", &fixture.root)
            .env("XDG_CACHE_HOME", &fixture.root)
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let mut host = Self {
            child,
            address: "127.0.0.1:0".parse().unwrap(),
        };
        let stdout = host.child.stdout.take().unwrap();
        let (send, receive) = mpsc::channel();
        thread::spawn(move || {
            let mut ready = String::new();
            let result = BufReader::new(stdout).read_line(&mut ready).map(|_| ready);
            let _ = send.send(result);
        });
        let line = receive
            .recv_timeout(Duration::from_secs(20))
            .expect("timed out waiting for HTTP readiness")
            .unwrap();
        let ready: Value = serde_json::from_str(&line).expect("HTTP readiness frame");
        assert_eq!(ready["ok"], true);
        assert_eq!(ready["pid"], host.child.id());
        assert_eq!(ready["protocol"], "kiana-local-http-v1");
        host.address = ready["base_url"]
            .as_str()
            .unwrap()
            .strip_prefix("http://")
            .unwrap()
            .parse()
            .unwrap();
        assert!(host.address.ip().is_loopback());
        if port != 0 {
            assert_eq!(host.address.port(), port);
        }
        host
    }

    fn kill(&mut self) {
        self.child.kill().unwrap();
        assert_eq!(self.child.wait().unwrap().signal(), Some(9));
    }

    fn request(
        &self,
        method: &str,
        route: &str,
        body: &str,
        headers: &str,
    ) -> (String, BufReader<TcpStream>) {
        let mut wire = TcpStream::connect_timeout(&self.address, TIMEOUT).unwrap();
        wire.set_read_timeout(Some(TIMEOUT)).unwrap();
        wire.set_write_timeout(Some(TIMEOUT)).unwrap();
        write!(wire, "{method} {route} HTTP/1.1\r\nHost: {}\r\nAuthorization: Bearer {TOKEN}\r\nConnection: close\r\nContent-Type: application/json\r\nContent-Length: {}\r\n{headers}\r\n{body}", self.address, body.len()).unwrap();
        let mut response = BufReader::new(wire);
        let mut status = String::new();
        response.read_line(&mut status).unwrap();
        let mut line = String::new();
        loop {
            line.clear();
            assert!(
                response.read_line(&mut line).unwrap() > 0,
                "incomplete HTTP headers"
            );
            if line == "\r\n" {
                return (status, response);
            }
        }
    }

    fn json(&self, method: &str, route: &str, payload: Option<Value>) -> Value {
        let body = payload.map_or_else(String::new, |value| value.to_string());
        let (status, mut response) = self.request(method, route, &body, "");
        let mut content = String::new();
        response.read_to_string(&mut content).unwrap();
        assert!(
            status.starts_with("HTTP/1.1 200 "),
            "{method} {route}: {status} {content}"
        );
        serde_json::from_str(&content).expect("HTTP JSON response")
    }

    fn events(&self, last_seq: u64) -> BufReader<TcpStream> {
        let headers = format!("Accept: text/event-stream\r\nLast-Event-ID: {last_seq}\r\n");
        let (status, body) = self.request("GET", "/events", "", &headers);
        assert!(
            status.starts_with("HTTP/1.1 200 "),
            "event stream: {status}"
        );
        body
    }
}

impl Drop for HttpHost {
    fn drop(&mut self) {
        if self.child.try_wait().ok().flatten().is_none() {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}

fn next_event(stream: &mut impl BufRead) -> Option<Value> {
    let mut line = String::new();
    loop {
        line.clear();
        match stream.read_line(&mut line) {
            Ok(0) => return None,
            Ok(_) => {
                if let Some(data) = line.strip_prefix("data: ") {
                    return Some(serde_json::from_str(data).expect("event data"));
                }
            }
            Err(error)
                if matches!(
                    error.kind(),
                    std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock
                ) =>
            {
                return None;
            }
            Err(error) => panic!("could not read SSE data: {error}"),
        }
    }
}

fn locate_kiana_host() -> PathBuf {
    if let Some(explicit) = std::env::var_os("KIANA_HOST_BIN") {
        let path = PathBuf::from(explicit);
        if path.is_file() {
            return path;
        }
    }
    let ext = if cfg!(windows) { ".exe" } else { "" };
    let bin_name = format!("kiana-host{ext}");
    if let Some(target_dir) = std::env::var_os("CARGO_TARGET_DIR") {
        let candidate = PathBuf::from(target_dir).join("debug").join(&bin_name);
        if candidate.is_file() {
            return candidate;
        }
    }
    let repo_root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .expect("workspace root");
    repo_root.join("target").join("debug").join(&bin_name)
}

#[test]
fn http_sidecar_resumes_missing_event_from_last_seq_after_sigkill() {
    let bin = locate_kiana_host();
    assert!(
        bin.is_file(),
        "build the real kiana-host first: {}",
        bin.display()
    );
    let fixture = Workspace::new();
    let mut host = HttpHost::start(&bin, &fixture, 0);
    let spaces = host.json("GET", "/api/v1/spaces", None);
    let space = spaces[0]["space_id"].as_str().expect("startup Space");
    let file_ops = format!("/api/v1/spaces/{space}/file-ops");
    host.json(
        "POST",
        &file_ops,
        Some(json!({ "op": "mkdir", "path": "last-delivered" })),
    );
    let delivered = host.json("GET", "/events/latest", None);
    let last_seq = delivered["since"]
        .as_u64()
        .filter(|seq| *seq > 0)
        .expect("nonzero delivered cursor");
    host.json(
        "POST",
        &file_ops,
        Some(json!({ "op": "mkdir", "path": "missed-before-sigkill" })),
    );
    let mut control = host.events(last_seq);
    assert_eq!(
        next_event(&mut control).unwrap()["type"],
        "server.connected"
    );
    let missed = next_event(&mut control).expect("same-process replay of the missed mutation");
    assert_eq!(missed["type"], "workspace.fs_changed");
    assert_eq!(missed["path"], "missed-before-sigkill");
    assert_eq!(missed["seq"], last_seq + 1);
    drop(control);

    let port = host.address.port();
    host.kill();
    assert!(TcpStream::connect_timeout(&host.address, TIMEOUT).is_err());
    let restarted = HttpHost::start(&bin, &fixture, port);
    assert!(fixture.project.join("missed-before-sigkill").is_dir());
    assert_eq!(
        restarted.json("GET", "/api/v1/spaces", None)[0]["space_id"],
        space
    );
    let mut replay = restarted.events(last_seq);
    let connected = next_event(&mut replay).expect("reopened event stream");
    assert_eq!(connected["type"], "server.connected");
    let recovered = next_event(&mut replay);
    assert_eq!(
        recovered,
        Some(missed),
        "a real write survived SIGKILL but its event must also replay after last_seq={last_seq}; restarted connection: {connected}"
    );
}
