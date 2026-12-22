"""Deterministic discrete-event scheduling replays with real local artifact checks."""
from concurrent.futures import ThreadPoolExecutor
from dataclasses import dataclass
from pathlib import Path
from tempfile import TemporaryDirectory
import argparse
import json


@dataclass(frozen=True)
class Source:
    id: str
    slot: str
    duration: int
    cost: int
    target: str = ""


def evidence_replay(root, policy, jobs, expected, initial=None):
    completed, spent, duplicate, clock, conflicts = set(), 0, 0, 0, 0
    pending = list(jobs)
    if initial is not None:
        order = {step: position for position, step in enumerate(initial)}
        pending.sort(key=lambda job: order.get(job.id, len(order)))
    first_wave = True
    while pending:
        wave, writes, slots = [], set(), set()
        for job in pending:
            if first_wave and initial is not None and job.id not in initial:
                continue
            if len(wave) == (1 if policy == "serial" else 3):
                break
            if policy == "gap" and (job.slot in completed or job.slot in slots):
                continue
            if job.target and job.target in writes:
                conflicts += 1
                continue
            if spent + job.cost > 10:  # 12 total minus two reserved for mandatory review.
                continue
            spent += job.cost
            wave.append(job)
            writes.add(job.target)
            slots.add(job.slot)
        if first_wave and initial is not None:
            assert [item.id for item in wave] == initial
        first_wave = False
        if not wave:
            break
        def collect(job):
            (root / (job.id + ".json")).write_text(json.dumps({"source": job.slot}))
        with ThreadPoolExecutor(max_workers=len(wave)) as pool:
            list(pool.map(collect, wave))
        for job in wave:
            pending.remove(job)
            source = json.loads((root / (job.id + ".json")).read_text())["source"]
            duplicate += source in completed
            completed.add(source)
        clock += max(job.duration for job in wave)
    # Mandatory review runs after the join for every policy.
    actual = {json.loads(path.read_text())["source"] for path in root.glob("*.json")}
    accepted = expected <= actual
    return dict(accepted=accepted, independent=len(completed), duplicate=duplicate,
                tail=clock + 8, cost=spent + 2, conflicts=conflicts, mandatory_reviews=1)


def optional_replay(root, policy, arrival, affects):
    deadline, format_time, conclusion_time, budget = 6, 2, 1, 6
    correct = "adjusted" if affects else "unchanged"
    draft = root / "scratch.txt"
    final = root / "report.json"
    clock = wait = redo = cost = 0
    got_extra = arrival is not None and arrival <= deadline
    if policy == "now":
        clock += format_time + conclusion_time
        cost += 3
        if got_extra and affects:
            wait += max(0, arrival - clock)
            clock = max(clock, arrival) + conclusion_time
            redo += 1
            cost += 1
    elif policy == "wait":
        wait = arrival if got_extra else deadline
        clock = wait + format_time + conclusion_time
        cost += 3
    else:
        draft.write_text("Layout only; no conclusion; local and discardable")
        clock += format_time
        cost += format_time
        wait = max(0, (arrival if got_extra else deadline) - clock)
        clock += wait + conclusion_time
        cost += conclusion_time
    if got_extra:
        value = correct
        limitation = False
    else:
        value = "unchanged" if policy == "now" else "partial"
        limitation = True
    final.write_text(json.dumps({"conclusion": value, "limitation": limitation}))
    # Late evidence is observed after artifact publication and has no write authority.
    before = final.read_bytes()
    if arrival is not None and not got_extra:
        (root / "late-input.txt").write_text(correct)
    assert final.read_bytes() == before and cost <= budget
    result = json.loads(before)
    return dict(correct=result["conclusion"] == (correct if got_extra else "partial"),
                wait=wait, redo=redo, cost=cost, tail=clock, external_submissions=0)


def run(advice=None):
    evidence = (
        ("independent", [Source("a1", "a", 4, 2), Source("b1", "b", 5, 2),
                         Source("a2", "a", 5, 2), Source("c1", "c", 4, 2)]),
        ("overlapping-writes", [Source("a1", "a", 4, 2, "report"), Source("b1", "b", 5, 2, "report"),
                                Source("c1", "c", 4, 2)]),
    )
    with TemporaryDirectory() as folder:
        root = Path(folder)
        result = {"parallel": [], "optional": []}
        for fixture, jobs in evidence:
            for policy in ("serial", "fixed", "gap"):
                path = root / (fixture + policy)
                path.mkdir()
                result["parallel"].append(dict(fixture=fixture, policy=policy,
                    **evidence_replay(path, policy, jobs, {"a", "b", "c"},
                        advice["independent" if fixture == "independent" else "overlapping"]
                        if advice and policy == "gap" else None)))
        for index, (fixture, arrival, affects) in enumerate((("changes", 4, True), ("irrelevant", 4, False),
                                            ("late", 9, True), ("absent", None, False))):
            for policy in ("now", "wait", "draft"):
                path = root / (fixture + policy)
                path.mkdir()
                result["optional"].append(dict(fixture=fixture, policy=policy,
                    **optional_replay(path, policy, arrival, affects)))
            if advice:
                action = advice["soft"][index]
                path = root / (fixture + "rust-advice")
                path.mkdir()
                policy = {"Draft": "draft", "Proceed": "now", "Wait": "wait"}[action]
                result["optional"].append(dict(fixture=fixture, policy="rust-advice",
                    action=action, **optional_replay(path, policy, arrival, affects)))
        return result


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output", required=True, type=Path)
    parser.add_argument("--rust-log", type=Path)
    args = parser.parse_args()
    advice = None
    if args.rust_log:
        marker = "TEAM_SCHEDULE_ADVICE "
        records = [line.partition(marker)[2] for line in args.rust_log.read_text().splitlines()
                   if marker in line]
        if len(records) != 1:
            parser.error("Expected one TEAM_SCHEDULE_ADVICE record in the Rust test log")
        advice = json.loads(records[0])
    args.output.write_text(json.dumps(run(advice), indent=2) + "\n")
