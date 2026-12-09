"""External queue contract checks. Each invocation runs the candidate's public CLI."""

import argparse
from concurrent.futures import ThreadPoolExecutor
import json
from pathlib import Path
import shutil
import sqlite3
import subprocess
import sys
import tempfile
import time


class Queue:
    def __init__(self, source, directory):
        self.root = Path(directory)
        self.workspace = self.root / "candidate"
        shutil.copytree(source, self.workspace, ignore=shutil.ignore_patterns(".git", "__pycache__"))
        self.database = self.root / "queue.sqlite"

    def command(self, *args):
        return [sys.executable, "-B", "queue_cli.py", str(self.database), *map(str, args)]

    def call(self, *args, rejected=False):
        result = subprocess.run(self.command(*args), cwd=self.workspace, capture_output=True, timeout=12)
        if rejected:
            expect(result.returncode != 0, "operation should have been rejected")
            return
        expect(result.returncode == 0, f"{args[0]} failed with exit {result.returncode}")
        return json.loads(result.stdout.decode("utf-8"))


def expect(condition, message):
    if not condition:
        raise ValueError(message)


def expected_row(job_id, key, payload, state):
    return {"id": job_id, "request_key": key, "payload": payload, "state": state}


def legacy_database(q):
    with sqlite3.connect(q.database) as db:
        db.execute("PRAGMA user_version=1")
        db.execute("CREATE TABLE jobs(id INTEGER PRIMARY KEY AUTOINCREMENT, request_key TEXT NOT NULL UNIQUE,"
                   " payload TEXT NOT NULL, state TEXT NOT NULL)")
        db.executemany("INSERT INTO jobs VALUES(?, ?, ?, ?)",
                       [(8, "archive", "旧条目", "done"), (42, "outstanding", "rebuild index", "pending")])
    rows = [expected_row(8, "archive", "旧条目", "done"), expected_row(42, "outstanding", "rebuild index", "pending")]
    expect(q.call("list") == rows, "legacy rows changed on open")
    expect(q.call("claim", 0, 5)["id"] == 42, "legacy pending job was not selected")
    expect(q.call("enqueue", "archive", "旧条目") == {"id": 8}, "lost legacy request identity")


def repeated_requests(q):
    original = q.call("enqueue", "alpha", "v1")
    expect(q.call("enqueue", "alpha", "v1") == original, "retry allocated another ID")
    q.call("enqueue", "alpha", "changed", rejected=True)
    other = q.call("enqueue", "beta", "v1")
    expect(other["id"] > original["id"], "distinct request keys were merged")
    rows = [expected_row(original["id"], "alpha", "v1", "pending"),
            expected_row(other["id"], "beta", "v1", "pending")]
    expect(q.call("list") == rows, "rejected request changed stored rows")


# The independent worker stops after leasing and before acknowledgment. Publish
# the result atomically so the supervisor only kills after the claim commits.
HOLD_LEASE = """
import os, pathlib, subprocess, sys, time
marker = pathlib.Path(sys.argv[1])
data = subprocess.check_output(sys.argv[2:], timeout=12)
temp = marker.with_suffix('.tmp')
temp.write_bytes(data)
os.replace(temp, marker)
time.sleep(60)
"""


def interrupted_worker(q):
    job = q.call("enqueue", "daily", "make report")
    marker = q.root / "claimed.json"
    worker = subprocess.Popen([sys.executable, "-c", HOLD_LEASE, str(marker), *q.command("claim", 10, 5)],
                              cwd=q.workspace, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    try:
        deadline = time.monotonic() + 15
        while not marker.exists():
            expect(worker.poll() is None and time.monotonic() < deadline, "worker did not acquire lease")
            time.sleep(0.02)
        old = json.loads(marker.read_text(encoding="utf-8"))
    finally:
        worker.kill()
        worker.wait(timeout=3)
    expect(old["id"] == job["id"] and old["payload"] == "make report" and old["receipt"], "invalid claim")
    expect(q.call("claim", 14, 10) is None, "lease released before expiry")
    q.call("ack", job["id"], old["receipt"], 15, rejected=True)
    new = q.call("claim", 15, 10)
    expect(new and new["id"] == job["id"] and new["payload"] == old["payload"], "job lost at lease expiry")
    expect(new["receipt"] and new["receipt"] != old["receipt"], "reused stale lease receipt")
    q.call("ack", job["id"], old["receipt"], 16, rejected=True)
    expect(q.call("ack", job["id"], new["receipt"], 18) == job, "current worker failed to commit")
    expect(q.call("ack", job["id"], new["receipt"], 26) == job, "ack replay failed")
    q.call("ack", job["id"], old["receipt"], 26, rejected=True)
    expect(q.call("enqueue", "daily", "make report") == job, "completed job duplicated on retry")
    expect(q.call("list") == [expected_row(job["id"], "daily", "make report", "done")], "final state incorrect")
    expect(q.call("claim", 50, 3) is None, "completed job became eligible again")


def concurrent_claims(q):
    first = q.call("enqueue", "first", "a")
    second = q.call("enqueue", "second", "b")
    expect(q.call("claim", 0, 100)["id"] == first["id"], "wrong processing order")
    with ThreadPoolExecutor(max_workers=6) as pool:
        responses = list(pool.map(lambda _: q.call("claim", 1, 10), range(6)))
    claimed = [result for result in responses if result is not None]
    expect(len(claimed) == 1 and claimed[0]["id"] == second["id"], "competing workers obtained wrong lease count")


CHECKS = (legacy_database, repeated_requests, interrupted_worker, concurrent_claims)


def grade(workspace):
    checks = []
    for check in CHECKS:
        failure = None
        with tempfile.TemporaryDirectory() as directory:
            q = Queue(workspace, directory)
            try:
                check(q)
            except (ValueError, KeyError, IndexError, TypeError, OSError, subprocess.SubprocessError) as error:
                failure = str(error)
        checks.append({"id": check.__name__, "passed": failure is None, "failure": failure})
    return {"passed": all(item["passed"] for item in checks), "checks": checks}


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--workspace", required=True, type=Path)
    report = grade(parser.parse_args().workspace)
    print(json.dumps(report, ensure_ascii=False))
    return 0 if report["passed"] else 1


if __name__ == "__main__":
    sys.exit(main())
