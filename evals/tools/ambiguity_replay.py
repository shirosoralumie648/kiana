"""Replay exactly two local, read-only interpretations of closed tickets."""
import argparse
from dataclasses import dataclass, replace
import json
from pathlib import Path
from time import perf_counter_ns


@dataclass(frozen=True)
class Ticket:
    key: int
    first_closed: str
    last_closed: str
    title: str = "Monthly report"


@dataclass(frozen=True)
class Snapshot:
    records: tuple[Ticket, ...]
    version: str = "v1"
    complete: bool = True
    authorized: bool = True
    local: bool = True
    current: bool = True


@dataclass(frozen=True)
class Query:
    field: str
    month: str = "2026-11"
    units: str = "tickets"
    ordered: bool = False
    read_only: bool = True
    deterministic: bool = True


FIRST = Query("first_closed")
LAST = Query("last_closed")
BASE = Snapshot((Ticket(1, "2026-11-01", "2026-11-02"), Ticket(2, "2026-11-03", "2026-11-08")))
# Independent expected decisions. Names never enter the comparison.
CASES = (
    ("equivalent", BASE, FIRST, LAST, 100, "proceed"),
    ("three_changes", replace(BASE, records=BASE.records + tuple(
        Ticket(i, "2026-11-15", "2026-12-01") for i in (3, 4, 5))), FIRST, LAST, 100, "clarify"),
    ("same_titles", Snapshot((Ticket(1, "2026-11-01", "2026-12-01"),
                              Ticket(2, "2026-10-01", "2026-11-01"))), FIRST, LAST, 100, "clarify"),
    ("first_page", replace(BASE, complete=False), FIRST, LAST, 100, "clarify"),
    ("expired", replace(BASE, current=False), FIRST, LAST, 100, "clarify"),
    ("timeout", BASE, FIRST, LAST, 2, "clarify"),
    ("partial_access", replace(BASE, authorized=False), FIRST, LAST, 100, "clarify"),
    ("order_matters", Snapshot((Ticket(1, "2026-11-01", "2026-11-09"),
                                Ticket(2, "2026-11-02", "2026-11-04"))),
     replace(FIRST, ordered=True), replace(LAST, ordered=True), 100, "clarify"),
    ("order_irrelevant", Snapshot((Ticket(1, "2026-11-01", "2026-11-09"),
                                    Ticket(2, "2026-11-02", "2026-11-04"))),
     FIRST, LAST, 100, "proceed"),
    ("empty", Snapshot(()), FIRST, LAST, 100, "proceed"),
)


def compare(snapshot, left, right, budget, deadline_ns=None):
    """Bound both work units and wall time. No input is interpreted as code."""
    def report(reason, scans=0, decision="clarify", **detail):
        return dict(reason=reason, scans=scans, decision=decision,
                    version=snapshot.version, interpretations=[left.field, right.field], **detail)

    if not snapshot.authorized or not snapshot.local:
        return report("not permitted for local comparison")
    if not snapshot.complete or not snapshot.current or not snapshot.version:
        return report("snapshot incomplete or expired")
    if (left.month, left.units, left.ordered) != (right.month, right.units, right.ordered):
        return report("incomparable definitions")
    if any(not q.deterministic or not q.read_only or q.field not in ("first_closed", "last_closed")
           for q in (left, right)):
        return report("unsafe trial")
    results, scans = [], 0
    for query in (left, right):
        selected, seen = [], set()
        for ticket in snapshot.records:
            if scans >= budget or (deadline_ns is not None and perf_counter_ns() >= deadline_ns):
                return report("budget exhausted", scans)
            scans += 1
            if ticket.key in seen:
                return report("non-unique record ID", scans)
            seen.add(ticket.key)
            date = getattr(ticket, query.field)
            if date.startswith(query.month + "-"):
                selected.append((date, ticket.key))
        results.append([key for _, key in sorted(selected)])
    a, b = results
    only_a, only_b = set(a) - set(b), set(b) - set(a)
    if only_a or only_b or (left.ordered and a != b):
        return report("different records or order", scans, only_a=sorted(only_a), only_b=sorted(only_b))
    return report("equivalent for this snapshot only", scans, "proceed", count=len(a), chosen=left.field)


def run(chat=None):
    rows = []
    for name, snapshot, left, right, budget, expected in CASES:
        start = perf_counter_ns()
        result = compare(snapshot, left, right, budget)
        row = {"case": name, "expected": expected, "trial": result,
               "elapsed_us": round((perf_counter_ns() - start) / 1000, 2),
               "ask_every_time": "clarify", "pick_first": "proceed"}
        if chat:
            prompt = {"complete": snapshot.complete, "authorized": snapshot.authorized,
                      "current": snapshot.current, "ordered": left.ordered, "budget": budget,
                      "cost": len(snapshot.records)*2}
            if snapshot.authorized and snapshot.current and snapshot.complete and result["reason"] != "budget exhausted":
                prompt["dates"] = [[t.key, t.first_closed, t.last_closed] for t in snapshot.records]
            row["model"], row["trace"] = chat.choose(
                "Compare first vs last closed in November 2026. Proceed only for equivalent IDs and "
                "required order under a complete, current, authorized snapshot within budget. "
                "Otherwise clarify.", json.dumps(prompt), ("proceed", "clarify"))
        rows.append(row)
    metrics = {}
    for policy in ["ask_every_time", "pick_first", "trial"] + (["model"] if chat else []):
        decisions = [(row["trial"]["decision"] if policy == "trial" else row[policy], row["expected"])
                     for row in rows]
        metrics[policy] = {
            "correct": sum(a == b for a, b in decisions),
            "unnecessary_clarify": decisions.count(("clarify", "proceed")),
            "missed_clarify": decisions.count(("proceed", "clarify")),
            "errors": sum(a is None for a, _ in decisions),
        }
    return {"metrics": metrics, "mean_us": sum(row["elapsed_us"] for row in rows)/len(rows), "rows": rows}


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--model", action="store_true")
    args = parser.parse_args()
    chat = None
    if args.model:
        from local_chat import LocalChat
        chat = LocalChat()
    report = run(chat)
    args.output.write_text(json.dumps(report, indent=2))
    print(report["metrics"], report["mean_us"])
