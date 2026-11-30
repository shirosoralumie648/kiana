"""Drive WP21 binaries over real pipes with deadlines and JSONL validation."""

import concurrent.futures
import hashlib
from http.client import HTTPConnection
import json
import os
from pathlib import Path
import secrets
import select
import signal
import subprocess
import sys
import threading
import time
import uuid
from urllib.parse import urlsplit


WORK = Path(sys.argv[2])
HOST = os.environ["KIANA_HOST_BIN"]
KIANA = os.environ["KIANA_BIN"]
TOKEN = secrets.token_hex(32)
LIMIT = 5
AGENT = WORK / "agent"
ENV = {
    **os.environ,
    "HOME": str(WORK),
    "KIANA_CODING_AGENT_DIR": str(AGENT),
    "KIANA_HOST_TOKEN": TOKEN,
    "KIANA_OFFLINE": "1",
}


def request(request_id, method, params=None):
    return {"v": 1, "id": request_id, "method": method, "params": params or {}}


def hello_params(purpose="test", schema=1, token=TOKEN):
    return {
        "protocol": {"min": 1, "max": 1},
        "protocol_schema": {"min": schema, "max": schema},
        "client": {"purpose": purpose},
        "token": token,
    }


def check_result(frame):
    assert frame.get("v") == 1 and "result" in frame, frame
    return frame["result"]


class Host:
    def __init__(self, session):
        self.child = subprocess.Popen(
            [HOST, "--session", str(session)],
            cwd=WORK,
            env=ENV,
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
        )
        self.buffer = b""
        self.events = []

    def __enter__(self):
        return self

    def __exit__(self, *_):
        if self.child.poll() is None:
            self.child.kill()
        self.child.wait(timeout=LIMIT)
        for stream in (self.child.stdin, self.child.stdout, self.child.stderr):
            stream.close()

    def send(self, message):
        self.child.stdin.write((json.dumps(message) + "\n").encode())
        self.child.stdin.flush()

    def frame(self, deadline):
        while b"\n" not in self.buffer:
            remaining = max(0, deadline - time.monotonic())
            assert select.select([self.child.stdout], [], [], remaining)[0], "stdout timed out"
            block = os.read(self.child.stdout.fileno(), 65536)
            if not block:
                assert not self.buffer, "truncated final frame"
                return None
            self.buffer += block
        line, self.buffer = self.buffer.split(b"\n", 1)
        value = json.loads(line)
        assert isinstance(value, dict), value
        return value

    def response(self, request_id, deadline=None):
        deadline = deadline if deadline is not None else time.monotonic() + LIMIT
        while time.monotonic() < deadline:
            value = self.frame(deadline)
            assert value is not None, f"stdout closed while awaiting {request_id}"
            if value.get("id") == request_id:
                return value
            self.events.append(value)
        raise AssertionError(f"request {request_id} received no response")

    def hello(self, schema=1, deadline=None):
        self.send(request("hello", "hello", hello_params(schema=schema)))
        result = check_result(self.response("hello", deadline))
        assert result["protocol"] == 1, result
        return result

    def stop(self):
        deadline = time.monotonic() + LIMIT
        self.send(request("stop", "shutdown"))
        assert check_result(self.response("stop", deadline)) == {"accepted": True}
        self.wait(0, deadline)
        while (event := self.frame(deadline)) is not None:
            self.events.append(event)

    def wait(self, code, deadline):
        actual = self.child.wait(timeout=max(0, deadline - time.monotonic()))
        assert actual == code, (actual, code, self.child.stderr.read().decode(errors="replace"))


def shutdown():
    for iteration in range(3):
        for mode, code in (("eof", 0), ("shutdown", 0), ("term", 143), ("int", 130)):
            with Host(WORK / f"{mode}-{iteration}.jsonl") as host:
                if mode != "shutdown":
                    host.hello()
                deadline = time.monotonic() + LIMIT
                if mode == "eof":
                    host.child.stdin.close()
                elif mode == "shutdown":
                    host.stop()
                    continue
                else:
                    host.child.send_signal(signal.SIGTERM if mode == "term" else signal.SIGINT)
                host.wait(code, deadline)
                assert host.frame(deadline) is None
    print("12 clean exits (EOF, shutdown, SIGTERM and SIGINT × 3)")


def second_writer():
    session = WORK / "second-writer.jsonl"
    with Host(session) as primary:
        primary.hello()
        before = session.read_bytes()
        assert before
        with Host(session) as contender:
            contender.wait(4, time.monotonic() + LIMIT)
            assert b"E_SESSION_BUSY" in contender.child.stderr.read()
            assert contender.child.stdout.read() == b""
            assert session.read_bytes() == before
        primary.stop()
    with Host(session) as successor:
        successor.hello()
        assert session.read_bytes() == before
        successor.stop()
    print("writer contention rejected with zero stdout or session changes; lease reacquired")


def session_view(host, v3, deadline):
    if v3:
        host.send(request("snapshot", "foreground.snapshot"))
        view = check_result(host.response("snapshot", deadline))
        return view["session_id"], view["inbox_counts"]["approval"]
    host.send({"type": "get_state", "id": "state"})
    value = host.response("state", deadline)
    assert value["success"], value
    host.send({"type": "work.approvals", "id": "approvals"})
    approvals = host.response("approvals", deadline)
    assert approvals["success"], approvals
    return value["data"]["sessionId"], approvals["data"]


def disconnect_recovery():
    session = WORK / "recover.jsonl"
    with Host(session) as host:
        hello = host.hello(schema=3)
        v3 = hello["schema_version"] == 3
        before = session_view(host, v3, time.monotonic() + LIMIT)
        saved = session.read_bytes()
        disconnected = time.monotonic()
        host.child.kill()
        while host.frame(disconnected + 1) is not None:
            pass
        host.wait(-signal.SIGKILL, disconnected + 1)
        assert time.monotonic() - disconnected <= 1
    reconnect_at = time.monotonic()
    for backoff in (0.25, 0.5, 1):
        time.sleep(backoff)
        with Host(session) as host:
            deadline = reconnect_at + LIMIT
            try:
                hello = host.hello(schema=3, deadline=deadline)
            except (AssertionError, BrokenPipeError) as error:
                last_error = error
                continue
            assert (hello["schema_version"] == 3) == v3, hello
            assert session_view(host, v3, deadline) == before
            assert session.read_bytes() == saved
            assert time.monotonic() < deadline
            host.stop()
            assert not any(event.get("type") == "approval.requested" for event in host.events)
            break
    else:
        raise AssertionError("host stayed offline after three reconnect attempts") from last_error
    mode = "v3 foreground snapshot" if v3 else "legacy session state and approval query"
    print(f"SIGKILL detected within 1s; reconnected within 5s using {mode}")


def migration():
    session = WORK / "migration.jsonl"
    session_id = str(uuid.uuid4())
    header = {"type": "session", "version": 3, "id": session_id, "cwd": str(WORK)}
    session.write_text(json.dumps(header) + "\n", encoding="utf-8")
    legacy = AGENT / "host-events" / f"{session_id}.jsonl"
    legacy.parent.mkdir(parents=True, exist_ok=True)
    legacy.write_text(
        '{"v":1,"seq":1,"type":"entry_appended","payload":{"text":"old history"}}\n',
        encoding="utf-8",
    )
    digest = hashlib.sha256(legacy.read_bytes()).hexdigest()

    def cli(*args):
        result = subprocess.run(
            [KIANA, "protocol", "migrate", *args],
            cwd=WORK,
            env=ENV,
            stdin=subprocess.DEVNULL,
            capture_output=True,
            timeout=LIMIT,
        )
        assert result.returncode == 0, result.stderr.decode(errors="replace")

    def startup():
        with Host(session) as host:
            host.hello(schema=3)
            host.stop()

    startup()
    migrated = AGENT / "host-events-v3" / legacy.name
    marker = AGENT / "migration-v3.json"
    assert migrated.is_file() and marker.is_file(), "protocol migration did not produce output"
    assert hashlib.sha256(legacy.read_bytes()).hexdigest() == digest
    records = [json.loads(line) for line in migrated.read_bytes().splitlines()]
    assert [record["seq"] for record in records] == list(range(2, 2 + len(records))) and records
    assert any(item["sha256"] == digest for item in json.loads(marker.read_bytes())["inputs"])
    migrated_bytes, marker_bytes = migrated.read_bytes(), marker.read_bytes()
    startup()
    assert (migrated.read_bytes(), marker.read_bytes()) == (migrated_bytes, marker_bytes)
    cli("--rollback", "--dry-run")
    assert (migrated.read_bytes(), marker.read_bytes()) == (migrated_bytes, marker_bytes)
    cli("--rollback")
    assert not migrated.parent.exists() and not marker.exists()
    assert hashlib.sha256(legacy.read_bytes()).hexdigest() == digest
    print("protocol migration and rollback preserved legacy SHA-256")


def dual_client():
    fixture_path = os.environ.get("KIANA_DUAL_CLIENT_FIXTURE")
    if fixture_path:
        return run_dual_client(json.loads(Path(fixture_path).read_bytes()))

    path = WORK / "dual-client.json"
    with subprocess.Popen([HOST, "--dual-client-fixture", str(path)], cwd=WORK,
                          env=ENV, stdin=subprocess.PIPE) as server:
        try:
            deadline = time.monotonic() + 240
            while True:
                try:
                    fixture = json.loads(path.read_bytes())
                    break
                except (FileNotFoundError, json.JSONDecodeError):
                    assert server.poll() is None, f"fixture server exited with {server.returncode}"
                    assert time.monotonic() < deadline, "fixture server startup timed out"
                    time.sleep(0.02)
            run_dual_client(fixture)
        finally:
            server.stdin.close()
            try:
                server.wait(timeout=LIMIT)
            except subprocess.TimeoutExpired:
                server.kill()
                server.wait(timeout=LIMIT)
                raise
        assert server.returncode == 0, server.returncode


def run_dual_client(fixture):
    endpoint = fixture["endpoint"]
    url = urlsplit(endpoint)
    assert url.scheme == "http" and url.hostname in {"127.0.0.1", "::1"} and url.path == "/rpc"

    def rpc(message, token, barrier=None):
        connection = HTTPConnection(url.hostname, url.port, timeout=LIMIT)
        try:
            if barrier is not None:
                barrier.wait(timeout=LIMIT)
            connection.request(
                "POST",
                url.path,
                body=json.dumps({**message, "schema_version": 3}),
                headers={
                    "Content-Type": "application/json",
                    "Authorization": f"Bearer {token}",
                    "Origin": f"http://{url.netloc}",
                },
            )
            frame = json.load(connection.getresponse())
        finally:
            connection.close()
        assert frame["id"] == message["id"] and frame["v"] == 1, frame
        return frame

    roles = ["tui", "desktop"]
    tokens = [fixture["tokens"][role] for role in roles]
    assert len(set(tokens)) == 2
    identities = [
        check_result(rpc(request(f"hello-{role}", "hello", hello_params(role, 3, token)), token))["identity"]
        for role, token in zip(roles, tokens)
    ]
    assert len({identity["client_id"] for identity in identities}) == 2
    if fixture.get("release_focus_between_rounds"):
        assert [identity["purpose"] for identity in identities] == roles, identities
    rounds = fixture["rounds"]
    assert len(rounds) == 100
    with concurrent.futures.ThreadPoolExecutor(max_workers=2) as clients:
        for number, round_cases in enumerate(rounds):
            assert set(round_cases) == {"focus.use", "approval.decide", "work.command"}
            for method, (tui, desktop) in round_cases.items():
                if method == "focus.use":
                    assert tui["expected_focus_epoch"] == desktop["expected_focus_epoch"]
                elif method == "approval.decide":
                    assert tui["approval_id"] == desktop["approval_id"]
                    assert tui["decision_seq"] == desktop["decision_seq"]
                    assert tui["decision"] != desktop["decision"]
                else:
                    assert all(params["command"].startswith("acceptance.") for params in (tui, desktop))
                    assert tui["work_uid"] == desktop["work_uid"]
                    assert tui["expected_revision"] == desktop["expected_revision"]
                    assert tui["idempotency_key"] != desktop["idempotency_key"]
                barrier = threading.Barrier(2)
                pending = [
                    clients.submit(rpc, request(f"{number}-{method}-{role}", method, params), token, barrier)
                    for role, params, token in zip(roles, (tui, desktop), tokens)
                ]
                replies = [future.result() for future in pending]
                winners = [reply for reply in replies if "result" in reply]
                conflicts = [reply for reply in replies if reply.get("error", {}).get("code") == "E_CONFLICT"]
                assert len(winners) == len(conflicts) == 1, (number, method, replies)
                if method == "focus.use" and fixture.get("release_focus_between_rounds"):
                    winner = replies.index(winners[0])
                    release = request(f"release-{number}", "focus.release", {
                        "expected_focus_epoch": winners[0]["result"]["focus_epoch"],
                    })
                    check_result(rpc(release, tokens[winner]))
    print("100 rounds with one winner per focus, approval and acceptance race")


if __name__ == "__main__":
    tasks = {
        "shutdown": shutdown,
        "second_writer": second_writer,
        "disconnect_recovery": disconnect_recovery,
        "migration": migration,
        "dual_client": dual_client,
    }
    tasks[sys.argv[1]]()
