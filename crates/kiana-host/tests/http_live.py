"""Exercise the real Linux host and loopback transports using the standard library."""

import contextlib
import hashlib
import http.client
import json
import os
from pathlib import Path
import re
import secrets
import select
import signal
import struct
import subprocess
import sys
import tempfile
import time
from urllib.parse import urlencode, urlsplit


class Client:
    def __init__(self, ready, token):
        self.port = urlsplit(ready["base_url"]).port
        self.token = token

    def connection(self):
        return http.client.HTTPConnection("127.0.0.1", self.port, timeout=10)

    def request(self, method, path, expected, body=None, auth=True, **headers):
        connection = self.connection()
        try:
            if auth:
                headers["Authorization"] = f"Bearer {self.token}"
            if body is not None:
                headers["Content-Type"] = "application/json"
                body = json.dumps(body)
            connection.request(method, path, body=body, headers=headers)
            response = connection.getresponse()
            raw = response.read()
            assert response.status == expected, (method, path, response.status, raw)
            return json.loads(raw) if response.headers.get_content_type() == "application/json" else raw
        finally:
            connection.close()

    def rpc(self, method, params, status=200):
        return self.request("POST", "/rpc", status, {
            "v": 1, "schema_version": 3, "id": method, "method": method, "params": params,
        })

    def ticket(self):
        return self.request("POST", "/events/ticket", 200)["ticket"]

    @contextlib.contextmanager
    def websocket(self, path):
        # Keep the upgraded reader on the socket instead of http.client's buffered response.
        connection = self.connection()
        connection.connect()
        with connection.sock as sock, sock.makefile("rb") as reader:
            headers = (
                f"GET {path} HTTP/1.1\r\nHost: 127.0.0.1:{self.port}\r\n"
                "Upgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Version: 13\r\n"
                "Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n\r\n"
            )
            sock.sendall(headers.encode())
            status = reader.readline()
            assert b" 101 " in status, status
            response_headers = []
            while (line := reader.readline()) not in (b"\r\n", b""):
                response_headers.append(line.lower())
            assert b"sec-websocket-accept: s3pplmbitxaq9kygzzhzrbk+xoo=\r\n" in response_headers
            yield sock, reader


def receive(reader):
    header = reader.read(2)
    assert len(header) == 2, "WebSocket closed before expected message"
    opcode, length = header
    assert opcode & 0x80 and length < 128, header
    if length == 126:
        length = struct.unpack("!H", reader.read(2))[0]
    elif length == 127:
        length = struct.unpack("!Q", reader.read(8))[0]
    return opcode & 15, reader.read(length)


def send(sock, value):
    payload = json.dumps(value).encode()
    assert len(payload) < 126
    mask = os.urandom(4)
    masked = bytes(byte ^ mask[index % 4] for index, byte in enumerate(payload))
    sock.sendall(bytes([0x81, 0x80 | len(payload)]) + mask + masked)


def check_control(client, space):
    assert client.request("GET", "/healthz", 200, auth=False) == b"ok"
    client.request("GET", "/api/v1/spaces", 401, auth=False)
    client.request("GET", "/api/v1/spaces", 403, Host="example.com")
    client.request("GET", "/events/latest?token=ignored", 401)
    client.request("GET", "/api/v1/spaces", 403, Origin="https://example.com")
    for origin in ["tauri://localhost", "http://tauri.localhost", "https://tauri.localhost"]:
        client.request("GET", "/api/v1/spaces", 200, Origin=origin)
    client.request("OPTIONS", f"{space}/file", 204, auth=False, Origin="http://localhost:5173", **{
        "Access-Control-Request-Method": "PUT", "Access-Control-Request-Headers": "authorization,content-type",
    })
    client.request("POST", "/rpc", 403, {"method": "hello"}, auth=False)
    hello = client.rpc("hello", {
        "protocol": {"min": 1, "max": 1}, "protocol_schema": {"min": 3, "max": 3},
        "client": {"purpose": "daemon-rpc"},
    })
    assert hello["result"]["protocol"] == 1, hello
    snapshot = client.rpc("foreground.snapshot", {})["result"]
    session = snapshot["session_id"]
    params = {"session_id": session, "text": "Review this range before editing", "anchors": [
        {"kind": "file_range", "path": "hello.txt", "start_line": 1, "end_line": 1},
        {"kind": "decision", "decision_id": "decision-reference"},
    ]}
    result = client.rpc("steer", params)["result"]
    assert result["queued"] and result["anchors"] == params["anchors"], result
    params["anchors"][0]["path"] = "../outside.txt"
    denied = client.rpc("steer", params, 403)
    assert denied["error"]["code"] == "E_PATH_OUTSIDE_WORKSPACE"
    print("PASS health, bearer and Origin checks, CORS, v3 handshake and anchored steer")


def check_workspace(client, root, suite_root):
    route = "/api/v1/spaces"
    found = client.request("GET", route, 200)
    assert len(found) == 1 and found[0]["root_path"] == str(root) and found[0]["trusted"], found
    opened = client.request("POST", route + "/open", 200, {"path": str(root)})
    assert opened == found[0]
    space = f"{route}/{opened['space_id']}"
    file = space + "/file?path=hello.txt"
    first = client.request("GET", file, 200)
    assert first["content"] == "original\n" and first["language_id"] == "plaintext", first
    assert first["etag"].removeprefix("sha256:") == hashlib.sha256(b"original\n").hexdigest(), first
    (root / "large.txt").write_bytes(b"x" * (1024 * 1024 + 512))
    preview = client.request("GET", space + "/file?path=large.txt", 200)
    assert preview["truncated"] and preview["size_bytes"] > len(preview["content"])
    for path in ["../outside.txt", str(suite_root / "outside.txt"), "escape"]:
        denied = client.request("GET", space + "/file?" + urlencode({"path": path}), 403)
        assert denied["code"] == "E_PATH_OUTSIDE_WORKSPACE", denied
    (root / "hello.txt").write_text("external\n")
    conflict = client.request("PUT", space + "/file", 409, {
        "path": "hello.txt", "content": "updated\n", "expected_etag": first["etag"],
    })
    assert conflict["code"] == "E_ETAG_CONFLICT" and conflict["disk_content"] == "external\n", conflict
    with client.websocket(f"/events?ticket={client.ticket()}&from_seq=0") as (_, reader):
        saved = client.request("PUT", space + "/file", 200, {
            "path": "hello.txt", "content": "updated\n", "expected_etag": conflict["disk_etag"],
        })
        assert saved["etag"] != conflict["disk_etag"] and (root / "hello.txt").read_text() == "updated\n"
        while True:
            opcode, frame = receive(reader)
            event = json.loads(frame)
            if event["type"] == "workspace.fs_changed":
                assert opcode == 1 and event["space_id"] == opened["space_id"] and "data" not in event, event
                break
    for payload in [
        {"op": "mkdir", "path": "nested"}, {"op": "create", "path": "nested/empty"},
        {"op": "rename", "path": "nested/empty", "to_path": "nested/new"},
    ]:
        assert client.request("POST", space + "/file-ops", 200, payload)["ok"]
    tree = client.request("GET", space + "/tree?depth=2", 200)
    assert "nested/new" in json.dumps(tree), tree
    assert client.request("POST", space + "/file-ops", 200, {"op": "delete", "path": "nested/new"})["ok"]
    (root / "nested" / "populated").write_text("traversal must remain within this temporary Space\n")
    assert client.request("POST", space + "/file-ops", 200, {"op": "delete", "path": "nested"})["ok"]
    assert not (root / "nested").exists()
    return space


def check_streams_and_git(client, root):
    repo = client.request("POST", "/api/v1/spaces/open", 200, {"path": str(root)})
    assert repo["git_branch"] == "fixture" and not repo["trusted"], repo
    repo_space = f"/api/v1/spaces/{repo['space_id']}"
    denied_terminal = client.request("POST", repo_space + "/terminals", 403, {"kind": "shell", "cols": 80, "rows": 24})
    assert denied_terminal["code"] == "E_WORKSPACE_UNTRUSTED", denied_terminal
    trusted = client.request("POST", repo_space + "/trust", 200, {"trusted": True})
    assert trusted["space_id"] == repo["space_id"] and trusted["trusted"] is True, trusted
    pinned = client.request("POST", repo_space + "/context/pin", 200, {"path": "sample.txt", "pinned": True})
    assert pinned["pinned"] is True, pinned
    base = f"{repo_space}/git"
    status = client.request("GET", base + "/status", 200)
    assert any(file["path"] == "sample.txt" for group in status["changelists"] for file in group["files"]), status
    for grouping in ["logical", "tree"]:
        diff = client.request("GET", base + f"/diff?scope=worktree&group={grouping}", 200)
        files = [file for group in diff["groups"] for file in group["files"]]
        assert len(files) == 1 and files[0]["path"] == "sample.txt" and files[0]["hunks"], diff
    assert any(e["type"] == "workspace.fs_changed" for e in client.request("GET", "/events/latest", 200)["events"])
    ticket = client.ticket()
    with contextlib.closing(client.connection()) as connection:
        connection.request("GET", f"/events?ticket={ticket}&from_seq=0")
        response = connection.getresponse()
        assert response.status == 200 and response.headers.get_content_type() == "text/event-stream"
        for _ in range(40):
            if b"event: workspace.fs_changed" in response.readline():
                assert json.loads(response.readline().removeprefix(b"data: "))["seq"] > 0
                break
        else:
            raise AssertionError("SSE did not replay the filesystem event")
    client.request("GET", f"/events?ticket={ticket}", 401, auth=False)
    with client.websocket(f"/events?ticket={client.ticket()}&from_seq=999999") as (_, reader):
        assert json.loads(receive(reader)[1])["type"] == "server.connected"
        overflow = json.loads(receive(reader)[1])
        assert overflow["type"] == "overflow" and overflow["data"]["resnapshot_required"], overflow
    print("PASS Space metadata, Git status/diff, atomic save, ETag conflict, file ops, path isolation, WS and SSE replay")


def check_pty(client, space, root, host_pid):
    path = space + "/terminals"
    denied = client.request("POST", path, 403, {"kind": "shell", "cwd": "..", "cols": 80, "rows": 24})
    assert denied["code"] == "E_PATH_OUTSIDE_WORKSPACE"
    terminal = client.request("POST", path, 201, {"kind": "shell", "cols": 80, "rows": 24})
    socket_path = f"{path}/{terminal['terminal_id']}"
    with client.websocket(f"{socket_path}?ticket={client.ticket()}") as (sock, reader):
        send(sock, {"type": "resize", "cols": 99, "rows": 33})
        send(sock, {"type": "input", "data": f"test ! -d /proc/{host_pid} && echo pty-isolated\n"})
        send(sock, {"type": "input", "data": "stty size; printenv KIANA_HOST_TOKEN TEST_PROVIDER_KEY; exit 7\n"})
        output = bytearray()
        while True:
            opcode, payload = receive(reader)
            if opcode == 2:
                output.extend(payload)
            elif opcode == 1:
                assert json.loads(payload) == {"type": "exit", "code": 7}, payload
                break
        assert b"33 99" in output and client.token.encode() not in output and b"hidden-provider-value" not in output, output
        plain_output = re.sub(rb"\x1b\[[0-?]*[ -/]*[@-~]", b"", output)
        assert b"pty-isolated" in plain_output.splitlines(), output
    assert not (root / ".git").exists() and not (root / ".kiana").exists()
    print("PASS PTY ticket, cwd confinement, input/output, resize, secret filtering and exit status")


def main(binary):
    with tempfile.TemporaryDirectory() as directory:
        temp = Path(directory).resolve()
        root, agent = temp / "workspace", temp / "agent"
        root.mkdir()
        agent.mkdir()
        (agent / "trust.json").write_text(json.dumps({str(root): True}))
        (root / "hello.txt").write_text("original\n")
        (temp / "outside.txt").write_text("private\n")
        (root / "escape").symlink_to(temp / "outside.txt")
        repo = temp / "repository"
        (repo / ".git" / "objects").mkdir(parents=True)
        (repo / ".git" / "refs" / "heads").mkdir(parents=True)
        (repo / ".git" / "HEAD").write_text("ref: refs/heads/fixture\n")
        (repo / ".git" / "config").write_text("[core]\n\trepositoryformatversion = 0\n\tbare = false\n")
        (repo / "sample.txt").write_text("one\ntwo\n")
        token = secrets.token_hex(32)
        env = {**os.environ, "HOME": str(temp), "USERPROFILE": str(temp),
               "KIANA_HOST_TOKEN": token, "KIANA_CODING_AGENT_DIR": str(agent),
               "TEST_PROVIDER_KEY": "hidden-provider-value"}
        argv = [binary, "--protocol", "http", "--token-env", "KIANA_HOST_TOKEN", "--print-ready-json"]
        for address in ["0.0.0.0:0", "[::]:0"]:
            rejected = subprocess.run([*argv, "--listen", address], env=env, capture_output=True, timeout=10)
            assert rejected.returncode and not rejected.stdout and b"loopback" in rejected.stderr, rejected
        with tempfile.TemporaryFile() as diagnostics, subprocess.Popen(
            [*argv, "--listen", "127.0.0.1:0", "--cwd", str(root), "--offline", "--no-extensions"],
            env=env, stdout=subprocess.PIPE, stderr=diagnostics,
        ) as process:
            try:
                assert select.select([process.stdout], [], [], 30)[0], "host readiness timeout"
                line = process.stdout.readline()
                ready = json.loads(line)
                port = urlsplit(ready["base_url"]).port
                expected = {"ok": True, "protocol": "kiana-local-http-v1", "base_url": f"http://127.0.0.1:{port}",
                            "ws_url": f"ws://127.0.0.1:{port}", "pid": process.pid, "protocol_schema": 3,
                            "capabilities": ["rpc_v3", "workspace_fs", "lsp_bridge", "git_ops",
                                             "pty_terminal", "models", "fleet", "workflows", "charters"]}
                assert line == (json.dumps(expected, separators=(",", ":")) + "\n").encode(), line
                print("PASS exact real-process handshake and non-loopback bind rejection")
                client = Client(ready, token)
                pairing = None
                deadline = time.monotonic() + 5
                while pairing is None and time.monotonic() < deadline:
                    log_head = os.pread(diagnostics.fileno(), 65536, 0)
                    pairing = re.search(rb"Daemon pairing code \(valid for 60 seconds\): ([a-f0-9]+)", log_head)
                    if pairing is None:
                        time.sleep(0.01)
                assert pairing, "daemon did not offer a pairing code"
                credential = {"code": pairing[1].decode()}
                assert client.request("POST", "/pair", 200, credential, auth=False,
                                      Origin=ready["base_url"])["result"]["client_id"]
                client.request("POST", "/pair", 403, credential, auth=False, Origin=ready["base_url"])
                print("PASS local pairing and single-use code")
                space = check_workspace(client, root, temp)
                check_control(client, space)
                check_streams_and_git(client, repo)
                check_pty(client, space, root, process.pid)
            finally:
                if process.poll() is None:
                    process.send_signal(signal.SIGTERM)
                    try:
                        process.wait(timeout=10)
                    except subprocess.TimeoutExpired:
                        process.kill()
                        process.wait()
                        raise
                diagnostics.seek(0)
                assert token.encode() not in diagnostics.read()
                assert process.stdout.read() == b""


if __name__ == "__main__":
    main(sys.argv[1])
