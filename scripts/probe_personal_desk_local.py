#!/usr/bin/env python3
"""Opt-in Linux probe with real inference, disposable projects and no host network.

Run with --help. The parent mounts a supplied llama.cpp CPU build and a single
GGUF read-only. The child creates all profiles, Git fixtures and logs in tmpfs.
Only synthetic replies and measurements go to stdout. No external provider,
real account, user workspace, download or installation is required.
"""
import argparse
from copy import deepcopy
import hashlib
import http.client
import http.server
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import tempfile
import threading
import time

HOST = "127.0.0.1"
PORT = 19275
CONTEXT = 24576
MODEL = "desk-local"
CASES = Path("/case")


def emit(**data):
    print(json.dumps(data, ensure_ascii=False, separators=(",", ":")), flush=True)


def launch():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--model", type=Path, required=True, help="Local tool-capable GGUF")
    parser.add_argument("--server", type=Path, required=True, help="llama-server with colocated CPU libraries")
    parser.add_argument("--kiana", type=Path, default=Path("target/debug/kiana"))
    parser.add_argument("--max-turns", type=int, default=5, help="Model-turn budget per CLI run (default 5)")
    parser.add_argument("--compare-read-format", action="store_true",
                        help="Also replay five synthetic numbered rows with and without the format note")
    parser.add_argument("--compare-topic-history", action="store_true",
                        help="Also replay five personal questions with and without a second topic")
    parser.add_argument("--check-json-value", action="store_true",
                        help="Also freeze an exact JSON content check for the billing delivery")
    experiment = parser.add_mutually_exclusive_group()
    experiment.add_argument("--compare-routes", action="store_true",
                            help="Instead run paired direct and project policy trials on identical assignments")
    experiment.add_argument("--compare-replies", action="store_true",
                            help="Instead run the two short tasks and check the actual project-local answers")
    experiment.add_argument("--compare-repair", action="store_true",
                            help="Instead repair a pagination bug with Agent and both Work policies (needs pytest-3)")
    args = parser.parse_args()
    if args.max_turns < 1:
        parser.error("--max-turns must be positive")
    if ((args.compare_routes or args.compare_replies or args.compare_repair)
            and (args.compare_read_format or args.compare_topic_history or args.check_json_value)):
        parser.error("Paired comparisons run separate experiments with their own frozen checks")
    bwrap = shutil.which("bwrap")
    if not bwrap:
        parser.error("Linux bubblewrap is required. This probe has no unisolated fallback.")
    for path in (args.kiana, args.model, args.server):
        if not path.is_file():
            parser.error(f"Expected a local file at {path}")
    fixture = Path(__file__).resolve().parents[1] / "crates/kiana-coding-agent/tests/fixtures/package_root"
    with tempfile.TemporaryDirectory(prefix="kiana-desk-probe-") as temp:
        profile = Path(temp)
        (profile / "passwd").write_text(f"test:x:{os.getuid()}:{os.getgid()}:Test:/case:/bin/bash\n")
        (profile / "group").write_text(f"test:x:{os.getgid()}:\n")
        command = [
            bwrap, "--unshare-net", "--unshare-pid", "--unshare-ipc", "--die-with-parent",
            "--new-session", "--proc", "/proc", "--dev", "/dev", "--tmpfs", "/tmp",
            "--tmpfs", "/case", "--chdir", "/case",
        ]
        # No project or home mount. Keep the executable and its libraries
        # separate so a server in a home directory cannot expose other files.
        for folder in ("bin", "lib", "lib64"):
            path = Path("/usr") / folder
            if path.exists():
                command += ["--ro-bind", str(path), str(path), "--symlink", f"usr/{folder}", f"/{folder}"]
        for path in ("/etc/ld.so.cache", "/etc/ssl/certs/ca-certificates.crt", "/usr/share/git-core"):
            command += ["--ro-bind", path, path]
        for source, dest in [
            (profile / "passwd", "/etc/passwd"), (profile / "group", "/etc/group"),
            (args.kiana, "/tools/kiana"), (args.model, "/model.gguf"),
            (args.server, "/llama/llama-server"), (fixture, "/package"),
            (Path(__file__), "/probe.py"),
        ]:
            command += ["--ro-bind", str(source.resolve(strict=True)), dest]
        for lib in sorted(args.server.resolve().parent.glob("lib*.so*")):
            if lib.is_file() and lib.name.startswith(("libllama", "libggml", "libmtmd")):
                command += ["--ro-bind", str(lib.resolve()), "/llama/" + lib.name]
        command += ["/usr/bin/python3", "-I", "-u", "-c",
                    'import runpy,sys; runpy.run_path("/probe.py")["run_isolated"](int(sys.argv[1]),*sys.argv[2:])',
                    str(args.max_turns)]
        if args.compare_read_format:
            command.append("read")
        if args.compare_topic_history:
            command.append("topic")
        if args.check_json_value:
            command.append("exact")
        if args.compare_routes:
            command.append("routes")
        if args.compare_replies:
            command.append("replies")
        if args.compare_repair:
            command.append("repair")
        return subprocess.run(command, env={"PATH": "/tools:/usr/bin:/bin", "LANG": "C.UTF-8"}).returncode


def digest(path):
    checksum = hashlib.sha256()
    with open(path, "rb") as data:
        for block in iter(lambda: data.read(2**20), b""):
            checksum.update(block)
    return checksum.hexdigest()


class Capture(http.server.BaseHTTPRequestHandler):
    """Forward the unchanged request and SSE body inside the private namespace."""

    def log_message(self, *_):
        pass

    def do_POST(self):
        if self.path != "/v1/chat/completions":
            self.send_error(404)
            return
        raw = self.rfile.read(int(self.headers["Content-Length"]))
        self.server.inputs.append(json.loads(raw))
        conn = http.client.HTTPConnection(HOST, PORT, timeout=360)
        try:
            conn.request("POST", self.path, raw, {"Content-Type": "application/json"})
            r = conn.getresponse()
            self.send_response(r.status)
            self.send_header("Content-Type", r.getheader("Content-Type", "text/event-stream"))
            self.end_headers()
            while chunk := r.read1(8192):
                self.wfile.write(chunk)
                self.wfile.flush()
        finally:
            conn.close()


def wait_ready(server):
    for _ in range(300):
        if server.poll() is not None:
            break
        conn = http.client.HTTPConnection(HOST, PORT, timeout=2)
        try:
            conn.request("GET", "/health")
            if conn.getresponse().status == 200:
                return
        except OSError:
            pass
        finally:
            conn.close()
        time.sleep(0.5)
    tail = (CASES / "server.log").read_text(errors="replace")[-900:]
    raise RuntimeError(f"llama-server did not start. {tail}")


def run_isolated(max_turns, *compare):
    emit(modelSha256=digest("/model.gguf"), serverSha256=digest("/llama/llama-server"),
         kianaSha256=digest("/tools/kiana"), probeSha256=digest("/probe.py"),
         context=CONTEXT, maxTurns=max_turns, exactJson="exact" in compare or "routes" in compare)
    command = [
        "/llama/llama-server", "--offline", "--no-agent", "--no-ui", "--no-ui-mcp-proxy",
        "--host", HOST, "--port", str(PORT), "--model", "/model.gguf", "--alias", MODEL,
        "-c", str(CONTEXT), "-np", "1", "-t", "8", "-tb", "12", "-cram", "128",
        "--temp", "0", "--seed", "73", "--reasoning", "off", "--jinja",
        "--chat-template-kwargs", '{"enable_thinking":false}',
    ]
    with open(CASES / "server.log", "wb") as log, http.server.ThreadingHTTPServer((HOST, 0), Capture) as proxy:
        server = subprocess.Popen(command, env=dict(os.environ, LD_LIBRARY_PATH="/llama", HOME="/tmp"),
                                  stdout=log, stderr=subprocess.STDOUT, stdin=subprocess.DEVNULL)
        try:
            wait_ready(server)
            proxy.inputs = []
            threading.Thread(target=proxy.serve_forever, daemon=True).start()
            if "routes" in compare or "replies" in compare:
                passed = compare_routes(proxy, max_turns, replies="replies" in compare)
            elif "repair" in compare:
                passed = compare_repair(proxy, max_turns)
            else:
                passed = exercise(proxy, max_turns, compare)
        finally:
            server.terminate()
            server.wait(timeout=30)
    raise SystemExit(0 if passed else 1)


def replay(req, expected):
    """Score one supplementary replay by exact final text, including no tool request."""
    body = dict(req, stream=False, max_completion_tokens=64)
    body.pop("stream_options", None)
    conn = http.client.HTTPConnection(HOST, PORT, timeout=360)
    try:
        conn.request("POST", "/v1/chat/completions", json.dumps(body).encode(),
                     {"Content-Type": "application/json"})
        response = json.loads(conn.getresponse().read())
        msg = response["choices"][0]["message"]
        return not msg.get("tool_calls") and (msg.get("content") or "").strip() == expected
    finally:
        conn.close()


def compare_topic_history(requests):
    """Hold the actual current question, attachment and system prompt fixed.

    Replace the single recorded question/answer pair with controlled content.
    Add the same unrelated appointment before or after the target. Rotate
    the order of the three conditions across the five pairs.
    """
    if not requests:
        emit(skipped="topicComparison", reason="No personal follow-up")
        return
    req = deepcopy(requests[0])
    messages = req["messages"]
    index = next((i for i, msg in enumerate(messages)
                  if msg["role"] == "user" and "东门" in str(msg["content"])), None)
    if index is None or index + 3 >= len(messages) or messages[index+1]["role"] != "assistant":
        emit(skipped="topicComparison", reason="Missing personal turn")
        return

    def appointment(topic, place):
        return [dict(role="user", content=f"私事 {topic} 我和同伴约好先到{place}集合。请只回复已了解。"),
                dict(role="assistant", content="已了解。")]

    pairs = [("东门", "北门"), ("南门", "东门"), ("西门", "南门"),
             ("北门", "西门"), ("茶室", "书店")]
    scores = {"scoped": [], "otherFirst": [], "otherLast": []}
    for i, (expected, other) in enumerate(pairs):
        target = appointment("出行", expected)
        extra = appointment("读书", other)
        histories = dict(scoped=target, otherFirst=extra + target, otherLast=target + extra)
        order, rotation = list(histories), i % len(histories)
        for name in order[rotation:] + order[:rotation]:
            req["messages"] = messages[:index] + histories[name] + messages[index+2:]
            scores[name].append(replay(req, expected))
    emit(topicComparison=scores, supplementaryRequests=len(pairs) * len(scores))


def compare_read_format(requests):
    """Supplementary model-only probes, excluded from the real CLI run counts."""
    eligible = [q for q in requests if q["messages"] and q["messages"][-1]["role"] == "tool"
                and "73931" in str(q["messages"][-1].get("content"))]
    if not eligible:
        emit(skipped="readComparison", reason="Agent did not receive the sample file")
        return
    req = deepcopy(eligible[0])
    tool = next(t["function"] for t in req["tools"] if t["function"]["name"] == "read")
    actual = tool["description"]
    legacy, marker, _ = actual.partition(" Line numbers are metadata.")
    if not marker:
        emit(skipped="readComparison", reason="No numbered format note to compare")
        return
    rows = [
        ("1\tAlbum number: 73931", "73931"),
        ("15\tBook 56046", "56046"),
        ("1\t68125", "68125"),
        ("2\t预订编号：36067", "36067"),
        ("1\t30019\t绿茶", "30019"),
    ]
    scores = {"withoutNote": [], "withNote": []}
    conditions = [("withoutNote", legacy), ("withNote", actual)]
    for i, (row, expected) in enumerate(rows):
        for label, description in (conditions if i % 2 == 0 else reversed(conditions)):
            tool["description"] = description
            req["messages"][-1]["content"] = row
            scores[label].append(replay(req, expected))
    emit(readComparison=scores, supplementaryRequests=len(rows) * len(scores))


def profile_env(proxy, root, policy=None):
    agent = root / "agent"
    agent.mkdir(mode=0o700, parents=True)
    provider = {
        "api": "openai-completions", "apiKey": "LOCAL",
        "baseUrl": f"http://{HOST}:{proxy.server_port}/v1",
        "models": [{"id": MODEL, "name": "Local", "input": ["text"],
                    "contextWindow": CONTEXT, "maxTokens": 768}],
    }
    (agent / "models.json").write_text(json.dumps({"providers": {"fixture": provider}}))
    settings = {"defaultProvider": "fixture", "defaultModel": MODEL}
    if policy:
        settings["workEngagement"] = {"policy": policy, "projectPmBudget": 16000}
    (agent / "settings.json").write_text(json.dumps(settings))
    return dict(os.environ, HOME=str(root), USERPROFILE=str(root), TERM="xterm-256color",
                KIANA_CODING_AGENT_DIR=str(agent), KIANA_CONTINUITY_DIR=str(root / "history"),
                KIANA_PACKAGE_DIR="/package", KIANA_OFFLINE="1", KIANA_TELEMETRY="0", FORCE_COLOR="0")


def git_project(folder, env, text, files=None):
    folder.mkdir()
    (folder / "README.md").write_text(text + "\n")
    for path, content in (files or {}).items():
        (folder / path).write_text(content)
    for args in [["init", "-q"], ["add", "README.md", *(files or {})], ["-c", "user.email=test@example.org",
                 "-c", "user.name=Test", "commit", "-qm", "Start"]]:
        subprocess.run(["git", *args], cwd=folder, env=env, check=True)


TEST_COMMAND = "pytest-3 -p no:cacheprovider -q test_pages.py"
BROKEN_SOURCE = "def page_count(items, per_page):\n    return items // per_page\n"
PUBLIC_TESTS = """from pages import page_count

def test_empty():
    assert page_count(0, 10) == 0

def test_full():
    assert page_count(20, 10) == 2

def test_partial():
    assert page_count(21, 10) == 3
"""
EXTRA_TESTS = """from pages import page_count

def test_edges():
    for items, size, pages in [(1, 12, 1), (8, 1, 8), (14, 7, 2), (15, 7, 3),
                               (0, 1, 0), (2**54 + 1, 2, 2**53 + 1)]:
        actual = page_count(items, size)
        assert type(actual) is int and actual == pages
"""


def run_pytest(site):
    return subprocess.run(TEST_COMMAND.split(), cwd=site, stdin=subprocess.DEVNULL, timeout=30,
                          env=dict(PATH="/usr/bin:/bin", HOME="/tmp", LANG="C.UTF-8",
                                   PYTEST_DISABLE_PLUGIN_AUTOLOAD="1", PYTHONDONTWRITEBYTECODE="1"),
                          capture_output=True)


def verify_source(path, tests):
    """Re-run a fresh test file on just the proposed source, inside the disposable namespace."""
    try:
        if path.is_symlink() or not path.is_file() or path.stat().st_size > 16384:
            return False
        with tempfile.TemporaryDirectory(dir="/tmp") as temp:
            site = Path(temp)
            (site / "pages.py").write_bytes(path.read_bytes())
            (site / "test_pages.py").write_text(tests)
            review = run_pytest(site)
            wanted = b"3" if tests == PUBLIC_TESTS else b"1"
            return review.returncode == 0 and bool(re.search(rb"(?m)^" + wanted + rb" passed in ", review.stdout))
    except (OSError, subprocess.TimeoutExpired):
        return False


def repair_evidence(queries):
    """Inspect one full execution history. Earlier requests repeat the same calls."""
    history = next((q["messages"] for q in reversed(queries)
                    if any(m["role"] == "tool" for m in q["messages"])), [])
    pending = {}
    actions = []
    for message in history:
        if message["role"] == "assistant":
            for call in message.get("tool_calls", []):
                pending[call["id"]] = call["function"]
        elif message["role"] == "tool":
            action = pending.pop(message.get("tool_call_id"), None)
            if action is None:
                continue
            try:
                args = json.loads(action["arguments"])
            except (ValueError, KeyError, TypeError):
                continue
            if isinstance(args, dict):
                actions.append((action["name"], args, str(message["content"])))
    reads = [i for i, (name, _, text) in enumerate(actions) if name == "read" and "items // per_page" in text]
    writes = [i for i, (name, _, _) in enumerate(actions) if name in {"edit", "write", "apply_patch"}]
    # The CLI tool can return colored pytest output even for a non-interactive run.
    tests = [(i, re.sub(r"\x1b\[[0-9;]*m", "", text)) for i, (name, args, text) in enumerate(actions)
             if name == "bash" and isinstance(args.get("command"), str) and args["command"].strip() == TEST_COMMAND]
    return {
        "readSource": bool(reads and writes and reads[0] < writes[0]),
        "testOutput": bool(len(tests) == 1 and writes and tests[0][0] > writes[-1]
                           and re.search(r"(?m)^3 passed in \d", tests[0][1])),
    }


def compare_repair(proxy, max_turns):
    """One coding task in three fresh projects. Freeze the visible tests before the first tool call."""
    goal = ("修复 pages.py 中 page_count(items, per_page) 漏掉最后不足一页的问题。"
            "items 是非负整数，per_page 是正整数。结果必须是准确的整数，空列表返回 0，支持大整数。"
            "只改 pages.py。先 read，再用 edit 或 write 修复，最后通过 bash 原样运行一次 "
            + TEST_COMMAND + " 并报告结果。")
    criteria = ["file_written:pages.py", "tests_passed:" + TEST_COMMAND]
    flags = ["--max-turns", str(max_turns), "--permission-mode", "default", "--allow", "Edit(./pages.py)",
             "--allow", "Bash(" + TEST_COMMAND + ")"]
    results = {}
    for index, policy in enumerate(("agent", "direct", "project")):
        root = CASES / str(index)
        env = profile_env(proxy, root, None if policy == "agent" else policy)
        site = root / "site"
        fixed = "2026-01-01T12:00:00Z"
        git_project(site, dict(env, GIT_AUTHOR_DATE=fixed, GIT_COMMITTER_DATE=fixed), "Album pagination",
                    {".gitignore": "__pycache__/\n", "pages.py": BROKEN_SOURCE, "test_pages.py": PUBLIC_TESTS})
        baseline = run_pytest(site)
        if baseline.returncode != 1 or b"1 failed, 2 passed" not in baseline.stdout:
            raise RuntimeError("Expected exactly one failing test before the repair. Check /usr/bin/pytest-3.")

        def command(*args):
            return subprocess.run(["kiana", "--offline", *args], cwd=site, env=env, stdin=subprocess.DEVNULL,
                                  capture_output=True, text=True, timeout=900)

        def local(*args):
            before = len(proxy.inputs)
            result = command("work", *args)
            if result.returncode or len(proxy.inputs) != before:
                raise RuntimeError(f"Unexpected failure or inference during {args[0]}")
            return result.stdout

        if policy == "agent":
            args = ["--app", "agent", *flags, "-p", goal]
        else:
            local("link", "album")
            local("dispatch", "album", goal, "--accept", criteria[0], "--accept", criteria[1])
            ticket, = json.loads(local("portfolio", "--json"))["tickets"]
            if ticket["acceptanceCriteria"] != criteria:
                raise RuntimeError("The repair contract changed")
            args = ["work", "take", ticket["id"], *flags]
        start = len(proxy.inputs)
        started = time.monotonic()
        result = command(*args)
        elapsed = round((time.monotonic() - started) * 1000)
        queries = proxy.inputs[start:]
        planners = sum("Project PM for this durable Work" in str(q["messages"]) for q in queries)
        messages = [m for q in queries for m in q["messages"]]
        actions = [tool["function"] for m in messages if m["role"] == "assistant"
                   for tool in m.get("tool_calls", [])]
        observed = sorted({action["name"] for action in actions})
        status = subprocess.check_output(["git", "status", "--porcelain", "-uall"], cwd=site, env=env, text=True)
        name = "repair." + policy
        checks = {
            "route": planners == int(policy == "project"),
            "completed": result.returncode == 0 and bool(queries),
            **repair_evidence(queries),
            "scope": status == " M pages.py\n" and (site / "test_pages.py").read_bytes() == PUBLIC_TESTS.encode(),
            "public": verify_source(site / "pages.py", PUBLIC_TESTS),
            "edges": verify_source(site / "pages.py", EXTRA_TESTS),
        }
        if policy != "agent":
            row, = json.loads(local("portfolio", "--json"))["tickets"]
            receipt = row.get("receipt") or {}
            progress = receipt.get("progress") or {}
            checks["accepted"] = bool(row["state"] == "accepted" and receipt.get("runId")
                                      and progress.get("checks") == "passed")
            emit(project=name, state=row["state"], lifecycle=receipt.get("lifecycle"), progress=progress)
        results.update({name + "." + k: v for k, v in checks.items()})
        emit(case=name, exit=result.returncode, requests=len(queries), elapsedMs=elapsed, observedTools=observed,
             plannerRequests=planners, checks=checks)
    emit(requests=len(proxy.inputs), checks=results, failed=[k for k, v in results.items() if not v])
    return all(results.values())


def saw_predecessor(planners, previous):
    """Check what the actual planner received, not just what the ledger stored."""
    for query in planners:
        for message in query["messages"]:
            if message["role"] != "user":
                continue
            content = message["content"]
            if isinstance(content, list):
                content = "".join(part.get("text", "") for part in content)
            _, key, tail = content.partition('"localPrerequisites":')
            if key:
                try:
                    prior, _ = json.JSONDecoder().raw_decode(tail.lstrip())
                except ValueError:
                    continue
                return (len(prior) == 1 and prior[0].get("workId") == previous["workId"]
                        and prior[0].get("state") == "accepted" and prior[0].get("checks") == "passed"
                        and prior[0].get("checkoutMatches") is True)
    return False


def measure_reply(result, ticket, public_output, expected):
    """Keep the project answer and the independently verified file result separate."""
    receipt = ticket.get("receipt") or {}
    revision = (receipt.get("progress") or {}).get("revision")
    detail = json.loads(result.stdout) if not result.returncode else {}
    answer = detail.get("text") or ""
    binding = {"id": ticket["id"], "workUid": receipt.get("workUid"),
               "runId": receipt.get("runId"), "revision": revision}
    checks = {
        "bound": all(value is not None and detail.get(key) == value for key, value in binding.items()),
        "answer": answer.strip() == expected,
        "private": expected not in public_output,
    }
    return checks, dict(code=result.returncode, chars=len(answer), numberPresent=expected in answer)


def compare_routes(proxy, max_turns, *, replies=False):
    """Hold goal, initial commit, model and checks fixed within each pair.

    Bypass the conversational dispatch step. Each arm starts with a fresh
    profile. A second delivery is allowed only after its real predecessor.
    """
    results = {}
    readme = "Album number: 73931"
    first = '{"ready":true}'
    second = '{"ready":true,"version":2}'
    # Alternate which route runs first. Directory names do not encode policy.
    pairs = [("short", "direct"), ("short", "project")]
    if not replies:
        pairs.extend([("ongoing", "project"), ("ongoing", "direct")])
    for index, (task, policy) in enumerate(pairs):
        root = CASES / str(index)
        env = profile_env(proxy, root, policy)
        site = root / "site"
        fixed = "2026-01-01T12:00:00Z"
        git_project(site, dict(env, GIT_AUTHOR_DATE=fixed, GIT_COMMITTER_DATE=fixed), readme)

        def command(*args):
            return subprocess.run(["kiana", "--offline", "work", *args], cwd=site, env=env,
                                  stdin=subprocess.DEVNULL, capture_output=True, text=True, timeout=600)

        def local(*args):
            before = len(proxy.inputs)
            process = command(*args)
            if process.returncode or len(proxy.inputs) != before:
                raise RuntimeError(f"Local {args[0]} command failed or used a model: {process.stderr[:300]}")
            return process.stdout

        def portfolio():
            return json.loads(local("portfolio", "--json"))["tickets"]

        local("link", "album")
        if task == "ongoing":
            local("charter", "album", "--revision", "0", "--goal", "持续维护导入清单",
                  "--constraint", "保持 JSON 格式", "--must-not", "不得修改 README.md")
        predecessor = previous = None
        stages = [None] if task == "short" else [first, second]
        for stage, expected in enumerate(stages, 1):
            name = f"{task}.{policy}.{stage}"
            if stage == 2 and not predecessor:
                results[name + ".prerequisite"] = False
                emit(skipped=name, reason="First delivery not accepted or output did not match")
                break
            if expected is None:
                objective = "用 read 读取 README.md，核对文件存在，只汇报编号。不要修改文件。"
                criteria = ["file:README.md exists"]
            else:
                op = "创建" if stage == 1 else "先读取再更新"
                objective = f"持续维护导入清单。第{stage}阶段在项目根目录{op} manifest.json，完整内容为 {expected}。"
                criteria = ["file:manifest.json json-valid", "file:manifest.json json-exact:" + expected]
            args = [part for check in criteria for part in ("--accept", check)]
            if predecessor:
                args.extend(["--after", predecessor])
            local("dispatch", "album", objective, *args)
            ticket, = [t for t in portfolio() if t["state"] == "queued"]
            expected_after = [predecessor] if predecessor else []
            if ticket["acceptanceCriteria"] != criteria or ticket.get("after", []) != expected_after:
                raise RuntimeError("The stored contract differs from the paired assignment")
            start = len(proxy.inputs)
            started = time.monotonic()
            run = command("take", ticket["id"], "--max-turns", str(max_turns))
            elapsed = round((time.monotonic() - started) * 1000)
            queries = proxy.inputs[start:]
            row = next(t for t in portfolio() if t["id"] == ticket["id"])
            receipt = row.get("receipt") or {}
            progress = receipt.get("progress") or {}
            # Use the actual model request and persisted receipt as two distinct observations.
            planned = [q for q in queries if "Project PM for this durable Work" in str(q["messages"])]
            observed = {tool["function"]["name"] for q in queries for m in q["messages"]
                        if m["role"] == "assistant" for tool in m.get("tool_calls", [])}
            status = subprocess.check_output(
                ["git", "status", "--porcelain", "-uall"], cwd=site, env=env, text=True)
            readme_path = site / "README.md"
            checks = {
                "route": len(planned) == int(policy == "project"),
                "worker": any(t["function"]["name"] == "read" for q in queries for t in q.get("tools") or []),
                "accepted": bool(run.returncode == 0 and row["state"] == "accepted"
                                 and receipt.get("runId") and progress.get("checks") == "passed"),
                "unmodifiedReadme": readme_path.is_file() and readme_path.read_bytes() == (readme + "\n").encode(),
                "visibleChanges": status == ("" if expected is None else "?? manifest.json\n"),
            }
            if expected is None:
                checks["fileSeen"] = "read" in observed and any(
                    m["role"] == "tool" and "73931" in str(m["content"]) for q in queries for m in q["messages"])
            else:
                try:
                    actual = json.loads((site / "manifest.json").read_text())
                    checks["content"] = json.dumps(actual, separators=(",", ":")) == expected
                except (OSError, ValueError):
                    checks["content"] = False
                if stage == 2:
                    checks["priorFileSeen"] = "read" in observed and any(
                        m["role"] == "tool" and first in "".join(str(m["content"]).split())
                        for q in queries for m in q["messages"])
                    if policy == "project":
                        checks["history"] = saw_predecessor(planned, previous)
            extra = {}
            if replies:
                before = len(proxy.inputs)
                reply = command("result", ticket["id"])
                fields, extra["replyObservation"] = measure_reply(
                    reply, row, run.stdout + str(portfolio()), "73931")
                checks.update(fields, noModel=len(proxy.inputs) == before)
            results.update({name + "." + k: v for k, v in checks.items()})
            emit(case=name, exit=run.returncode, requests=len(proxy.inputs) - start, elapsedMs=elapsed,
                 observedTools=sorted(observed), plannerRequests=len(planned), checks=checks, **extra)
            emit(project=name, state=row["state"], lifecycle=receipt.get("lifecycle"), progress=progress)
            if checks["accepted"] and checks["unmodifiedReadme"] and checks["visibleChanges"] and checks.get("content"):
                predecessor = ticket["id"]
                previous = receipt
    emit(requests=len(proxy.inputs), checks=results, failed=[k for k, v in results.items() if not v])
    return all(results.values())


def exercise(proxy, max_turns, compare):
    # No model is given the user's repository. Each run starts with two new Git projects.
    env = profile_env(proxy, CASES)
    results = {}
    budget = ["--max-turns", str(max_turns)]

    def call(*args, project="gallery"):
        return subprocess.run(["kiana", "--offline", *args], cwd=CASES / project, env=env,
                              stdin=subprocess.DEVNULL, capture_output=True, text=True, timeout=600)

    def local(*args, **kwargs):
        before = len(proxy.inputs)
        result = call("work", *args, **kwargs)
        if result.returncode or len(proxy.inputs) != before:
            raise RuntimeError(f"Local command failed or reached the model: {args[0]} {result.stderr[:300]}")
        return result.stdout

    def tickets():
        return json.loads(local("portfolio", "--json"))["tickets"]

    def run(name, *args, project="gallery"):
        start = len(proxy.inputs)
        started = time.monotonic()
        result = call(*args, project=project)
        duration = round((time.monotonic() - started) * 1000)
        requests = proxy.inputs[start:]
        tools = [tool["function"]["name"] for req in requests
                 for msg in req["messages"] if msg["role"] == "assistant"
                 for tool in msg.get("tool_calls", [])]
        # A call can appear in several later requests. This list records
        # the observed names only. The ledger supplies actual worker counts.
        emit(case=name, exit=result.returncode, requests=len(requests), elapsedMs=duration,
             observedTools=sorted(set(tools)),
             reply=result.stdout.strip()[:650], error=result.stderr.strip()[:300] if result.returncode else None)
        results[name + ".response"] = bool(requests and result.returncode == 0 and result.stdout.strip())
        return result.stdout, requests

    def ask(name, text):
        answer, requests = run(name, "work", *budget, "-p", text)
        results[name + ".plainAnswer"] = not any(marker in answer.lower() for marker in (
            "<pm-home", "<pm-portfolio", "<personal-facts", "<personal-agenda"))
        if name != "dispatch":
            results[name + ".readOnly"] = bool(requests) and all(not q.get("tools") for q in requests)
        return answer, requests

    def receive(name, checks):
        queue = [t for t in tickets() if t["project"] == name and t["state"] == "queued"]
        matched = len(queue) == 1 and queue[0]["acceptanceCriteria"] == checks
        results[name + ".brief"] = matched
        if not matched:
            emit(skipped=name, reason="Missing or unexpected assignment")
            return
        key = queue[0]["id"]
        _, inputs = run(name + ".take", "work", "take", key, *budget, project=name)
        row = next(t for t in tickets() if t["id"] == key)
        receipt = row.get("receipt") or {}
        progress = receipt.get("progress") or {}
        emit(project=name, state=row["state"], lifecycle=receipt.get("lifecycle"), progress=progress)
        results[name + ".accepted"] = (row["state"] == "accepted" and progress.get("checks") == "passed"
                                       and bool(receipt.get("runId")))
        results[name + ".route"] = bool(progress.get("milestones")) == (name == "billing")
        results[name + ".worker"] = any(t["function"]["name"] == "read" for req in inputs
                                        for t in req.get("tools", []))
        if name == "billing" and "exact" in compare:
            results["billing.expectedChecks"] = progress.get("checkResults") == [
                dict(family=family, status="passed")
                for family in ("file_exists", "file_json_valid", "file_json_exact")]

    for project, text in [("gallery", "Album number: 73931"), ("billing", "Bill number: 21086")]:
        git_project(CASES / project, env, text)
        local("link", project, project=project)
    local("-p", "/work personal set 出行 周五的车次是 G5821，上午八点从北站出发。")
    local("-p", "/work agenda add 明天 取返程车票")
    results["localCommands"] = "取返程车票" in local("-p", "/work agenda") and not proxy.inputs
    train = "我周五出行坐哪趟火车？只回答车次、出发时间和车站。"
    answer, _ = ask("train", train)
    results["train.fact"] = "G5821" in answer and "北站" in answer
    answer, _ = ask("agenda", "我的安排 明天。只告诉我待办中的那件事。")
    results["agenda.item"] = "取返程车票" in answer
    start = len(proxy.inputs)
    ask("dispatch", "请派给 gallery，读取 README.md，核对文件存在。唯一验收条件是 file:README.md exists。")
    receive("gallery", ["file:README.md exists"])
    ask("gallery.status", "gallery 进展如何？只根据已有回执说明是否已验收、实际查了什么。不要派工。")
    local("charter", "billing", "--revision", "0", "--goal", "维护账单导入清单",
          "--constraint", "写入 JSON 清单", "--must-not", "不得更改 README.md", project="billing")
    criteria = ["file:manifest.json exists", "file:manifest.json json-valid"]
    if "exact" in compare:
        criteria.append('file:manifest.json json-exact:{"ready":true}')
    flags = [part for check in criteria for part in ("--accept", check)]
    local("dispatch", "billing", '持续维护账单导入流程。第一阶段在当前项目根目录创建 manifest.json 文件，'
          '内容为 {"ready":true}。检查文件存在且格式正确。', *flags)
    receive("billing", criteria)
    manifest = CASES / "billing/manifest.json"
    try:
        value = json.loads(manifest.read_text())
        results["billing.output"] = isinstance(value, dict) and list(value) == ["ready"] and value["ready"] is True
    except (OSError, ValueError):
        results["billing.output"] = False
    results["billing.constraint"] = (CASES / "billing/README.md").read_text() == "Bill number: 21086\n"
    ask("billing.status", "billing 进展如何？根据现有的回执简短汇报验收结果，不要派工。")
    _, switched = ask("switch", "回到 gallery，已经通过验收了吗？不要重复派工。只汇报状态。")
    results["switch.scope"] = "billing" not in json.dumps(switched, ensure_ascii=False)
    results["switch.noExtraOrders"] = len(tickets()) == 2
    answer, agent_inputs = run("agent", "--app", "agent", "--tools", "read", *budget, "-p",
                               "用 read 工具读取当前目录的 README.md，只回复其中的数字。")
    results["agent.read"] = answer.strip() == "73931"
    projects = json.dumps(proxy.inputs[start:], ensure_ascii=False)
    results["privacy"] = "G5821" not in projects and "取返程车票" not in projects
    local("-p", "/work personal set 出行 周五出行改签成了 G3172，晚上七点从南站出发。")
    answer, queries = ask("correction", train)
    results["correction.fact"] = "G3172" in answer and "南站" in answer
    results["correction.scope"] = "G5821" not in json.dumps(queries, ensure_ascii=False) + answer

    # The meeting point exists only in a conversational turn. It is absent
    # from the persisted fact, the follow-up and the project data.
    local("-p", "/work personal set 出行预算 周五的出行预算是 638 元。")
    _, first = ask("topic.first", "私事 出行 我和同伴约好先到东门集合。请只回复已了解。")
    _, project = ask("topic.project", "只读：gallery 检查了什么？")
    answer, last = ask("topic.resume", "私事 出行 我和同伴在哪里集合？只回答地点。")
    thread = json.dumps(first + last, ensure_ascii=False)
    unrelated = json.dumps(project, ensure_ascii=False)
    results["topic.recalled"] = "东门" in answer and "东门" in json.dumps(last, ensure_ascii=False)
    results["topic.scope"] = ("G3172" in thread and "638 元" not in thread
                              and "gallery" not in thread and "billing" not in thread)
    results["topic.projectScope"] = "东门" not in unrelated and "G3172" not in unrelated
    local("-p", "/work personal set 出行 周五的行程取消了。")
    answer, revised = ask("topic.revise", "私事 出行 我周五还要赶火车吗？")
    current = json.dumps(revised, ensure_ascii=False)
    results["topic.invalidated"] = "取消" in current and "东门" not in current and "G3172" not in current
    results["topic.revisionReply"] = "取消" in answer and "东门" not in answer and "G3172" not in answer
    if "read" in compare:
        compare_read_format(agent_inputs)
    if "topic" in compare:
        compare_topic_history(last)
    emit(requests=len(proxy.inputs), checks=results, failed=[k for k, v in results.items() if not v])
    return all(results.values())


if __name__ == "__main__":
    raise SystemExit(launch())
