#!/usr/bin/env python3
"""Summarize participant sessions. See run_protocol.md for the input format."""

import argparse
import csv
import json
import math
import statistics
from pathlib import Path

SURFACES = {"cli", "tui", "desktop"}
SUS_TARGET = 75


def number(value, label):
    if isinstance(value, bool):
        raise ValueError(f"{label} must be a nonnegative finite number")
    result = float(value)
    if not math.isfinite(result) or result < 0:
        raise ValueError(f"{label} must be a nonnegative finite number")
    return result


def integer(value, label):
    result = number(value, label)
    if not result.is_integer():
        raise ValueError(f"{label} must be an integer")
    return int(result)


def sus_score(answers):
    if not isinstance(answers, list) or len(answers) != 10:
        raise ValueError("SUS requires exactly ten responses")
    scores = [integer(value, "SUS response") for value in answers]
    if any(not 1 <= score <= 5 for score in scores):
        raise ValueError("SUS responses must be in the range 1 to 5")
    return 2.5 * sum(score - 1 if i % 2 == 0 else 5 - score for i, score in enumerate(scores))


def read_sessions(path):
    with path.open(encoding="utf-8", newline="") as stream:
        if path.suffix.lower() == ".json":
            data = json.load(stream)
            return data if isinstance(data, list) else data["sessions"] if "sessions" in data else [data]
        if path.suffix.lower() != ".csv":
            raise ValueError("expected a .json or .csv session log")
        reader = csv.DictReader(stream)
        needed = {"participant_id", "surface", "task_id", "completed", "time_seconds", "errors"}
        if not reader.fieldnames or not needed.issubset(reader.fieldnames):
            raise ValueError("missing required session CSV columns")
        sessions = {}
        for row in reader:
            if None in row or any(row[key] is None for key in needed):
                raise ValueError("malformed session CSV row")
            key = (row["participant_id"], row["surface"])
            session = sessions.setdefault(key, {"participant_id": key[0], "surface": key[1], "tasks": []})
            session["tasks"].append({field: row[field] for field in ("task_id", "completed", "time_seconds", "errors")})
            answers = [row.get(f"sus_{index}") for index in range(1, 11)]
            if any(answers):
                if "sus" in session and session["sus"] != answers:
                    raise ValueError("conflicting SUS responses for a participant and surface")
                session["sus"] = answers
        return list(sessions.values())


def rate(successes, attempts):
    if not attempts:
        return {"count": successes, "denominator": 0, "rate": None, "wilson_95": None}
    p = successes / attempts
    z = 1.959963984540054
    denominator = 1 + z**2 / attempts
    center = (p + z**2 / (2 * attempts)) / denominator
    radius = z * math.sqrt((p * (1 - p) + z**2 / (4 * attempts)) / attempts) / denominator
    return {"count": successes, "denominator": attempts, "rate": p,
            "wilson_95": [max(0.0, center - radius), min(1.0, center + radius)]}


def summarize(tasks, scores, participants):
    times = sorted(task[1] for task in tasks)
    mean_sus = statistics.mean(scores) if scores else None
    return {
        "participants": len(participants),
        "task_completion": rate(sum(task[0] for task in tasks), len(tasks)),
        "time_on_task_seconds": {"n": len(times), "median": statistics.median(times) if times else None,
                                 "p90": times[math.ceil(0.9 * len(times)) - 1] if times else None},
        "task_error": rate(sum(task[2] > 0 for task in tasks), len(tasks)),
        "total_errors": sum(task[2] for task in tasks),
        "sus": {"n": len(scores), "mean": mean_sus, "target": SUS_TARGET,
                "meets_target": mean_sus >= SUS_TARGET if scores else None},
    }


def analyze(sessions):
    groups = {"overall": ([], [], set())}
    seen_tasks, seen_scores = set(), set()
    for session in sessions:
        participant, surface = session["participant_id"], session["surface"]
        if not isinstance(participant, str) or not participant.strip() or surface not in SURFACES:
            raise ValueError("expected a participant_id and a cli, tui, or desktop surface")
        overall = groups["overall"]
        group = groups.setdefault(surface, ([], [], set()))
        for bucket in (overall, group):
            bucket[2].add(participant)
        if session.get("sus") is not None:
            score = sus_score(session["sus"])
            if (participant, surface) in seen_scores:
                raise ValueError("duplicate SUS response for participant and surface")
            seen_scores.add((participant, surface))
            for bucket in (overall, group):
                bucket[1].append(score)
        for task in session["tasks"]:
            task_id = task["task_id"]
            if not isinstance(task_id, str) or not task_id.strip():
                raise ValueError("task_id must be nonempty")
            key = (participant, surface, task_id)
            if key in seen_tasks:
                raise ValueError("duplicate participant/surface/task attempt")
            seen_tasks.add(key)
            completed = task["completed"]
            if isinstance(completed, str) and completed.lower() in ("true", "false"):
                completed = completed.lower() == "true"
            if type(completed) is not bool:
                raise ValueError("completed must be true or false")
            result = (completed, number(task["time_seconds"], "time_seconds"), integer(task["errors"], "errors"))
            for bucket in (overall, group):
                bucket[0].append(result)
    return {name: summarize(*groups[name]) for name in sorted(groups)}


def markdown(summary):
    def format_rate(value):
        interval = value["wilson_95"]
        return (f"{value['rate']:.1%} ({value['count']}/{value['denominator']}, "
                f"95% CI {interval[0]:.1%}–{interval[1]:.1%})" if interval else "—")

    def fmt(value):
        return f"{value:.2f}" if value is not None else "—"

    lines = [
        "# Work usability sessions", "",
        "| Surface | Participants | Completion | Median (s) | P90 (s) | Tasks with errors | Mean SUS (n) |",
        "| --- | ---: | --- | ---: | ---: | --- | --- |",
    ]
    for name, row in sorted(summary.items()):
        timing, sus = row["time_on_task_seconds"], row["sus"]
        lines.append(f"| {name} | {row['participants']} | {format_rate(row['task_completion'])} "
                     f"| {fmt(timing['median'])} | {fmt(timing['p90'])} "
                     f"| {format_rate(row['task_error'])} | {fmt(sus['mean'])} ({sus['n']}) |")
    return "\n".join(lines)


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("logs", nargs="+", type=Path)
    parser.add_argument("--format", choices=("json", "markdown"), default="json")
    parser.add_argument("--out", type=Path)
    args = parser.parse_args(argv)
    try:
        summary = analyze(session for path in args.logs for session in read_sessions(path))
        result = markdown(summary) if args.format == "markdown" else json.dumps(summary, indent=2, sort_keys=True)
        if args.out:
            args.out.write_text(result + "\n", encoding="utf-8")
        else:
            print(result)
    except (OSError, ValueError, TypeError, KeyError, OverflowError) as error:
        parser.exit(1, f"ERROR: {error}\n")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
