"""Pure summaries of fixed handoff observations; no missing-value imputation."""
from __future__ import annotations

from collections import Counter, defaultdict
import math
from numbers import Real

ARMS = ("A", "B", "C", "D", "solo", "repair", "polish")
STATUSES = ("ok", "error", "timeout", "missing")
SPLITS = ("dev", "test")
REQUIRED = {"case_id", "family", "split", "repeat", "model", "arm", "status", "passed",
            "omitted", "rework", "elapsed_ms", "cost_usd", "delegated"}


def _number(value, *, nullable=False):
    if value is None and nullable:
        return True
    return isinstance(value, Real) and not isinstance(value, bool) and math.isfinite(value) and value >= 0


def _validate(rows):
    families = {}
    cases = {}
    seen = set()
    for row in rows:
        if not isinstance(row, dict) or not REQUIRED <= row.keys():
            raise ValueError("missing observation fields")
        if any(not isinstance(row[k], str) or not row[k].strip() for k in ("case_id", "family", "model")):
            raise ValueError("invalid identifiers")
        if row["split"] not in SPLITS or row["arm"] not in ARMS or row["status"] not in STATUSES:
            raise ValueError("invalid split, arm, or status")
        if type(row["repeat"]) is not int or row["repeat"] < 0 or type(row["rework"]) is not int or row["rework"] < 0:
            raise ValueError("invalid repeat or rework")
        if type(row["delegated"]) is not bool or row["passed"] is not None and type(row["passed"]) is not bool:
            raise ValueError("invalid delegation or result")
        if row["omitted"] is not None and (type(row["omitted"]) is not int or row["omitted"] < 0):
            raise ValueError("invalid omission count")
        if not _number(row["elapsed_ms"], nullable=True) or not _number(row["cost_usd"], nullable=True):
            raise ValueError("invalid elapsed or cost")
        key = (row["model"], row["split"], row["case_id"], row["repeat"], row["arm"])
        if key in seen:
            raise ValueError("duplicate observation key")
        seen.add(key)
        if row["family"] in families and families[row["family"]] != row["split"]:
            raise ValueError("task family appears in both dev and test")
        families[row["family"]] = row["split"]
        if row["case_id"] in cases and cases[row["case_id"]] != (row["family"], row["split"]):
            raise ValueError("case identity has inconsistent family or split")
        cases[row["case_id"]] = (row["family"], row["split"])


def _summary(rows):
    statuses = Counter(row["status"] for row in rows)
    observed = [row["passed"] for row in rows if row["status"] == "ok" and row["passed"] is not None]
    missing_pass = sum(row["status"] == "ok" and row["passed"] is None for row in rows)
    omissions = [row["omitted"] for row in rows if row["omitted"] is not None]
    times = [row["elapsed_ms"] for row in rows if row["elapsed_ms"] is not None]
    costs = [row["cost_usd"] for row in rows if row["cost_usd"] is not None]
    return {
        "rows": len(rows),
        "status_counts": {status: statuses[status] for status in STATUSES},
        "delegation_counts": {"delegated": sum(row["delegated"] for row in rows),
                              "not_delegated": sum(not row["delegated"] for row in rows)},
        "observed_results": len(observed),
        "ok_without_result": missing_pass,
        "pass_rate": sum(observed) / len(observed) if observed else None,
        "omitted_total": sum(omissions) if omissions else None,
        "omitted_unknown": len(rows) - len(omissions),
        "rework_total": sum(row["rework"] for row in rows),
        "elapsed_ms_observed": sum(times) if times else None,
        "elapsed_ms_mean": sum(times) / len(times) if times else None,
        "elapsed_ms_unknown": len(rows) - len(times),
        "cost_usd_observed": sum(costs) if costs else None,
        "cost_usd_mean": sum(costs) / len(costs) if costs else None,
        "cost_usd_unknown": len(rows) - len(costs),
    }


def _pairs(rows, arms, other_delegation):
    grouped = defaultdict(dict)
    for row in rows:
        grouped[(row["case_id"], row["repeat"])][row["arm"]] = row
    complete = []
    unpaired = []
    for (case_id, repeat), group in sorted(grouped.items()):
        reasons = {}
        for arm in arms:
            row = group.get(arm)
            if row is None:
                reasons[arm] = "different_delegation" if (case_id, repeat, arm) in other_delegation else "not_recorded"
            elif row["status"] != "ok":
                reasons[arm] = row["status"]
            elif row["passed"] is None:
                reasons[arm] = "no_result"
        if reasons:
            unpaired.append({"case_id": case_id, "repeat": repeat, "reasons": reasons})
        else:
            complete.append({arm: int(group[arm]["passed"]) for arm in arms})
    if len(arms) == 4:
        names = ("D-B", "D-C", "D-B-C+A")
        values = [(row["D"] - row["B"], row["D"] - row["C"],
                   row["D"] - row["B"] - row["C"] + row["A"]) for row in complete]
    else:
        names = ("repair-polish",)
        values = [(row["repair"] - row["polish"],) for row in complete]
    means = {name: sum(value[i] for value in values) / len(values) if values else None
             for i, name in enumerate(names)}
    return {"complete_pairs": len(complete), "mean_pass_differences": means,
            "unpaired_count": len(unpaired), "unpaired": unpaired}


def summarize(rows: list[dict]) -> dict:
    """Group by model/split; compare only same-case/repeat complete outcomes.

    A/B/C/D and repair/polish are additionally separated by observed
    delegation. Cost and elapsed totals include observed values only; unknown
    counts prevent interpreting them as complete spending or time.
    """
    if not isinstance(rows, list):
        raise ValueError("rows must be a list")
    _validate(rows)
    groups = defaultdict(list)
    for row in rows:
        groups[(row["model"], row["split"])].append(row)
    result = []
    for (model, split), group in sorted(groups.items()):
        entry = {"model": model, "split": split, "ordinary": {}, "contrast": {},
                 "solo": _summary([r for r in group if r["arm"] == "solo"])}
        for delegated, label in ((True, "delegated"), (False, "not_delegated")):
            own = [r for r in group if r["delegated"] == delegated]
            other = {(r["case_id"], r["repeat"], r["arm"]) for r in group if r["delegated"] != delegated}
            for name, arms in (("ordinary", ("A", "B", "C", "D")), ("contrast", ("repair", "polish"))):
                selected = [r for r in own if r["arm"] in arms]
                entry[name][label] = {"arms": {arm: _summary([r for r in selected if r["arm"] == arm]) for arm in arms},
                                      "paired": _pairs(selected, arms, other)}
        result.append(entry)
    return {"groups": result}
