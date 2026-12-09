"""MAW-02 across a real host, loopback provider, and WebSocket event feed."""

import contextlib
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
import os
from pathlib import Path
import secrets
import select
import subprocess
import sys
import tempfile
import threading

from http_live import Client, receive

MODEL_ID = "qwen3-loopback"
PROVIDER = "maw02"
PROVIDER_PATH = f"/api/v1/providers/{PROVIDER}"
MODEL_PATH = "/api/v1/models"
KEY = "fixture-credential-hide-5d9f7bdb"
ETAG = '"maw-02-1"'


class Gateway(BaseHTTPRequestHandler):
    def log_message(self, *_args):
        pass

    def reply(self, status, content=b"", mime="application/json", **headers):
        self.send_response(status)
        self.send_header("Content-Type", mime)
        self.send_header("Content-Length", str(len(content)))
        for name, value in headers.items():
            self.send_header(name, value)
        self.end_headers()
        with contextlib.suppress(BrokenPipeError, ConnectionResetError):
            self.wfile.write(content)

    def do_GET(self):
        conditional = self.headers.get("If-None-Match")
        self.server.discovery.append((self.path, self.headers.get("Authorization"), conditional))
        if self.path != "/v1/models" or self.headers.get("Authorization") != f"Bearer {KEY}":
            self.reply(401)
        elif conditional == self.server.etag:
            self.reply(304, ETag=self.server.etag)
        else:
            self.reply(200, json.dumps({"object": "list", "data": [
                {"id": MODEL_ID, "object": "model", "name": "Qwen3 Loopback", "reasoning": True},
                {"id": "ordinary-loopback", "object": "model"},
                {"id": "opaque-loopback", "object": "model", "name": "reflected " + KEY},
                {"id": "reflected-" + KEY, "object": "model"},
            ]}).encode(), ETag=self.server.etag)

    def do_POST(self):
        request = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        self.server.completions.append((self.path, self.headers.get("Authorization"), request))
        if self.path != "/v1/chat/completions" or self.headers.get("Authorization") != f"Bearer {KEY}":
            self.reply(401)
            return
        choices = [{"index": 0, "delta": {"role": "assistant", "content": "OK"}, "finish_reason": "stop"}]
        if request.get("tools"):
            tool = request["tools"][0]["function"]["name"]
            choices = [{"index": 0, "delta": {"role": "assistant", "tool_calls": [
                {"index": 0, "id": "call_loopback", "type": "function", "function": {
                    "name": tool, "arguments": "{}",
                }},
            ]}, "finish_reason": "tool_calls"}]
        payload = {"id": "loopback", "object": "chat.completion.chunk", "created": 1, "model": MODEL_ID,
                   "choices": choices}
        self.reply(200, f"data: {json.dumps(payload)}\n\ndata: [DONE]\n\n".encode(), "text/event-stream",
                   **{"X-Effective-Thinking": "high"})


@contextlib.contextmanager
def gateway():
    with ThreadingHTTPServer(("127.0.0.1", 0), Gateway) as server:
        server.discovery, server.completions = [], []
        server.etag = ETAG
        worker = threading.Thread(target=server.serve_forever, daemon=True)
        worker.start()
        try:
            yield server
        finally:
            server.shutdown()
            worker.join(timeout=5)


@contextlib.contextmanager
def host(binary, root, agent):
    token = secrets.token_hex(32)
    env = {**os.environ, "HOME": str(root.parent), "USERPROFILE": str(root.parent),
           "KIANA_CODING_AGENT_DIR": str(agent), "KIANA_HOST_TOKEN": token, "MAW02_AUTH_KEY": KEY,
           "NO_PROXY": "127.0.0.1,localhost", "no_proxy": "127.0.0.1,localhost"}
    env.pop("KIANA_OFFLINE", None)
    args = [binary, "--protocol", "http", "--token-env", "KIANA_HOST_TOKEN", "--print-ready-json",
            "--listen", "127.0.0.1:0", "--cwd", str(root), "--no-extensions"]
    with tempfile.TemporaryFile() as diagnostics, subprocess.Popen(
        args, env=env, stdout=subprocess.PIPE, stderr=diagnostics,
    ) as child:
        try:
            assert select.select([child.stdout], [], [], 20)[0], "host readiness timeout"
            ready = json.loads(child.stdout.readline())
            assert "models" in ready["capabilities"], ready
            yield Client(ready, token)
        except Exception:
            diagnostics.seek(0)
            print(diagnostics.read().decode(errors="replace"), file=sys.stderr)
            raise
        finally:
            if child.poll() is None:
                child.terminate()
                try:
                    child.wait(timeout=10)
                except subprocess.TimeoutExpired:
                    child.kill()
                    child.wait()


def model(catalog, model_id=MODEL_ID):
    return next(row for row in catalog["models"] if row["provider"] == PROVIDER and row["id"] == model_id)


def check_catalog(client, server, config, original):
    client.request("GET", MODEL_PATH, 401, auth=False)
    client.request("GET", MODEL_PATH, 403, Origin="https://untrusted.example")
    client.request("OPTIONS", PROVIDER_PATH, 204, auth=False, Origin="http://localhost:5173", **{
        "Access-Control-Request-Method": "DELETE", "Access-Control-Request-Headers": "authorization",
    })
    created = client.request("POST", PROVIDER_PATH, 200, {
        "label": "Loopback models", "baseUrl": f"http://127.0.0.1:{server.server_port}/v1",
        "api": "openai-completions", "apiKey": KEY, "discoverModels": True,
    })
    provider = next(row for row in created["providers"] if row["id"] == PROVIDER)
    assert provider["configured"] and provider["hasCredential"] and provider["label"] == "Loopback models", provider
    assert KEY not in json.dumps(created)
    assert any(issue["provider_id"] == "malformed" for issue in created["diagnostics"])
    client.request("POST", PROVIDER_PATH, 409, {"label": "duplicate"})
    discovery = client.request("POST", f"{PROVIDER_PATH}/discover", 200)
    assert discovery["etag"] == ETAG and discovery["fetched_at"] > 0 and not discovery["offline"], discovery
    discovered = client.request("GET", MODEL_PATH, 200)
    assert model(discovered)["source"] == "discovered", model(discovered)
    assert KEY not in json.dumps(discovered)
    client.request("POST", f"{PROVIDER_PATH}/discover", 200)
    assert server.discovery == [("/v1/models", f"Bearer {KEY}", None),
                                ("/v1/models", f"Bearer {KEY}", ETAG)], server.discovery
    client.request("PUT", PROVIDER_PATH, 200, {"models": {MODEL_ID: {
        "mode": "override", "compat": {"thinkingBudgets": {"low": 1500}},
    }}})
    edits = {"models": {MODEL_ID: {
        "mode": "override", "contextWindow": 16000, "maxOutputTokens": 8000,
        "thinking": {"supportedLevels": ["off", "low", "high"], "budgets": {"high": 3000},
                     "wireMapping": {"style": "effort_and_budget", "levelValues": {"high": "high"}}},
        "costPerMillion": {"input": 1.25, "output": 3.5},
        "extraBody": {"temperature": 0.4, "metadata": {"apiKey": KEY}},
    }}}
    saved = client.request("PUT", PROVIDER_PATH, 200, edits)
    patched = model(saved)
    assert patched["source"] == "override" and patched["configured"], patched
    assert patched["contextWindow"] == 16000 and patched["maxOutputTokens"] == 8000, patched
    assert patched["thinking"]["budgets"]["high"] == 3000 and patched["thinking"]["effectiveBudgets"]["max"] == 3000, patched
    assert patched["thinking"]["budgets"]["low"] == 1500, patched
    assert patched["costPerMillion"]["input"] == 1.25 and patched["costPerMillion"]["output"] == 3.5, patched
    assert patched["extraBody"]["temperature"] == 0.4, patched
    assert patched["extraBody"]["metadata"]["apiKey"] == "[REDACTED]", patched
    assert model(saved, "ordinary-loopback")["source"] == "discovered", saved
    assert KEY not in json.dumps(saved)
    updated = client.request("PUT", PROVIDER_PATH, 200, {"models": {
        MODEL_ID: {"costPerMillion": {"cacheRead": 0.2}},
        "new-defined-model": {"mode": "define", "displayName": "Defined locally"},
    }})
    assert model(updated, "new-defined-model")["source"] == "define", updated
    patched["costPerMillion"]["cacheRead"] = 0.2
    assert model(updated) == patched
    updated = client.request("PUT", PROVIDER_PATH, 200, {"models": {
        "new-defined-model": {"mode": "define", "costPerMillion": {"input": 0.75}},
    }})
    defined = model(updated, "new-defined-model")
    assert defined["source"] == "define" and defined["costPerMillion"]["input"] == 0.75, defined
    assert defined["costPerMillion"]["output"] == 0, defined
    updated = client.request("PUT", PROVIDER_PATH, 200, {"models": {"new-defined-model": None}})
    assert all(row["id"] != "new-defined-model" for row in updated["models"]), updated
    assert model(updated) == patched
    stored = json.loads(config.read_text())
    assert all(stored["providers"][key] == value for key, value in original["providers"].items()), stored
    assert stored["providers"][PROVIDER]["apiKey"] == KEY
    client.request("PUT", PROVIDER_PATH, 400, {"models": {MODEL_ID: {"thinking": {"budgets": {"high": -1}}}}})
    assert json.loads(config.read_text()) == stored
    assert model(client.request("GET", MODEL_PATH, 200)) == patched
    from_env = client.request("PUT", PROVIDER_PATH, 200, {
        "apiKey": None, "auth": {"kind": "env", "var": "MAW02_AUTH_KEY"},
        "label": "Loopback models " + KEY,
    })
    assert KEY not in json.dumps(from_env)
    assert "apiKey" not in json.loads(config.read_text())["providers"][PROVIDER]
    server.etag = f'"{KEY}"'
    protected = client.request("POST", f"{PROVIDER_PATH}/discover", 200)
    assert protected.get("etag") is None and KEY not in json.dumps(protected), protected
    assert KEY not in (config.parent / "models-store.json").read_text()
    server.etag = ETAG
    client.request("POST", f"{PROVIDER_PATH}/discover", 200)


def check_preflight(client, server):
    with client.websocket(f"/events?ticket={client.ticket()}") as (_, reader):
        result = client.request("POST", f"{MODEL_PATH}/preflight", 200, {
            "provider": PROVIDER, "model": MODEL_ID, "requested_thinking": "max", "check_tools": True,
        })
        assert result["ok"] and result["requested_thinking"] == "max" and result["effective_thinking"] == "high", result
        assert result["clamped"] and result["budget_tokens"] == 3000 and result["latency_ms"] >= 0, result
        assert result["error"] is None and KEY not in json.dumps(result), result
        for _ in range(20):
            event = json.loads(receive(reader)[1])
            if event.get("type") == "model.effort_applied":
                break
        assert event["type"] == "model.effort_applied", event
        assert (event["provider"], event["model"]) == (PROVIDER, MODEL_ID), event
        assert (event["requested"], event["effective"], event["clamped"], event["budget_tokens"]) == (
            "max", "high", True, 3000,
        ), event
    assert server.completions, "the provider received no preflight request"
    for path, auth, request in server.completions:
        assert path == "/v1/chat/completions" and auth == f"Bearer {KEY}", (path, auth)
        assert request["model"] == MODEL_ID and request["stream"] is True, request
        assert request["reasoning_effort"] == "high" and request["thinking_token_budget"] == 3000, request
        assert request["temperature"] == 0.4, request
    assert any(request.get("tools") for _, _, request in server.completions), server.completions


def main(binary):
    with tempfile.TemporaryDirectory() as directory:
        temp = Path(directory).resolve()
        root, agent = temp / "workspace", temp / "agent"
        root.mkdir()
        agent.mkdir()
        (agent / "settings.json").write_text(json.dumps({"offline": True}))
        config = agent / "models.json"
        original = {"providers": {"malformed": "leave this entry alone", "untouched": {
            "api": "openai-completions", "baseUrl": "http://127.0.0.1:99/v1",
            "models": [{"id": "old-model", "contextWindow": 1234}],
        }}}
        config.write_text("// Existing model configuration is JSONC.\n" + json.dumps(original))
        with gateway() as server, host(binary, root, agent) as client:
            check_catalog(client, server, config, original)
            check_preflight(client, server)
            assert (agent / "models-store.json").is_file()
        with host(binary, root, agent) as client:
            catalog = client.request("GET", MODEL_PATH, 200)
            assert model(catalog)["source"] == "override"
            assert model(catalog, "ordinary-loopback")["source"] == "discovered"
            fallback = client.request("POST", f"{PROVIDER_PATH}/discover", 200)
            assert fallback["offline"] and fallback["etag"] == ETAG and fallback["warnings"], fallback
            deleted = client.request("DELETE", PROVIDER_PATH, 200)
            assert all(row["id"] != PROVIDER for row in deleted["providers"]), deleted
            assert all(row["provider"] != PROVIDER for row in deleted["models"]), deleted
            assert json.loads(config.read_text()) == original


if __name__ == "__main__":
    main(sys.argv[1])
