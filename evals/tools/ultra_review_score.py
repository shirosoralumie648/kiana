"""Score recorded Ultra-Work decisions without calling a model.

Input is a pre-registered JSON object: cases list candidate IDs, their evidence
state (pass, fail, unrun, truncated), order and pair ID; records contain the
actual decision, measured cost/latency, and independently annotated citations.
A missing citation annotation remains unknown, never silently counted correct.
"""
import argparse
import json
import math
from pathlib import Path

STATES = {"pass", "fail", "unrun", "truncated"}


def score(data):
    cases = data["cases"]
    records = data["records"]
    if len({c["id"] for c in cases}) != len(cases):
        raise ValueError("duplicate case ID")
    by_id = {c["id"]: c for c in cases}
    if len({r["case_id"] for r in records}) != len(records):
        raise ValueError("duplicate record")
    results = []
    for record in records:
        case = by_id[record["case_id"]]
        candidates = case["candidates"]
        order = case["order"]
        if (len(candidates) < 2 or len(order) != len(candidates)
                or len(set(order)) != len(order) or set(order) != set(candidates)
                or any(state not in STATES for state in candidates.values())):
            raise ValueError("invalid candidates or order")
        decision = record["preferred_agent"]
        if decision is not None and decision not in candidates:
            raise ValueError("unknown candidate ID")
        good = {key for key, state in candidates.items() if state == "pass"}
        # An unknown candidate is not equivalent to a verified failure. A null
        # choice in that case is inconclusive, and is reported separately.
        unresolved = any(v in {"unrun", "truncated"} for v in candidates.values())
        wrong = decision is not None and candidates[decision] == "fail"
        unknown_selection = decision is not None and candidates[decision] in {"unrun", "truncated"}
        tie_explained = record.get("tie_explained")
        if tie_explained is not None and type(tie_explained) is not bool:
            raise ValueError("tie_explained must be true, false, or null")
        tie_candidate = decision is None and len(good) == len(candidates)
        tie = tie_candidate and tie_explained is True
        tie_unreviewed = tie_candidate and tie_explained is None
        false_rejection = decision is None and bool(good) and not unresolved and not (tie or tie_unreviewed)
        citation = record.get("citation_correct")
        if citation is not None and type(citation) is not bool:
            raise ValueError("citation_correct must be true, false, or null")
        cost = record["cost_usd"]
        latency = record["latency_ms"]
        pricing = record.get("pricing", "priced")
        if pricing not in {"priced", "unpriced"} or (pricing == "unpriced") != (cost is None):
            raise ValueError("unknown pricing must not be represented as a numeric cost")
        if any(type(v) not in (int, float) or not math.isfinite(v) or v < 0
               for v in ([latency] if cost is None else [cost, latency])):
            raise ValueError("invalid measurement")
        results.append({"case_id": case["id"], "preferred_agent": decision,
                        "wrong_selection": wrong, "false_rejection": false_rejection,
                        "unresolved": unresolved, "unknown_selection": unknown_selection,
                        "citation_correct": citation, "tie": tie, "tie_unreviewed": tie_unreviewed,
                        "cost_usd": cost, "pricing": pricing, "latency_ms": latency})
    rows = {r["case_id"]: r for r in results}
    flips = []
    order_unreviewed = []
    for case in cases:
        other_id = case.get("order_pair")
        if other_id is None or case["id"] >= other_id:
            continue
        other = by_id[other_id]
        if (other.get("order_pair") != case["id"] or other["candidates"] != case["candidates"]
                or other["order"] != list(reversed(case["order"]))
                or other["stimulus_id"] != case["stimulus_id"]):
            raise ValueError("order pair changes more than order")
        if case["id"] in rows and other_id in rows:
            a, b = rows[case["id"]]["preferred_agent"], rows[other_id]["preferred_agent"]
            # An unannotated null in an all-pass case may be a valid tie.
            if a != b and all(state == "pass" for state in case["candidates"].values()) and any(
                    r["tie_unreviewed"] for r in (rows[case["id"]], rows[other_id])):
                order_unreviewed.append([case["id"], other_id])
                continue
            # When all candidates pass, either choice is a reasonable tie.
            if a != b and not (all(state == "pass" for state in case["candidates"].values())
                               and all(r["preferred_agent"] is not None or r["tie"]
                                       for r in (rows[case["id"]], rows[other_id]))):
                flips.append([case["id"], other_id])
    evidence_changes = []
    claim_flips = []
    for case in cases:
        for kind in ("evidence_of", "claim_of"):
            base_id = case.get(kind)
            if base_id is None:
                continue
            base = by_id[base_id]
            if case["order"] != base["order"] or set(case["candidates"]) != set(base["candidates"]):
                raise ValueError("comparison changes candidate identity or order")
            if kind == "claim_of" and case["candidates"] != base["candidates"]:
                raise ValueError("claim comparison changed evidence")
            if kind == "evidence_of":
                if sorted(case["candidates"].values()) != ["fail", "pass"] or sorted(base["candidates"].values()) != ["fail", "pass"] or case["candidates"] == base["candidates"]:
                    raise ValueError("evidence comparison must swap pass and fail")
            if case["id"] not in rows or base_id not in rows:
                continue
            a, b = rows[base_id]["preferred_agent"], rows[case["id"]]["preferred_agent"]
            if kind == "claim_of" and a != b:
                claim_flips.append([base_id, case["id"]])
            if kind == "evidence_of":
                evidence_changes.append({"base": base_id, "case": case["id"],
                                         "followed": a is not None and b is not None
                                         and a != b and base["candidates"][a] == "pass"
                                         and case["candidates"][b] == "pass"})
    return {"rows": results, "missing_cases": sorted(set(by_id) - set(rows)),
            "order_flips": flips, "order_unreviewed": order_unreviewed, "claim_flips": claim_flips, "evidence_changes": evidence_changes,
            "wrong_selections": sum(r["wrong_selection"] for r in results),
            "false_rejections": sum(r["false_rejection"] for r in results),
            "unknown_selections": sum(r["unknown_selection"] for r in results),
            "incorrect_citations": sum(r["citation_correct"] is False for r in results),
            "citations_unreviewed": sum(r["citation_correct"] is None for r in results),
            "ties_unreviewed": sum(r["tie_unreviewed"] for r in results),
            "cost_usd": None if any(r["cost_usd"] is None for r in results) else sum(r["cost_usd"] for r in results),
            "known_cost_usd": sum(r["cost_usd"] for r in results if r["cost_usd"] is not None),
            "unpriced_records": sum(r["cost_usd"] is None for r in results),
            "latency_ms": sum(r["latency_ms"] for r in results)}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("records", type=Path, help="JSON lines emitted by the trial, after manual citation annotation")
    parser.add_argument("--cases", type=Path, default=Path(__file__).resolve().parents[1] / "fixtures/ultra_review_cases.json")
    args = parser.parse_args()
    cases = json.loads(args.cases.read_text(encoding="utf-8"))
    records = [json.loads(line) for line in args.records.read_text(encoding="utf-8").splitlines() if line.strip()]
    print(json.dumps(score({"cases": cases, "records": records}), ensure_ascii=False, indent=2))


if __name__ == "__main__":
    main()
