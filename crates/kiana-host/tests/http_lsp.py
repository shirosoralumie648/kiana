"""Exercise the local IDE bridge against a configured stdio LSP fixture."""

import json
import os
from pathlib import Path
import secrets
import select
import signal
import struct
import subprocess
import sys
import tempfile

from http_live import Client, receive


def lsp_server(trace_path):
    source, dest = sys.stdin.buffer, sys.stdout.buffer
    with Path(trace_path).open("a") as trace:
        while (header := source.readline()):
            length = int(header.split(b":", 1)[1])
            assert source.readline() == b"\r\n"
            request = json.loads(source.read(length))
            trace.write(json.dumps({"pid": os.getpid(), "frame": request}) + "\n")
            trace.flush()
            if "id" not in request:
                continue
            method = request["method"]
            response = {"jsonrpc": "2.0", "id": request["id"]}
            if method == "initialize":
                response["result"] = {"capabilities": {"textDocumentSync": {"openClose": True, "change": 1}}}
            elif method == "textDocument/hover":
                response["result"] = {"contents": {"kind": "markdown", "value": "**fixture**"}}
            elif method == "workspace/symbol":
                response["result"] = []
            else:
                response["result"] = None
            body = json.dumps(response).encode()
            dest.write(f"Content-Length: {len(body)}\r\n\r\n".encode() + body)
            dest.flush()


def send(socket, value):
    data = json.dumps(value).encode()
    prefix = bytes([0x81, 0x80 | len(data)]) if len(data) < 126 else b"\x81\xfe" + struct.pack("!H", len(data))
    mask = os.urandom(4)
    socket.sendall(prefix + mask + bytes(byte ^ mask[index % 4] for index, byte in enumerate(data)))


def hover(ident, uri):
    return {"jsonrpc": "2.0", "id": ident, "method": "textDocument/hover", "params": {
        "textDocument": {"uri": uri}, "position": {"line": 0, "character": 0},
    }}


def check(client, root, document, trace):
    space = client.request("GET", "/api/v1/spaces", 200)[0]
    endpoint = f"/api/v1/spaces/{space['space_id']}/lsp"
    client.request("POST", f"{endpoint}/request", 401, hover("auth", document.as_uri()), auth=False)
    for blocked in [(root.parent / "outside.txt").as_uri(), (root / "escape.txt").as_uri()]:
        denied = client.request("POST", f"{endpoint}/request", 403, hover("outside", blocked))
        assert denied["code"] == "E_PATH_OUTSIDE_WORKSPACE" and denied["id"] == "outside", denied
    denied = client.request("POST", f"{endpoint}/request", 403, {
        "uri": document.as_uri(), "request": {"jsonrpc": "2.0", "id": "edit", "method": "workspace/applyEdit",
            "params": {"edit": {"documentChanges": [{"kind": "rename", "oldUri": document.as_uri(),
                "newUri": (root.parent / "outside.txt").as_uri()}]}}},
    })
    assert denied["code"] == "E_PATH_OUTSIDE_WORKSPACE" and denied["id"] == "edit", denied

    result = client.request("POST", f"{endpoint}/request", 200, hover("http", document.as_uri()))
    assert result == {"jsonrpc": "2.0", "id": "http", "result": {"contents": ["**fixture**"]}}, result
    document.write_text("modified on disk and longer\n")
    with client.websocket(f"{endpoint}?ticket={client.ticket()}") as (socket, reader):
        send(socket, {"uri": document.as_uri(), "language_id": "plaintext"})
        send(socket, hover("socket", document.as_uri()))
        opcode, data = receive(reader)
        assert opcode == 1, opcode
        assert json.loads(data) == {"jsonrpc": "2.0", "id": "socket", "result": {"contents": ["**fixture**"]}}, data
        send(socket, {"jsonrpc": "2.0", "id": 3, "method": "workspace/symbol", "params": {"query": "a"}})
        assert json.loads(receive(reader)[1]) == {"jsonrpc": "2.0", "id": 3, "result": []}
        send(socket, hover(4, (root / "escape.txt").as_uri()))
        denied = json.loads(receive(reader)[1])
        assert denied["id"] == 4 and denied["error"]["data"] == {"code": "E_PATH_OUTSIDE_WORKSPACE", "status": 403}, denied

    log = [json.loads(line) for line in trace.read_text().splitlines()]
    assert len({entry["pid"] for entry in log}) == 1, log
    frames = [entry["frame"] for entry in log]
    assert sum(frame["method"] == "initialize" for frame in frames) == 1, frames
    opened, changed = [frame["params"] for frame in frames if frame["method"] in {
        "textDocument/didOpen", "textDocument/didChange",
    }]
    assert changed["textDocument"]["version"] > opened["textDocument"]["version"], frames
    assert changed["contentChanges"] == [{"text": "modified on disk and longer\n"}], frames


def main(binary):
    with tempfile.TemporaryDirectory() as directory:
        temp = Path(directory).resolve()
        root, agent = temp / "workspace", temp / "agent"
        root.mkdir()
        agent.mkdir()
        (agent / "trust.json").write_text(json.dumps({str(root): True}))
        document = root / "a b.txt"
        document.write_text("original\n")
        (temp / "outside.txt").write_text("private\n")
        (root / "escape.txt").symlink_to(temp / "outside.txt")
        trace = temp / "lsp.jsonl"
        (agent / "settings.json").write_text(json.dumps({"defaultTools": ["lsp"], "tools": {"lsp": {"servers": {
            "fixture": {"command": sys.executable, "args": [str(Path(__file__).resolve()), "--server", str(trace)],
                        "fileExtensions": ["txt"], "startupTimeout": 3000, "requestTimeout": 3000},
        }}}}))
        token = secrets.token_hex(32)
        env = {**os.environ, "HOME": str(temp), "USERPROFILE": str(temp), "KIANA_CODING_AGENT_DIR": str(agent),
               "KIANA_HOST_TOKEN": token}
        args = [binary, "--protocol", "http", "--token-env", "KIANA_HOST_TOKEN", "--print-ready-json",
                "--listen", "127.0.0.1:0", "--cwd", str(root), "--offline", "--no-extensions"]
        with tempfile.TemporaryFile() as diagnostics, subprocess.Popen(
            args, env=env, stdout=subprocess.PIPE, stderr=diagnostics,
        ) as child:
            try:
                assert select.select([child.stdout], [], [], 15)[0], "host readiness timeout"
                ready = json.loads(child.stdout.readline())
                check(Client(ready, token), root, document, trace)
            except Exception:
                diagnostics.seek(0)
                print(diagnostics.read().decode(errors="replace"), file=sys.stderr)
                raise
            finally:
                if child.poll() is None:
                    child.send_signal(signal.SIGTERM)
                    try:
                        child.wait(timeout=10)
                    except subprocess.TimeoutExpired:
                        child.kill()
                        child.wait()
                        raise


if __name__ == "__main__":
    if sys.argv[1] == "--server":
        lsp_server(sys.argv[2])
    else:
        main(sys.argv[1])
