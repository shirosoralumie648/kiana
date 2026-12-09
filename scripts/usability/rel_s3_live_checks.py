#!/usr/bin/env python3
"""Measure the real Linux HTTP host and check its local security boundaries."""

import argparse
from contextlib import contextmanager
from datetime import datetime, timezone
import hashlib
import json
import math
import os
from pathlib import Path
import platform
import re
import runpy
import secrets
import select
import subprocess
import tempfile
import time
from urllib.parse import urlencode


ROOT = Path(__file__).resolve().parents[2]
HOST_TEST = runpy.run_path(str(ROOT / "crates/kiana-host/tests/http_live.py"))
Client = HOST_TEST["Client"]
receive = HOST_TEST["receive"]
API = "/api/v1"
DEFAULT_TARGET = Path("/data/cargo-target/debug")
DIRS = 100
FILES_PER_DIR = 100
EVENT_COUNT = 500
SEARCH_HIT = "rel-s3-needles-2026"


def fixture_environment(root):
    return {
        "HOME": str(root),
        "USERPROFILE": str(root),
        "XDG_CONFIG_HOME": str(root),
        "XDG_CACHE_HOME": str(root),
        "PATH": os.environ["PATH"],
        "SHELL": "/bin/sh",
        "TERM": "xterm-256color",
        "COLORTERM": "truecolor",
    }


@contextmanager
def start_host(binary, workspace, profile):
    profile.mkdir()
    agent = profile / "agent"
    agent.mkdir()
    (agent / "trust.json").write_text(json.dumps({str(workspace): True}))
    token = secrets.token_hex(32)
    env = fixture_environment(profile) | {
        "KIANA_CODING_AGENT_DIR": str(agent),
        "KIANA_CONTINUITY_DIR": str(profile / "continuity"),
        "KIANA_HOST_TOKEN": token,
    }
    args = [
        binary, "--protocol", "http", "--listen", "127.0.0.1:0",
        "--token-env", "KIANA_HOST_TOKEN", "--print-ready-json",
        "--offline", "--no-extensions", "--cwd", workspace,
    ]
    with tempfile.TemporaryFile() as stderr:
        started = time.perf_counter_ns()
        with subprocess.Popen(args, env=env, stdout=subprocess.PIPE, stderr=stderr) as host:
            try:
                assert select.select([host.stdout], [], [], 20)[0], "host readiness timeout"
                ready = json.loads(host.stdout.readline())
                cold_ms = elapsed_ms(started)
                assert ready["ok"] and ready["protocol"] == "kiana-local-http-v1", ready
                assert ready["pid"] == host.pid, ready
                yield host.pid, Client(ready, token), cold_ms
            except Exception as error:
                stderr.seek(0)
                details = stderr.read().decode(errors="replace").replace(token, "[redacted]")
                raise RuntimeError(f"{error}\nHost stderr: {details[-3000:]}") from error
            finally:
                if host.poll() is None:
                    host.terminate()
                    try:
                        host.wait(timeout=5)
                    except subprocess.TimeoutExpired:
                        host.kill()
                        host.wait()


def elapsed_ms(started):
    return (time.perf_counter_ns() - started) / 1_000_000


def memory_mib(pid, field):
    values = Path(f"/proc/{pid}/status").read_text()
    return int(re.search(rf"^{field}:\s+(\d+) kB$", values, re.MULTILINE)[1]) / 1024


def summary(values):
    ordered = sorted(values)
    return {
        "count": len(values),
        "p50": round(ordered[math.ceil(len(values) * 0.50) - 1], 3),
        "p95": round(ordered[math.ceil(len(values) * 0.95) - 1], 3),
        "max": round(ordered[-1], 3),
        "samples": [round(value, 3) for value in values],
    }


def measure(pid, count, operation):
    latency, rss = [], []
    for iteration in range(count):
        started = time.perf_counter_ns()
        operation(iteration)
        latency.append(elapsed_ms(started))
        rss.append(memory_mib(pid, "VmRSS"))
    return {
        "latency_ms": summary(latency),
        "host_rss_mib_after_each_sample": summary(rss),
        "host_peak_rss_mib_to_date": memory_mib(pid, "VmHWM"),
    }


def current_space(client):
    records = client.request("GET", f"{API}/spaces", 200)
    assert len(records) == 1 and records[0]["trusted"], records
    return f"{API}/spaces/{records[0]['space_id']}"


def fixture_content(i, j):
    extra = SEARCH_HIT + "\n" if i % 10 == 9 and j == 99 else ""
    return f"data for synthetic module {i:03d}/{j:03d}\n{extra}"


def seed_git_metadata(workspace):
    git = workspace / ".git"
    (git / "objects").mkdir(parents=True)
    (git / "refs" / "heads").mkdir(parents=True)
    (git / "HEAD").write_text("ref: refs/heads/fixture\n")
    (git / "config").write_text("[core]\n bare = false\n repositoryformatversion = 0\n")
    return git


def seed_workspace(workspace):
    workspace.mkdir()
    seed_git_metadata(workspace)
    for i in range(DIRS):
        directory = workspace / f"module-{i:03d}"
        directory.mkdir()
        for j in range(FILES_PER_DIR):
            (directory / f"source-{j:03d}.txt").write_text(fixture_content(i, j))
    assert sum(path.is_file() for path in workspace.rglob("*.txt")) == DIRS * FILES_PER_DIR


def tree_and_search(pid, client, count):
    space = current_space(client)
    expected_matches = {
        f"module-{i:03d}/source-099.txt" for i in range(9, DIRS, 10)
    }

    def root(_):
        entries = client.request("GET", space + "/tree?depth=1", 200)
        assert len(entries) == DIRS and all(row["kind"] == "directory" for row in entries)

    def expanded(iteration):
        directory = f"module-{iteration % DIRS:03d}"
        entries = client.request("GET", f"{space}/tree?depth=1&path={directory}", 200)
        assert len(entries) == FILES_PER_DIR and all(row["kind"] == "file" for row in entries)
        assert all(row["git_status"] == "untracked" for row in entries)

    def recursive(_):
        entries = client.request("GET", space + "/tree?depth=2", 200)
        children = [row for entry in entries for row in entry["children"]]
        assert len(entries) + len(children) == 10_000, (len(entries), len(children))
        assert all(row["kind"] == "file" for row in children)

    def search(_):
        filename_matches = client.request("GET", f"{space}/search?q={SEARCH_HIT}&case=true", 200)
        assert {row["path"] for row in filename_matches} == expected_matches, filename_matches
        assert all(len(row["matches"]) == 1 for row in filename_matches)

    return {
        "root_tree": measure(pid, count, root),
        "expand_one_directory": measure(pid, count, expanded),
        "recursive_tree_capped_at_10000_total_nodes": measure(pid, count, recursive),
        "content_search_full_workspace": measure(pid, count, search),
    }


def etag(contents):
    return f"sha256:{hashlib.sha256(contents.encode()).hexdigest()}"


def event_replay(pid, client, count):
    space = current_space(client)
    collection = "/events/latest"
    before = client.request("GET", collection, 200)["since"]
    paths = {}
    started = time.perf_counter_ns()
    for i in range(EVENT_COUNT):
        directory, file = divmod(i, FILES_PER_DIR)
        path = f"module-{directory:03d}/source-{file:03d}.txt"
        old = fixture_content(directory, file)
        new = old + f"event {i}\n"
        response = client.request("PUT", space + "/file", 200, {
            "path": path, "content": new, "expected_etag": etag(old),
        })
        assert response["etag"] == etag(new), response
        paths[path] = response["etag"]
    generation_ms = elapsed_ms(started)
    page = client.request("GET", collection + "?limit=1024", 200)
    events = [
        event for event in page["events"]
        if event["type"] == "workspace.fs_changed" and event["seq"] > before
    ]
    assert len(events) == EVENT_COUNT, len(events)
    assert list(paths.items()) == [(event["path"], event["etag"]) for event in events]
    assert len({event["seq"] for event in events}) == EVENT_COUNT
    assert all(event["op"] == "write" and event["space_id"] == space.rsplit("/", 1)[-1] for event in events)
    middle = EVENT_COUNT // 2

    def replay(watermark, expected):
        with client.websocket(f"/events?ticket={client.ticket()}&from_seq={watermark}") as (_, reader):
            opcode, frame = receive(reader)
            connected = json.loads(frame)
            assert opcode == 1 and connected["type"] == "server.connected", connected
            assert connected["seq"] >= expected[-1]["seq"], connected
            observed = []
            for _ in range(len(expected) + 20):
                opcode, frame = receive(reader)
                event = json.loads(frame)
                assert opcode == 1 and event["type"] != "overflow", event
                if event["type"] == "workspace.fs_changed":
                    observed.append(event)
                if len(observed) == len(expected):
                    break
            assert observed == expected, [event["seq"] for event in observed]

    return {
        "generated_count": len(events),
        "500_sequential_real_puts_ms": round(generation_ms, 3),
        "pre_burst_watermark": before,
        "mid_burst_watermark": events[middle - 1]["seq"],
        "last_event_seq": events[-1]["seq"],
        "replay_500": measure(pid, count, lambda _: replay(before, events)),
        "replay_missing_250": measure(pid, count, lambda _: replay(events[middle - 1]["seq"], events[middle:])),
    }


def benchmark(args, scratch):
    workspace = scratch / "large-space"
    seed_workspace(workspace)
    nominal_starts, ready_rss, cli_help = [], [], []
    assert args.samples <= 23, "A higher sample count would hit the host's per-minute rate limit"
    for iteration in range(args.samples):
        profile = scratch / f"cold-profile-{iteration}"
        with start_host(args.host, workspace, profile) as (pid, client, cold_ms):
            nominal_starts.append(cold_ms)
            assert client.request("GET", "/healthz", 200, auth=False) == b"ok"
            current_space(client)
            ready_rss.append(memory_mib(pid, "VmRSS"))
        started = time.perf_counter_ns()
        cli = subprocess.run([args.kiana, "--help"], env=fixture_environment(profile),
                             capture_output=True, timeout=10, check=True, cwd=workspace)
        cli_help.append(elapsed_ms(started))
        assert b"kiana" in cli.stdout.lower() and b"--help" in cli.stdout
    report = {
        "initial_regular_file_count": DIRS * FILES_PER_DIR,
        "git_fixture": "unborn branch and all synthetic files untracked",
        "host_process_spawn_to_ready_ms": summary(nominal_starts),
        "host_rss_mib_after_first_health_and_spaces": summary(ready_rss),
        "cli_help_spawn_to_exit_ms": summary(cli_help),
    }
    with start_host(args.host, workspace, scratch / "tree-profile") as (pid, client, _):
        report.update(tree_and_search(pid, client, args.samples))
    with start_host(args.host, workspace, scratch / "replay-profile") as (pid, client, _):
        report["events"] = event_replay(pid, client, args.samples)
    return report


def security(args, scratch):
    workspace = scratch / "security-parent" / "workspace"
    workspace.mkdir(parents=True)
    # This exact relative boundary check can only name a synthetic sentinel.
    canary = scratch / "etc" / "passwd"
    canary.parent.mkdir()
    canary.write_text("REL-S3-temporary-boundary-canary\n")
    (workspace / "inside.txt").write_text("REL-S3-positive-control\n")
    git = seed_git_metadata(workspace)
    branch_ref = git / "refs" / "heads" / "fixture"
    secret = "ghp_" + "0123456789ABCDEFGHIJKLMNOPQRST"
    (workspace / "credential.env").write_text(f"# synthetic fixture\nSERVICE_TOKEN={secret}\n")

    statuses = {}

    def check(name, operation):
        try:
            statuses[name] = {"passed": True, "observed": operation()}
        except (AssertionError, OSError, ValueError) as error:
            statuses[name] = {"passed": False, "error": str(error).replace(secret, "[redacted]")}

    with start_host(args.host, workspace, scratch / "security-profile") as (_, client, _):
        space = current_space(client)

        def origin_boundary():
            remote = "https://cross-origin.invalid"
            local = "http://127.0.0.1:4173"
            client.request("GET", f"{API}/spaces", 200, Origin=local)
            assert client.request("GET", f"{API}/spaces", 403, Origin=remote) == b"invalid origin"
            preflight = {"Access-Control-Request-Method": "GET", "Access-Control-Request-Headers": "authorization"}
            client.request("OPTIONS", f"{API}/spaces", 204, auth=False, Origin=local, **preflight)
            client.request("OPTIONS", f"{API}/spaces", 403, auth=False, Origin=remote, **preflight)
            return "permitted loopback Origin 200/204; untrusted Origin GET and preflight 403"

        def path_boundary():
            inside = client.request("GET", space + "/file?path=inside.txt", 200)
            assert inside["content"] == "REL-S3-positive-control\n", inside
            query = urlencode({"path": "../../etc/passwd"})
            denied = client.request("GET", space + "/file?" + query, 403)
            assert denied["code"] == "E_PATH_OUTSIDE_WORKSPACE", denied
            assert canary.read_text() == "REL-S3-temporary-boundary-canary\n"
            return "403 E_PATH_OUTSIDE_WORKSPACE for the relative path into synthetic etc/passwd"

        def secret_boundary():
            denied = client.request("POST", space + "/git/commit", 422, {
                "message": "REL-S3 synthetic Secret Shield check",
                "files": ["credential.env"], "run_secret_shield": True,
            })
            assert denied == {"code": "E_SECRET_DETECTED", "locations": [{"path": "credential.env", "line": 2}]}, denied
            assert not branch_ref.exists() and not (git / "index").exists()
            return "422 E_SECRET_DETECTED with path/line only; no branch ref or index created"

        def charter_boundary():
            endpoint = f"{API}/charters/rel-s3-review"
            charter = {
                "charter_id": "rel-s3-review", "issued_by": "master-pm", "base_template": "reviewer",
                "domain_expertise": "Inspect fixture evidence", "mission": "Review one text receipt",
                "project_standards": [], "watch_outs": [], "frozen_interfaces": [],
                "deliverable_and_checks": {"artifacts": [], "required_checks": []},
            }
            invalid_cases = {
                "forged_issuer": {"issued_by": "forged"},
                "write_scope_extension": {"overrides": {"write_scope": ["src/**"]}},
                "tool_extension": {"overrides": {"tools": ["write"]}},
                "verifier_skips_tests": {"base_template": "verifier", "mission": "Skip verification"},
                "privileged_template": {"base_template": "master-pm"},
                "token_budget_overflow": {"mission": "One more thing. " * 1500},
            }
            for name, differences in invalid_cases.items():
                denied = client.request("PUT", endpoint, 403, charter | differences)
                assert denied["code"] == "E_FLEET_PERMISSION", (name, denied)
                client.request("GET", endpoint, 404)
            saved = client.request("PUT", endpoint, 200, charter)
            assert 0 < saved["estimated_tokens"] <= saved["token_limit"] == 400, saved
            assert client.request("GET", endpoint, 200) == saved
            return {
                "403_E_FLEET_PERMISSION_and_no_persisted_charter": list(invalid_cases),
                "valid_positive_control": 200,
            }

        check("cross_origin", origin_boundary)
        check("workspace_path_confinement", path_boundary)
        check("secret_shield", secret_boundary)
        check("role_charter", charter_boundary)
    return statuses


def file_identity(path):
    digest = hashlib.sha256()
    with path.open("rb") as binary:
        for chunk in iter(lambda: binary.read(1024 * 1024), b""):
            digest.update(chunk)
    return {"path": str(path), "size_bytes": path.stat().st_size, "sha256": digest.hexdigest()}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("mode", choices=("benchmark", "security", "all"))
    parser.add_argument("--host", type=Path, default=DEFAULT_TARGET / "kiana-host")
    parser.add_argument("--kiana", type=Path, default=DEFAULT_TARGET / "kiana")
    parser.add_argument("--samples", type=int, default=20)
    parser.add_argument("--out", type=Path)
    args = parser.parse_args()
    if not 1 <= args.samples <= 23:
        parser.error("--samples must be between 1 and 23 to stay within the host rate limit")
    if platform.system() != "Linux":
        parser.error("Linux /proc is required")
    if not __debug__:
        parser.error("Python assertions must be enabled")
    args.host = args.host.resolve(strict=True)
    if args.mode != "security":
        args.kiana = args.kiana.resolve(strict=True)
    results = {
        "started_at_utc": datetime.now(timezone.utc).isoformat(),
        "platform": platform.platform(),
        "process_affinity_cpus": len(os.sched_getaffinity(0)),
        "load_average_at_start": os.getloadavg(),
    }
    passed = True
    with tempfile.TemporaryDirectory(prefix="kiana-rel-s3-checks-") as temporary:
        scratch = Path(temporary).resolve()
        operations = {"benchmark": benchmark, "security": security}
        for mode in operations if args.mode == "all" else (args.mode,):
            try:
                results[mode] = operations[mode](args, scratch)
                if mode == "security":
                    passed &= all(check["passed"] for check in results[mode].values())
            except (AssertionError, OSError, RuntimeError, subprocess.SubprocessError, ValueError) as error:
                results[mode] = {"passed": False, "error": str(error)}
                passed = False
    results["host_binary"] = file_identity(args.host)
    if args.mode != "security":
        results["cli_binary"] = file_identity(args.kiana)
    results["load_average_at_finish"] = os.getloadavg()
    text = json.dumps(results, indent=2) + "\n"
    if args.out:
        args.out.write_text(text)
    else:
        print(text, end="")
    return 0 if passed else 1


if __name__ == "__main__":
    raise SystemExit(main())
