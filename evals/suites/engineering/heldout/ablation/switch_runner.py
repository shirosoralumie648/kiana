"""Execute one already claimed, preregistered Kiana switch cell for the shared scheduler."""
import builtins
import hashlib
import json
import os
from pathlib import Path
import time
from types import ModuleType

from arms import ARMS, PLAIN, configure, settings


PRIMARY = Path("runs/work-switch-formal-high-dec01-a/runner")
ORDERS = {"serial": ["a-start", "final", "b-done"], "switch": ["a-start", "b-done", "final"]}


def sha(data):
    return hashlib.sha256(data).hexdigest()


def require(ok, reason):
    if not ok:
        raise ValueError(reason)


def frozen_driver(root, hashes, native):
    """Load the archived strict driver privately, even if another track imported homonyms."""
    loaded = {"native_work": native}

    def archive_import(name, globals=None, locals=None, fromlist=(), level=0):
        if level == 0 and "tools/" + name + ".py" in hashes:
            return load(name)
        return builtins.__import__(name, globals, locals, fromlist, level)

    def load(name):
        if name not in loaded:
            rel = "tools/" + name + ".py"
            path = root / rel
            source = path.read_bytes()
            require(sha(source) == hashes[rel], f"frozen switch helper changed: {rel}")
            module = ModuleType(name)
            module.__file__ = str(path)
            module.__dict__["__builtins__"] = {**vars(builtins), "__import__": archive_import}
            loaded[name] = module
            exec(compile(source, str(path), "exec"), module.__dict__)
        return loaded[name]

    return load("run_native_switch")


def prepare(cell, fixture, context, trial_dir):
    reg = context.registration
    matches = [r for r in reg["ledger"]["trials"] if r["trial_id"] == cell["trial_id"]]
    require(matches == [cell] and cell["product"] == "kiana" and cell["track"] == "switch"
            and cell["arm"] in ARMS["switch"], "unknown or changed registered switch identity")
    require(cell["result_dir"] == "switch/" + cell["trial_id"] and
            trial_dir.resolve() == (context.data_root / reg["result_root"] / cell["result_dir"]).resolve(),
            "output differs from registered cell")
    require(fixture == reg["fixtures"]["switch"][cell["task"]], "unregistered switch fixture")
    require((context.image, context.network, context.base_url, context.binary_sha256) ==
            (reg["image_id"], reg["network"], reg["gateway"], reg["actor_cli"]["expected_sha256"]),
            "runtime differs from registration")
    native_path = Path(context.native.__file__)
    require(sha(native_path.read_bytes()) == reg["helpers"]["common_native_work_sha256"],
            "common native transport changed")
    require(reg["arms"][cell["arm"]] == settings(cell["arm"]) and reg["actor_effort"] == "high",
            "unregistered arm configuration")
    drivers = reg["helpers"]["switch_primary"]
    require(sha(context.native.MODEL_CATALOG.read_bytes()) == drivers["adapters/harbor/gateway_models.json"]
            and context.native.gateway_profile(cell["model"])["model"] == reg["providers"][cell["model"]],
            "registered provider profile changed")
    driver = frozen_driver(context.data_root / PRIMARY, drivers, context.native)
    clock = reg["wall_clock"]["switch"]
    require(clock["checkpoint_policy"] == "strict" and clock["seconds"] == 900 and
            {k: list(v) for k, v in driver.ORDERS.items()} == clock["orders"] == ORDERS,
            "strict checkpoint protocol or deadline changed")
    suite = context.data_root / fixture["path"]
    require(driver.task_sha256(suite) == fixture["sha256"], "switch fixture contents changed")
    source = (suite / "task.json").read_bytes()
    task = json.loads(source)
    require(sha(source) == fixture["events_sha256"] and task["id"] == cell["task"] and
            sha((suite / "grader.py").read_bytes()) == fixture["grader_sha256"], "event or grader changed")
    seed = suite / task["workspace"]
    require(driver.task_sha256(seed) == fixture["workspace_sha256"] and
            not any(p.is_symlink() for p in seed.rglob("*")), "switch seed changed")
    tag = reg["wiretap_tag_template"].format(trial_id=cell["trial_id"])
    require(tag == "kiana__" + cell["trial_id"], "unregistered wiretap tag")
    require((trial_dir / "dispatch.json").is_file(), "shared dispatch claim required")
    require(not os.path.lexists(context.trace_root / tag), "prior tagged gateway evidence")
    for name in ("receipt.json", "strict-receipt.json", "actor", "switch-events.jsonl"):
        require(not os.path.lexists(trial_dir / name), "switch attempt already has evidence")
    return driver, task, seed, suite, driver.freeze_updates(suite, task), tag


class Journal:
    """Observe calls on either side of the unmodified controller, including interrupted calls."""
    def __init__(self, stream):
        self.stream = stream
        self.rows = []

    def write(self, row):
        row["unix"] = time.time()
        self.stream.write(json.dumps(row, ensure_ascii=False, allow_nan=False) + "\n")
        self.stream.flush()
        self.rows.append(row)

    def attach(self, trial, task, condition, arm):
        native_invoke = trial.client.invoke

        def invoke(argv, stdin):
            self.write({"kind": "cli", "state": "started", "argv": argv})
            try:
                result = native_invoke(argv, stdin)
            except BaseException as error:
                self.write({"kind": "cli", "state": "interrupted", "error_type": type(error).__name__})
                raise
            self.write({"kind": "cli", "state": "returned", "exit_code": result.returncode})
            return result

        trial.client.invoke = invoke
        configure(trial, "switch", arm)
        native_turn, grade = trial.client.turn, trial.grade
        phases = {p["id"]: p for p in task["phases"]}
        order = iter(ORDERS[condition])

        def turn(prompt, *, work):
            event = next(order)
            phase = phases[event]
            require(prompt == phase["prompt"] and work == phase["work"], "unexpected strict event")
            fields = {"kind": "turn", "event": event, "work": work}
            self.write({**fields, "state": "started", "prompt_sha256": sha(prompt.encode())})
            started = time.monotonic()
            try:
                result = native_turn(prompt, work=work)
            except BaseException as error:
                self.write({**fields, "state": "interrupted", "error_type": type(error).__name__,
                            "seconds": time.monotonic() - started})
                raise
            self.write({**fields, "state": "acknowledged", "seconds": time.monotonic() - started,
                        "session_id": result["session_id"], "work_id": result["work_id"],
                        "resumed": result["resumed"]})
            return result

        def checked_grade(suite, phase):
            fields = {"kind": "grader", "phase": phase}
            self.write({**fields, "state": "started"})
            try:
                result = grade(suite, phase)
            except BaseException as error:
                self.write({**fields, "state": "interrupted", "error_type": type(error).__name__})
                raise
            self.write({**fields, "state": "returned", "within_deadline": time.monotonic() <= trial.deadline,
                        "result": result})
            return result

        trial.client.turn = turn
        trial.grade = checked_grade


def summarize(cell, strict, rows, path, journal_path, trace):
    turns = strict["turns"]
    acknowledged = [r for r in rows if r["kind"] == "turn" and r["state"] == "acknowledged"]
    attempted = {r["event"] for r in rows if r["kind"] == "turn" and r["state"] == "started"}
    seen = {r["event"]: r for r in acknowledged}
    work_arm = cell["arm"] != PLAIN
    stage_grades = {r["phase"]: r for r in rows if r["kind"] == "grader" and r["state"] == "returned"}
    stages = []
    for event in ORDERS[cell["condition"]]:
        check = stage_grades.get("a-done" if event == "final" else event)
        stages.append({"event": event, "attempted": event in attempted, "acknowledged": event in seen,
                       "checkpoint_passed": check["result"]["passed"] if check else None})
    identities = [r["session_id"] for r in acknowledged]
    work_ids = {w: sorted({r["work_id"] for r in acknowledged if r["work"] == w and r["work_id"] is not None})
                for w in ("A", "B")}
    deviations = []
    if identities and (len(set(identities)) != 1 or
                       [r["resumed"] for r in acknowledged] != [False] + [True] * (len(identities) - 1)):
        deviations.append("main_session_identity_or_resume")
    if work_arm:
        if (any(r["work_id"] is None for r in acknowledged) or any(len(ids) > 1 for ids in work_ids.values())
                or set(work_ids["A"]) & set(work_ids["B"])):
            deviations.append("logical_work_identity")
    elif any(work_ids.values()):
        deviations.append("plain_session_created_work")
    a0, a1 = seen.get("a-start"), seen.get("final")
    resumed = None if not (a0 and a1) else (
        a1["resumed"] and a1["session_id"] == a0["session_id"] and a1["work_id"] == a0["work_id"] and
        (a1["work_id"] is not None if work_arm else a1["work_id"] is None))
    final = stage_grades.get("final")
    status = strict["status"]
    full = None
    if status == "completed":
        full = strict["reward"] == 1 and final is not None and final["within_deadline"]
    elif status in ("checkpoint_failed", "agent_timeout"):
        full = False
    return {"status": "unclassified_error" if status == "client_error" else status,
            "strict_status": status, "reward": strict["reward"], "on_time_full": full,
            "evidence": str(path.resolve()), "strict_receipt_sha256": sha(path.read_bytes()),
            "events_evidence": str(journal_path.resolve()), "events_sha256": sha(journal_path.read_bytes()),
            "wiretap_tag": strict["wiretap_tag"], "request_trace": str(trace),
            "interaction": "single-main-session-work-focus" if work_arm else "single-main-session-plain",
            "started_at": strict["started_at"], "finished_at": strict["finished_at"],
            "actor_seconds": sum(r["seconds"] for r in rows if r["kind"] == "turn" and "seconds" in r),
            "wall_seconds": strict["finished_at"] - strict["started_at"], "timeout_seconds": strict["timeout_seconds"],
            "stages": stages, "turns": turns, "final": strict.get("final"),
            "main_session_ids": list(dict.fromkeys(identities)), "work_ids": work_ids,
            "a_resume_verified": resumed, "protocol_deviations": deviations}


def run_cell(cell, fixture, context, trial_dir):
    """The shared dispatcher owns the seal, image attestation, first claim and final receipt publication."""
    trial_dir = Path(trial_dir)
    driver, task, seed, suite, updates, tag = prepare(cell, fixture, context, trial_dir)
    journal_path = trial_dir / "switch-events.jsonl"
    path = trial_dir / "strict-receipt.json"
    # Exclusive even across callers that both passed the earlier evidence checks.
    with journal_path.open("x", encoding="utf-8") as stream:
        journal = Journal(stream)
        journal.write({"kind": "attempt", "state": "claimed", "trial_id": cell["trial_id"],
                       "primary_trial_id": cell["primary_trial_id"], "arm": cell["arm"], "wiretap_tag": tag})
        factory = getattr(context, "trial_factory", None) or context.native.DockerTrial
        trial = factory(seed, trial_dir / "actor", "kiana", cell["model"], context.image,
                        f"{context.base_url.rstrip('/')}/trial/{tag}", 900, context.network, reasoning_effort="high")
        journal.attach(trial, task, cell["condition"], cell["arm"])
        strict = driver.run_condition(trial, task, cell["condition"], path, tag, suite=suite, updates=updates)
    return summarize(cell, strict, journal.rows, path, journal_path, context.trace_root / tag)
