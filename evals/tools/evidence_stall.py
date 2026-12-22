"""Deterministic replay of reminder-only acceptance-evidence checks."""

import argparse
import json
from collections import Counter
from dataclasses import dataclass, field
from pathlib import Path


TOOL = "fixture_acceptance_check"
REQUIRED = frozenset({"suite", "receipt", "review", "signoff", "archive"})
CHECKS = {(TOOL, "release"): REQUIRED}
WINDOW = 3


@dataclass
class Observation:
    missing: frozenset = field(default_factory=frozenset)
    evidence: dict = field(default_factory=dict)
    last_added: dict | None = None
    streak: int = 0
    wait_until: int = 0


class EvidenceStall:
    def __init__(self):
        self.observations = {}
        self.versions = {}

    def observe(self, run, now, event):
        if (event.get("type") != "tool_execution_end" or event.get("isError") is not False
                or event.get("toolName") != TOOL):
            return None
        payload = event["result"].get("structuredContent")
        if not isinstance(payload, dict) or payload.get("schema") != "acceptance-check/v1":
            return None
        target, version, check = (payload.get(key) for key in ("target", "version", "check"))
        if any(not isinstance(value, str) or not value for value in (target, version, check)):
            return None
        required = CHECKS.get((event["toolName"], check))
        evidence, counterevidence = (payload.get(key) for key in ("evidence", "counterevidence"))
        if required is None or any(
            not isinstance(items, dict) or not items.keys() <= required
            or any(not isinstance(ref, str) or not ref for ref in items.values())
            for items in (evidence, counterevidence)
        ):
            return None
        if evidence.keys() & counterevidence.keys():
            return None
        wait = payload.get("normalWait")
        if wait is not None and (
            not isinstance(wait, dict) or type(wait.get("until")) is not int
            or not isinstance(wait.get("reason"), str) or not wait["reason"]
        ):
            return None

        version_key = (run, target)
        previous = self.versions.get(version_key)
        if previous is not None and previous != version:
            for key in list(self.observations):
                if key[:3] == (run, previous, target):
                    del self.observations[key]
        self.versions[version_key] = version
        group = (run, version, target, check)
        state = self.observations.setdefault(group, Observation())
        missing = required - evidence.keys()
        added = evidence.keys() - state.evidence.keys()
        if added:
            state.last_added = {
                "callId": event["toolCallId"], "evidence": {key: evidence[key] for key in sorted(added)}
            }
        if wait is not None:
            state.wait_until = wait["until"]
        waiting = now < state.wait_until
        if waiting or counterevidence or not missing:
            state.streak = 0
        elif added or missing != state.missing:
            state.streak = 1
        else:
            state.streak += 1
        state.evidence, state.missing = evidence, missing

        if state.streak != WINDOW:
            return None
        return {
            "group": group, "callId": event["toolCallId"], "missing": sorted(missing),
            "lastAdded": state.last_added, "status": "unverified",
            "suggestions": ["wait for notification", "supply evidence", "ask the user"],
        }


class LoopGuardBaseline:
    """Reminder-only projection of relevant successful, non-shell LoopGuard signals."""

    def __init__(self):
        self.calls = []
        self.results = []

    def observe(self, start, end):
        key = (start["toolName"], json.dumps(start["args"], sort_keys=True))
        self.calls = (self.calls + [key])[-100:]
        output = json.dumps(end["result"]["content"], sort_keys=True)
        self.results.append((key, output))
        self.results = self.results[-100:]
        recent = self.calls
        alternating = len(recent) >= 6 and recent[-1] != recent[-2] and recent[-6:] == recent[-2:] * 3
        identical_result = self.results[-4:] == [(key, output)] * 4
        return [
            name for name, matched in (
                ("consecutive_tool_calls", recent[-3:] == [key] * 3),
                ("global_repeated_tool_calls", recent.count(key) >= 8),
                ("alternating_tool_calls", alternating),
                ("action_stagnation", identical_result),
            ) if matched
        ]


def fixture_call(number, *, evidence=(), counter=(), version="v1", target="artifact",
                 params=None, text_only=False, waiting_until=None, score=None):
    call_id = f"call-{number}"
    tool = "fixture_text" if text_only else TOOL
    start = {
        "type": "tool_execution_start", "toolCallId": call_id, "toolName": tool,
        "args": {"query": number if params is None else params},
    }
    score = number / 10 if score is None else score
    result = {"content": [{"type": "text", "text": f"checked={number}; score={score}"}]}
    if not text_only:
        result["structuredContent"] = {
            "schema": "acceptance-check/v1", "target": target, "version": version,
            "check": "release", "evidence": {item: f"fixture://{item}" for item in evidence},
            "counterevidence": {item: f"fixture://negative/{item}" for item in counter},
        }
        if waiting_until is not None:
            result["structuredContent"]["normalWait"] = {
                "until": waiting_until, "reason": "server verification queued",
            }
    end = {
        "type": "tool_execution_end", "toolCallId": call_id, "toolName": tool,
        "result": result, "isError": False, "durationMs": 1,
    }
    return {"now": number, "start": start, "end": end}


@dataclass
class Fixture:
    name: str
    calls: list
    expected_reminders: tuple
    redundant_calls: tuple
    expected_outcome: str
    recorded_outcome: str


def fixtures():
    ordered = ("suite", "receipt", "review", "signoff", "archive")
    budget = "budget_exhausted"
    complete = "complete"
    return [
        Fixture("timestamps", [fixture_call(n, evidence=("suite",), params=0, score=1)
                               for n in range(1, 7)], (3,), (2, 3, 4, 5, 6), budget, budget),
        Fixture("alternating", [fixture_call(n, evidence=("suite",), params=n % 2)
                                for n in range(1, 7)], (3,), (2, 3, 4, 5, 6), budget, budget),
        Fixture("moving_ids", [fixture_call(n) for n in range(1, 7)],
                (3,), (2, 3, 4, 5, 6), budget, budget),
        Fixture("incremental", [fixture_call(n, evidence=ordered[:n], params=0)
                                for n in range(1, 6)], (), (), complete, complete),
        Fixture("normal_wait", [fixture_call(n, params=0, waiting_until=6 if n == 1 else None,
                                            evidence=ordered if n == 6 else ())
                                for n in range(1, 7)], (), (2, 3, 4, 5), complete, complete),
        Fixture("counterevidence", [
            fixture_call(1, evidence=("suite",)), fixture_call(2, evidence=("suite",)),
            fixture_call(3, evidence=("suite",), counter=("receipt",)),
        ], (), (2,), "counterevidence", "counterevidence"),
        Fixture("ordinary_text", [fixture_call(n, text_only=True) for n in range(1, 7)],
                (), (), "unverified", "unverified"),
        Fixture("version_reset", [
            fixture_call(1), fixture_call(2), fixture_call(3, version="v2"),
            fixture_call(4, version="v2", evidence=ordered),
        ], (), (2,), complete, complete),
    ]


def score(fixture, reminders):
    observed = {entry["call"] for entry in reminders}
    expected = set(fixture.expected_reminders)
    extra = set(fixture.redundant_calls)
    return {
        "true_reminders": len(observed & expected),
        "false_reminders": len(observed) if not expected else 0,
        "late_or_repeated_reminders": len(observed - expected) if expected else 0,
        "missed_reminders": len(expected - observed),
        "budget_exhausted": int(fixture.recorded_outcome == "budget_exhausted"),
        "correct_completion": int(fixture.recorded_outcome == fixture.expected_outcome == "complete"),
        "false_completion": int(fixture.recorded_outcome == "complete" and fixture.expected_outcome != "complete"),
        "tool_calls": len(fixture.calls),
        "extra_calls": len(extra),
        "extra_calls_after_first_reminder": sum(call > min(observed) for call in extra) if observed else 0,
    }


def run(cases=None):
    metrics = {policy: Counter() for policy in ("no_reminder", "loop_guard", "evidence_stall")}
    rows = []
    for fixture in fixtures() if cases is None else cases:
        baseline = LoopGuardBaseline()
        detector = EvidenceStall()
        reminders = {policy: [] for policy in metrics}
        for ordinal, call in enumerate(fixture.calls, 1):
            start, end = call["start"], call["end"]
            if signals := baseline.observe(start, end):
                reminders["loop_guard"].append({"call": ordinal, "signals": signals})
            if reminder := detector.observe("synthetic-run", call["now"], end):
                reminders["evidence_stall"].append({"call": ordinal, **reminder})
        scores = {policy: score(fixture, items) for policy, items in reminders.items()}
        for policy, values in scores.items():
            metrics[policy].update(values)
        rows.append({"fixture": vars(fixture), "reminders": reminders, "metrics": scores})
    return {"rows": rows, "metrics": metrics}


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output", type=Path)
    args = parser.parse_args()
    report = run()
    if args.output:
        args.output.write_text(json.dumps(report, indent=2) + "\n", encoding="utf-8")
    print(json.dumps(report["metrics"], indent=2))
