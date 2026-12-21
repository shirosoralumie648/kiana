"""A per-trial CLI home and loopback provider for offline product measurements.

Only a trusted test adapter can form tool calls. The model under measurement
can choose actions or supply bounded fixture data, never commands or file paths.
"""
import http.server
import itertools
import json
import os
import secrets
import subprocess
import threading
from contextlib import contextmanager
from pathlib import Path

from local_chat import digest


def message_text(message):
    content = message["content"]
    if isinstance(content, list):
        return "\n".join(m.get("text", "") for m in content if m.get("type") == "text")
    return content


def system_text(request):
    return "\n".join(message_text(m) for m in request["messages"]
                     if m["role"] in ("system", "developer"))


def tools(request):
    return sorted(t["function"]["name"] for t in request.get("tools", []))


def wire_summary(request):
    names = tools(request)
    system = system_text(request)
    return {"system_sha256": digest(system), "tool_names": names,
            "tools_sha256": digest(json.dumps(request.get("tools", []), sort_keys=True)),
            "input_sha256": digest(json.dumps(request["messages"], ensure_ascii=False, sort_keys=True))}


def environment(home, port, key, skill_lookup=True):
    agent = home / "agent"
    agent.mkdir(mode=0o700, exist_ok=True)
    provider = {"api": "openai-completions", "baseUrl": f"http://127.0.0.1:{port}/v1",
                "apiKey":key, "models": [{"id":"trial", "name":"Offline trial",
                "contextWindow":65536, "maxTokens":2048,"input":["text"]}]}
    (agent/"models.json").write_text(json.dumps({"providers":{"local-fixture":provider}}))
    (agent/"settings.json").write_text(json.dumps({"defaultProvider":"local-fixture",
                                                   "defaultModel":"trial"}))
    # Never forward model credentials, shell profiles or global Kiana settings.
    env = {name:os.environ[name] for name in ("PATH","LANG","SystemRoot","KIANA_ENV_DAEMON")
           if name in os.environ}
    env.update(HOME=str(home), USERPROFILE=str(home), TMPDIR=str(home), TEMP=str(home),
               TMP=str(home), KIANA_CODING_AGENT_DIR=str(agent),
               KIANA_CONTINUITY_DIR=str(home/"history"), KIANA_OFFLINE="1",
               KIANA_PACKAGE_DIR=str(home/"package"), KIANA_TELEMETRY="0",
               GIT_CONFIG_NOSYSTEM="1", GIT_CONFIG_GLOBAL=os.devnull, NO_COLOR="1")
    if not skill_lookup:
        env["KIANA_SKILL_LOOKUP"] = "off"
    return env


def chunk(result, call_id):
    if isinstance(result, tuple):
        name, arguments = result
        delta = {"role":"assistant","tool_calls":[{"index":0,"id":f"trial-{call_id}","type":"function",
                "function":{"name":name,"arguments":json.dumps(arguments, ensure_ascii=False)}}]}
        finish = "tool_calls"
    else:
        delta, finish = {"role":"assistant","content":result}, "stop"
    # Transport counters are fixed. Real inference usage comes from LocalChat.
    data = {"id":"chatcmpl-offline","object":"chat.completion.chunk","created":0,"model":"trial",
            "choices":[{"index":0,"delta":delta,"finish_reason":finish}],
            "usage":{"prompt_tokens":1,"completion_tokens":1,"total_tokens":2}}
    return ("data: "+json.dumps(data)+"\n\ndata: [DONE]\n\n").encode()


@contextmanager
def provider(home, respond, skill_lookup):
    key = secrets.token_hex(24)
    errors = []
    ids = itertools.count(1)

    class Handler(http.server.BaseHTTPRequestHandler):
        def log_message(self, *_):
            pass

        def do_POST(self):
            size = int(self.headers.get("Content-Length","0"))
            if self.headers.get("Authorization") != "Bearer "+key or self.path != "/v1/chat/completions":
                return self.send_error(403)
            if not 0 < size <= (4 << 20):
                return self.send_error(413)
            try:
                result = respond(json.loads(self.rfile.read(size)))
            except Exception as error:
                errors.append(type(error).__name__)
                result = "Trial stopped."
            self.send_response(200)
            self.send_header("Content-Type", "text/event-stream")
            self.end_headers()
            self.wfile.write(chunk(result, next(ids)))

    with http.server.ThreadingHTTPServer(("127.0.0.1", 0),Handler) as server:
        thread = threading.Thread(target=server.serve_forever,kwargs={"poll_interval":.05},daemon=True)
        thread.start()
        try:
            yield environment(home,server.server_port,key,skill_lookup), errors
        finally:
            server.shutdown()
            thread.join()


def execute(home, cwd, argv, respond, timeout=180, *, skill_lookup=True):
    binary = Path(os.environ["KIANA_TEST_BIN"]).resolve(strict=True)
    with provider(home,respond,skill_lookup) as (env, errors):
        for args in (["init","-q"], ["add","."],
                     ["-c","user.name=offline","-c","user.email=trial@example.invalid","commit","-qm","fixture"]):
            subprocess.run(["git",*args],cwd=cwd,env=env,check=True,timeout=15,capture_output=True)
        result = subprocess.run([str(binary),"--offline",*argv],cwd=cwd,env=env,
                                stdin=subprocess.DEVNULL,timeout=timeout,capture_output=True)
        return result.returncode, errors
