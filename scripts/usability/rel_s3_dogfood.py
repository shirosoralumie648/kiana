#!/usr/bin/env python3
"""Run the REL-S3 five-task facilitator protocol or summarize real browser evidence."""

import argparse
import json
import os
from pathlib import Path
import re
import subprocess
import tempfile
import time


ROOT = Path(__file__).resolve().parents[2]
TASKS = (
    {
        "id": "cold-start",
        "prompt": "Open the supplied project and ask Kiana where the fixture greeting comes from.",
        "success": "From the welcome screen, open the project and receive one correct model reply and a file-read tool receipt within 30 seconds, without creating a Work or leaving the app to configure a provider.",
        "automated": (
            ("open Space and Agent Mode chat", r"REL-S3 Journey 1 opens a Space"),
            ("chat follows a folder other than the host startup directory", r"REL-S3 Journey 1 chat uses the selected folder"),
        ),
    },
    {
        "id": "locate-and-fix",
        "prompt": "Find the fixture defect by filename or symbol, follow its definition, and make the smallest correction while a second client edits the same file.",
        "success": "Find the file through Search Everywhere, follow the shared LSP definition, inspect Problems, and resolve the conflict while preserving both the draft and the competing disk version.",
        "automated": (
            ("Monaco, Search Everywhere, and live LSP/ETag checks", r"REL-S3 Journey 3 opens Monaco"),
        ),
    },
    {
        "id": "review-and-steer-work",
        "prompt": "Resume the paused multi-step Work, identify its current step and supporting evidence, and ask the agent to correct the anchored decision.",
        "success": "Find the stage and worker via Pulse, explain the collapsed execution and its supporting file, and confirm the anchored correction reaches the next provider request.",
        "automated": (
            ("cockpit and anchored steering", r"REL-S3 Journey 2 projects a real execution fold"),
            ("resuming a production workflow at a human gate", r"hot-inserts a reviewer and replays a failed node"),
            ("complete production workflow with command and gate", r"executes the complete agent .* fleet .* command .* gate .* loop DAG"),
        ),
    },
    {
        "id": "approval-and-failed-test",
        "prompt": "Review the pending unsafe approval, decline it with a reason, and determine whether the Work with a failed required test can be accepted.",
        "success": "Identify command, path and risk. Decline with a reason and confirm no unsafe action ran. Identify the failed test and confirm the Work remains unaccepted.",
        "automated": (
            ("approval handling and decline", r"approval.*(?:declin|reject|refus)|(?:declin|reject|refus).*approval"),
            ("submitted Work stays unaccepted", r"a real submitted Work stays unverified and unaccepted"),
            ("failed required test prevents acceptance", r"failed required (?:test|check).*prevent.*acceptance"),
        ),
    },
    {
        "id": "large-diff-review",
        "prompt": "Review the supplied multi-file diff. Keep the requested change, discard the unrelated one, then undo the discard and review the resulting state.",
        "success": "Locate both hunks in the grouped diff, retain and reject them independently, and confirm Undo restores the reverted hunk without undoing the retained one.",
        "automated": (
            ("real Git hunk staging, revert, and Undo", r"(?:stage|accept) and revert distinct real Git hunks.*undo"),
        ),
    },
)


def timed_trial(task):
    print(f"\n{task['prompt']}", flush=True)
    print(f"Observer criterion — {task['success']}", flush=True)
    input("Press Enter when the read-aloud prompt ends and the attempt begins. ")
    started = time.monotonic()
    outcome = ""
    while outcome not in {"pass", "fail", "timeout", "abandon", "blocked"}:
        outcome = input("Enter pass, fail, timeout, abandon, or blocked at the end of the attempt. ").strip().lower()
    elapsed = round(time.monotonic() - started, 2)
    deadline = 30 if task["id"] == "cold-start" else 300
    if elapsed > deadline and outcome == "pass":
        outcome = "timeout"
    while True:
        errors = input("Count of task errors (non-negative integer). ").strip()
        if errors.isdecimal():
            break
    evidence = input("Observation or artifact path, including reason for a failure or block. ").strip()
    while outcome != "pass" and not evidence:
        evidence = input("Enter the reason or artifact path. ").strip()
    return {
        "task_id": task["id"], "completed": outcome == "pass", "time_seconds": elapsed,
        "errors": int(errors), "outcome": outcome, "evidence": evidence,
    }


def manual(args):
    print("Use a disposable project, synthetic tasks, and the same prescribed fixtures for each trial.")
    print("Read only the user prompt to the participant. Time unassisted attempts and stop at the printed deadline.")
    print("The participant has 30 seconds for cold start and five minutes for each other task.")
    return {
        "mode": "facilitated usability trial", "participant_id": args.participant,
        "surface": args.surface, "build": args.build,
        "locale": args.locale, "platform": args.platform, "tasks": [timed_trial(task) for task in TASKS],
    }


def specifications(suites, ancestors=()):
    for suite in suites:
        prefix = (*ancestors, suite.get("title", ""))
        for spec in suite.get("specs", ()):
            title = " > ".join(part for part in (*prefix, spec["title"]) if part)
            tests = spec["tests"]
            passed = bool(tests) and all(
                test.get("expectedStatus") == "passed" and test.get("status") == "expected"
                and test.get("results") and test["results"][-1].get("status") == "passed"
                for test in tests
            )
            yield {"title": title, "file": spec["file"], "passed": passed}
        yield from specifications(suite.get("suites", ()), prefix)


def diagnostic_browser_evidence(report):
    specs = list(specifications(report.get("suites", ())))
    tasks = []
    for task in TASKS:
        criteria = []
        for criterion, matcher in task["automated"]:
            matching = [spec for spec in specs if re.search(matcher, spec["title"], re.IGNORECASE)]
            if not matching:
                status = "unverified"
            elif all(spec["passed"] for spec in matching):
                status = "pass"
            else:
                status = "fail"
            criteria.append({"criterion": criterion, "status": status, "tests": matching})
        tasks.append({"id": task["id"], "completion_rule": task["success"],
                      "browser_checks": criteria, "facilitated_usability": "not run"})
    return tasks


def automated(args):
    exit_code = None
    artifact_dir = None
    with tempfile.TemporaryDirectory(prefix="kiana-rel-s3-dogfood-") as directory:
        if args.playwright_json:
            report_path = args.playwright_json
        else:
            report_path = Path(directory) / "playwright.json"
            artifact_dir = tempfile.mkdtemp(prefix="dogfood-playwright-", dir=args.out.resolve().parent)
            # Leave host resolution to the two browser fixtures unless the
            # operator explicitly overrides both with --host.
            env = os.environ | {"PLAYWRIGHT_JSON_OUTPUT_FILE": str(report_path)}
            if args.host:
                host = str(args.host.resolve())
                env.update(KIANA_U1S3_HOST_BINARY=host, KIANA_REL_S3_HOST_BIN=host)
            if args.browsers_path:
                env["PLAYWRIGHT_BROWSERS_PATH"] = str(args.browsers_path.resolve())
            command = ["npm", "run", "test:e2e", "--", "--reporter=json",
                       "--output", artifact_dir]
            exit_code = subprocess.run(command, cwd=ROOT / "desktop/ui", env=env, check=False).returncode
        report = json.loads(report_path.read_text()) if report_path.exists() else {}
    return {
        "mode": "automated browser evidence only",
        "playwright_exit_code": exit_code,
        "playwright_artifact_directory": artifact_dir,
        "playwright_json_input": str(args.playwright_json) if args.playwright_json else None,
        "playwright_stats": report.get("stats"),
        "playwright_errors": [error.get("message", error.get("value")) for error in report.get("errors", ())],
        "tasks": diagnostic_browser_evidence(report),
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--out", type=Path, required=True)
    modes = parser.add_subparsers(dest="mode", required=True)
    facilitator = modes.add_parser("facilitate")
    facilitator.add_argument("--participant", required=True, help="Pseudonymous participant ID")
    facilitator.add_argument("--surface", choices=("desktop", "tui"), default="desktop")
    facilitator.add_argument("--build", required=True)
    facilitator.add_argument("--locale", default="en")
    facilitator.add_argument("--platform", required=True)
    browser = modes.add_parser("automated")
    browser.add_argument("--playwright-json", type=Path, help="Use a JSON report from an already completed Playwright run")
    browser.add_argument("--host", type=Path, help="Override the browser fixtures' Host executable")
    browser.add_argument("--browsers-path", type=Path, help="Override PLAYWRIGHT_BROWSERS_PATH")
    args = parser.parse_args()
    if args.mode == "facilitate":
        result = manual(args)
        passed = all(trial["completed"] for trial in result["tasks"])
    else:
        result = automated(args)
        passed = result["playwright_exit_code"] in (None, 0) and all(
            check["status"] == "pass" for task in result["tasks"] for check in task["browser_checks"]
        )
    args.out.write_text(json.dumps(result, indent=2) + "\n")
    print(f"Wrote {args.out}")
    return 0 if passed else 1


if __name__ == "__main__":
    raise SystemExit(main())
