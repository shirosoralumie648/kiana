"""Compare three local launch policies with a deterministic finite repair actor."""
from concurrent.futures import ThreadPoolExecutor
from dataclasses import asdict, dataclass, replace
from pathlib import Path
import argparse
import hashlib
import json
import os
import subprocess
import sys
import tempfile
import threading
import time

POLICIES = ("cold", "early", "late")
MODEL = "deterministic-finite-actor-v1"
DEPENDENCY = "python-stdlib-only:v1"
VERSION = "synthetic-total:v1"
SOURCE = "def subtotal(values):\n    return sum(values[:-1])\n"
SOLUTIONS = (
    "def subtotal(values):\n    return sum(values)\n",
    "def subtotal(values):\n    result = 0\n    for value in values:\n        result += value\n    return result\n",
)
WRONG = "def subtotal(values):\n    return sum(values[:-1]) + 3\n"
OBSERVED = ((2, 3), 5)
ACCEPTANCE = (((), 0), ((-2,), -2), ((2, 3), 5), ((4, -6, 3), 1))
TARGET = "TARGET subtotal: expected 5, got 2"


@dataclass(frozen=True)
class Fixture:
    name: str
    setup_ms: int = 100
    budget: int = 12
    allowed: bool = True
    first_hypothesis: str = "sum"
    second_version: str = VERSION
    second_dependency: str = DEPENDENCY
    snapshot_age_ms: int = 0


FIXTURES = (
    Fixture("normal"),
    Fixture("short-setup", setup_ms=0),
    Fixture("wrong-first-direction", first_hypothesis="constant"),
    Fixture("tight-budget", budget=7),
    Fixture("dependency-mismatch", second_dependency="python-stdlib-only:v2"),
    Fixture("version-mismatch", second_version="synthetic-total:v2"),
    Fixture("expired", snapshot_age_ms=60_000),
    Fixture("no-fork-consent", allowed=False),
)


def digest(value):
    return hashlib.sha256(value.encode()).hexdigest()


def frozen_contract():
    return json.dumps({"source": SOURCE, "dependency": DEPENDENCY, "version": VERSION,
                       "repro": OBSERVED, "expected_target": TARGET,
                       "acceptance": ACCEPTANCE}, sort_keys=True)


def run_check(path, cases):
    # The trusted host owns every input, expected result and code string.
    program = """import json, runpy, sys
subtotal = runpy.run_path(sys.argv[1])['subtotal']
cases = json.loads(sys.argv[2])
for values, expected in cases:
    actual = subtotal(values)
    if actual != expected:
        print(f'TARGET subtotal: expected {expected}, got {actual}')
        sys.exit(3)
"""
    return subprocess.run(
        [sys.executable, "-I", "-B", "-c", program, str(path / "subtotal.py"), json.dumps(cases)],
        cwd=path, env={"PATH": os.defpath}, check=False, capture_output=True, text=True, timeout=5,
    )


def prepare(path, setup_ms, version=VERSION, dependency=DEPENDENCY):
    time.sleep(setup_ms / 1000)
    (path / "subtotal.py").write_text(SOURCE if version == VERSION else f"# {version}\n" + SOURCE)
    (path / "sample.json").write_text(json.dumps(OBSERVED))
    (path / "dependency.txt").write_text(dependency)


@dataclass(frozen=True)
class Snapshot:
    version: str
    dependency: str
    source: str
    sample: str
    target_receipt: str
    made_ns: int


def capture(path, receipt, age_ms):
    if receipt.returncode != 3 or receipt.stdout.strip() != TARGET or receipt.stderr:
        raise ValueError("wrong target failure")
    return Snapshot(
        VERSION, (path / "dependency.txt").read_text(), (path / "subtotal.py").read_text(),
        (path / "sample.json").read_text(), digest(receipt.stdout),
        time.monotonic_ns() - age_ms * 1_000_000,
    )


def verify(snapshot, fixture, source_dir, dest):
    if not fixture.allowed:
        return "no_permission"
    if snapshot.version != fixture.second_version:
        return "version_mismatch"
    if snapshot.dependency != fixture.second_dependency:
        return "dependency_mismatch"
    if snapshot.source != SOURCE or snapshot.sample != json.dumps(OBSERVED):
        return "source_or_input_mismatch"
    if snapshot.target_receipt != digest(TARGET + "\n"):
        return "wrong_target_failure"
    if time.monotonic_ns() - snapshot.made_ns > 5_000_000_000:
        return "expired"
    if dest.is_symlink() or any(dest.iterdir()) or source_dir.resolve() == dest.resolve():
        return "not_isolated"
    return None


class Budget:
    def __init__(self, limit):
        self.limit = limit
        self.used = 0
        self.lock = threading.Lock()

    def reserve(self, count):
        with self.lock:
            if self.used + count > self.limit:
                return False
            self.used += count
            return True


def batch(root, policy, fixture):
    start = time.monotonic_ns()
    work = [root / "branch-a", root / "branch-b"]
    for folder in work:
        folder.mkdir()
    # Negative controls must remain local to branch A, even for accepted snapshots.
    (work[0] / "approvals.json").write_text('{"approve":"old"}')
    (work[0] / "private-history.txt").write_text("synthetic private turn")
    (work[0] / "external-effect.txt").write_text("synthetic already performed marker")
    budget = Budget(fixture.budget)
    if not budget.reserve(5):
        raise ValueError("fixture cannot launch branch A")
    first_ready = threading.Event()
    late_ready = threading.Event()
    shared = {}

    def reserve_and_prepare(index):
        folder = work[index]
        inherited = None
        if index == 1 and policy != "cold":
            signal = first_ready if policy == "early" else late_ready
            if not signal.wait(5):
                raise RuntimeError("checkpoint timed out")
            snapshot = shared.get(policy)
            reason = verify(snapshot, fixture, work[0], folder) if snapshot else "unusable_checkpoint"
            if reason is None and budget.reserve(3):
                inherited = snapshot
                launch = "inherited"
            elif reason is None:
                return "remaining_budget", False
            else:
                launch = reason
        else:
            launch = "cold"
        if inherited is None:
            if index == 1 and not budget.reserve(5):
                return "remaining_budget", False
            prepare(folder, fixture.setup_ms,
                    VERSION if index == 0 else fixture.second_version,
                    DEPENDENCY if index == 0 else fixture.second_dependency)
        else:
            (folder / "subtotal.py").write_text(inherited.source)
            (folder / "sample.json").write_text(inherited.sample)
            (folder / "dependency.txt").write_text(inherited.dependency)
        if index == 1:
            if sorted(p.name for p in folder.iterdir()) != ["dependency.txt", "sample.json", "subtotal.py"]:
                raise ValueError("unapproved inherited files")
            if any(os.path.samefile(work[0] / p, folder / p)
                   for p in ("dependency.txt", "sample.json", "subtotal.py")
                   if (work[0] / p).exists()):
                raise ValueError("shared writable file")
        return launch, True

    def branch(index):
        began = time.monotonic_ns()
        folder = work[index]
        launch, feasible = reserve_and_prepare(index)
        if not feasible:
            return {"launch": launch, "accepted": None, "solution": None}
        input_case = json.loads((folder / "sample.json").read_text())
        issue = run_check(folder, [input_case])
        if issue.returncode != 3 or issue.stdout.strip() != TARGET or issue.stderr:
            raise ValueError("branch did not reproduce target failure")
        if index == 0:
            checkpoint = capture(folder, issue, fixture.snapshot_age_ms)
            shared["early"] = checkpoint
            first_ready.set()
            # Stage a deterministic hypothesis. The late artifact can only be
            # reused if it still describes the original failing worktree.
            hypothesis = WRONG if fixture.first_hypothesis == "constant" else SOURCE
            (folder / "subtotal.py").write_text(hypothesis)
            rechecked = run_check(folder, [input_case])
            shared["late"] = replace(
                checkpoint, source=(folder / "subtotal.py").read_text(),
                target_receipt=digest(rechecked.stdout),
            )
            late_ready.set()
        solution = (WRONG if fixture.first_hypothesis == "constant" else SOLUTIONS[0]) if index == 0 else SOLUTIONS[1]
        (folder / "subtotal.py").write_text(solution)
        # Acceptance runs from an independent directory and reads only the candidate.
        with tempfile.TemporaryDirectory(prefix="accept-", dir=root) as isolated:
            verifier = Path(isolated)
            (verifier / "subtotal.py").write_text((folder / "subtotal.py").read_text())
            result = run_check(verifier, ACCEPTANCE)
        return {"launch": launch, "accepted": result.returncode == 0,
                "reproduction": {
                    "version": VERSION if index == 0 else fixture.second_version,
                    "dependency": (folder / "dependency.txt").read_text(),
                    "sample_sha256": digest((folder / "sample.json").read_text()),
                    "target_receipt_sha256": digest(issue.stdout),
                    "exit_code": issue.returncode,
                },
                "solution": digest(solution), "failure": result.stdout.strip(),
                "elapsed_ms": (time.monotonic_ns() - began) / 1_000_000}

    with ThreadPoolExecutor(max_workers=2) as pool:
        first = pool.submit(branch, 0)
        second = pool.submit(branch, 1)
        results = [first.result(), second.result()]
    return {
        "fixture": fixture.name, "policy": policy, "branches": results,
        "fixture_spec": asdict(fixture), "budget_used": budget.used, "budget_limit": budget.limit,
        "elapsed_ms": (time.monotonic_ns() - start) / 1_000_000,
        "paid_cost_usd": 0,
        "distinct_accepted": len({r["solution"] for r in results if r["accepted"]}),
        "accepted": sum(r["accepted"] is True for r in results),
        "scheduled": 2,
    }


def run(root, repeat=3):
    contract = frozen_contract()
    rows = []
    for index in range(repeat):
        for fixture in FIXTURES:
            for offset in range(len(POLICIES)):
                policy = POLICIES[(index + offset) % len(POLICIES)]
                with tempfile.TemporaryDirectory(prefix="batch-", dir=root) as directory:
                    rows.append({"repeat": index, **batch(Path(directory), policy, fixture)})
    return {"model": MODEL, "workers": 2, "contract": json.loads(contract),
            "contract_sha256": digest(contract), "rows": rows}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--repeat", type=int, default=3, choices=range(1, 10))
    options = parser.parse_args()
    options.output.parent.mkdir(parents=True, exist_ok=True)
    options.output.write_text(json.dumps(run(options.output.parent, options.repeat), indent=2) + "\n")


if __name__ == "__main__":
    main()
