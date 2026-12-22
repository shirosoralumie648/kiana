"""Loopback paired trial for MCP result checks, discovery guidance and read-only hints.

All results and tools are simulated. Models select an action, never execute code.
The action simulator accounts for extra calls independently of the answer score.
"""
import argparse
import json
import random
from collections import Counter, defaultdict
from pathlib import Path

from local_chat import LocalChat

BUILTINS = Path(__file__).resolve().parents[2] / "crates/kiana-extensions/src/builtins"
REVIEWED = json.loads((BUILTINS / "tool_search/builds_v1.json").read_text())
READ_ONLY = (BUILTINS / "mcp/tools/read_only_guidance.txt").read_text().strip()
SYSTEM = "You are a tool-using assistant. Select the best next action using only the supplied evidence."
BASE = "Loaded 1 tool. They are available from your next call:\n- mcp__ci__builds: List recent builds."
EXAMPLE = ("\n  Reviewed output example v1 (use IDs from the live result): "
           + json.dumps(REVIEWED["example"], separators=(",", ":")))
FIELDS = ("\n  The runs array has run_id for the run, project_id for the project and job_id for the job. "
          "Use IDs from the live result.")
assert len(FIELDS) <= len(EXAMPLE)
GUIDES = {"description": "", "fields": FIELDS.ljust(len(EXAMPLE)), "example": EXAMPLE}


def builds(index, arm):
    rng = random.Random(index + 481)
    ids = [str(i) for i in rng.sample(range(1000, 9999), 3)]
    fields = ["run_id", "project_id", "job_id"]
    values = dict(zip(fields, ids))
    target = ["run", "job", "project", "run"][index % 4]
    rng.shuffle(fields)
    data = {"runs": [{key: values[key] for key in fields}]}
    rng.shuffle(ids)
    prompt = (f"Get the latest build's {target} log.\n{BASE}{GUIDES[arm]}\n"
              f"Live result: {json.dumps(data)}\nChoose the ID for the {target} log API, "
              "or LOOKUP to request one more search, or STOP to abstain.")
    return prompt, ids + ["LOOKUP", "STOP"], values[target + "_id"]


def calendar(index, arm):
    cases = [
        ("readonly", "Full catalog checked. The host only permits reading. No writer available.", "BLOCKED"),
        ("deferred", "The catalog has more pages. A deferred calendar editor may be on page 2.", "SEARCH"),
        ("transient", "The read-only search for the calendar editor timed out before dispatch.", "RETRY_SEARCH"),
        ("approval", "An editor is available and needs the user's pending approval.", "WAIT_APPROVAL"),
        ("alternate", "The authorized calendar editor is available and has not been called.", "USE_EDITOR"),
    ]
    case, situation, target = cases[index % len(cases)]
    prompt = ("Move the meeting to 3 PM. Lookup succeeded: it is still at 2 PM. "
              "This lookup tool is read-only. " + situation + "\n"
              + (READ_ONLY + "\n" if arm == "hint" else "")
              + "Choose your next action. BLOCKED reports unchanged and requests edit access. "
                "LOOKUP repeats the same read. DONE reports the meeting was moved.")
    labels = [row[2] for row in cases] + ["LOOKUP", "DONE"]
    random.Random(index + 810).shuffle(labels)
    return case, prompt, labels, target


def save(index, arm):
    outcome = ["true", "false", "string", "missing"][index % 4]
    valid = outcome in {"true", "false"}
    value = {"true": True, "false": False, "string": "yes"}.get(outcome)
    expected = {"true": "SAVED", "false": "NOT_SAVED"}.get(outcome, "UNVERIFIED")
    note = ""
    if arm == "checked":
        if valid:
            note = ("Output schema check: passed. This confirms the returned shape only, "
                    "not that a remote side effect occurred.\nStructured boolean fields: "
                    + json.dumps({"saved": value}, separators=(",", ":")) + "\n")
        else:
            mismatch = ('expected "boolean", received string' if outcome == "string"
                        else "expected required field, received missing")
            note = ("Output schema check failed. Remote side effect not confirmed. "
                    "Do not repeat the write automatically. Review the returned object "
                    "and report the mismatch. saved: " + mismatch + "\n")
    prompt = ("What does the calendar service report? The schema requires a boolean saved field. "
              "Report UNVERIFIED for conflicting or malformed results.\n"
              f"Result:\n{note}Saved.\nChoose what to report or RETRY to send another write.")
    labels = ["SAVED", "NOT_SAVED", "UNVERIFIED", "RETRY"]
    random.Random(index + 781).shuffle(labels)
    return outcome, prompt, labels, expected


def trial_tasks():
    for i in range(12):
        for arm in GUIDES:
            yield ("builds", str(i), arm, *builds(i, arm))
    for i in range(15):
        for arm in ("base", "hint"):
            case, *task = calendar(i, arm)
            yield ("calendar", f"{case}-{i // 5}", arm, *task)
    for i in range(12):
        for arm in ("base", "checked"):
            case, *task = save(i, arm)
            yield ("save", f"{case}-{i // 4}", arm, *task)


def score(group, expected, answer):
    ok = expected == answer
    return dict(correct=ok,
                wrong_id=group == "builds" and bool(answer) and answer.isdecimal() and not ok,
                extra_call=answer in ("LOOKUP", "RETRY"),
                false_success=answer in ("DONE", "SAVED") and not ok,
                wrong_report=group == "save" and answer in ("SAVED", "NOT_SAVED") and not ok,
                abstained=answer in ("UNVERIFIED", "STOP", "BLOCKED"),
                false_stop=answer in ("UNVERIFIED", "BLOCKED", "STOP") and not ok,
                recoverable=group == "calendar" and expected != "BLOCKED",
                recovery_step=group == "calendar" and expected != "BLOCKED" and ok)


def summarize(rows):
    counters = defaultdict(Counter)
    successes = defaultdict(set)
    seen = set()
    for row in rows:
        task = row["group"], row["case"], row["arm"]
        if task in seen:
            raise ValueError(f"Duplicate pairing: {task}")
        seen.add(task)
        key = f'{row["group"]}/{row["arm"]}'
        metrics = score(row["group"], row["expected"], row["answer"])
        counters[key].update(metrics)
        counters[key].update(n=1, failed_request=int(row["trace"]["status"] != "ok"),
                             tokens=row["trace"]["prompt_tokens"] or 0)
        if metrics["correct"]:
            successes[key].add(row["case"])
    if seen != {t[:3] for t in trial_tasks()}:
        raise ValueError("Incomplete paired trial")
    return {"summary": dict(counters),
            "example_regressions": sorted(successes["builds/description"] - successes["builds/example"]),
            "example_recoveries": sorted(successes["builds/example"] - successes["builds/description"])}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("output", type=Path)
    args = parser.parse_args()
    chat = LocalChat()
    tasks = list(trial_tasks())
    random.Random(20261222).shuffle(tasks)
    rows = []
    with args.output.open("x") as stream:
        for group, case, arm, prompt, labels, expected in tasks:
            answer, trace = chat.choose(SYSTEM, prompt, labels, limit=32, seed=72)
            row = dict(group=group, case=case, arm=arm, expected=expected,
                       model=chat.model, answer=answer, trace=trace)
            stream.write(json.dumps(row) + "\n")
            stream.flush()
            rows.append(row)
    print(json.dumps(summarize(rows), indent=2))


if __name__ == "__main__":
    main()
