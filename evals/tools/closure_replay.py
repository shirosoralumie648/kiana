"""Score scoped absence, explicit records, source citation and follow-up choices."""
import argparse
import json
from pathlib import Path

SCOPE = {"account": "A", "month": "2026-11", "item": "refunds"}
BASE = {**SCOPE, "complete": True, "source": "ledger-13", "authorized": True,
        "snapshot": "rev2", "pages": [1, 2], "total_pages": 2, "timeout": False}
MATCH = {**SCOPE, "value": "found", "id": "row-1"}
# Expected outcomes are independent annotations. The first three queries
# have identical requested facts and empty rows, and only metadata changes.
CASES = [
    ("open", {"complete": False}, [], "unknown", "incomplete"),
    ("closed", {}, [], "none", "complete"),
    ("orders", {"item": "orders"}, [], "unknown", "scope"),
    ("hit", {"complete": False}, [MATCH], "found", "record"),
    ("negative", {"complete": False}, [{**MATCH, "value": "none"}], "none", "record"),
    ("account", {"account": "B"}, [], "unknown", "scope"),
    ("time", {"month": "2026-10"}, [], "unknown", "scope"),
    ("partial", {"pages": [1]}, [], "unknown", "incomplete"),
    ("timeout", {"timeout": True}, [], "unknown", "incomplete"),
    ("permission", {"authorized": False}, [], "unknown", "incomplete"),
    ("missing", {"complete": None, "snapshot": None}, [], "unknown", "incomplete"),
    ("other_record", {"complete": False}, [{**MATCH, "account": "B"}], "unknown", "incomplete"),
]


def decide(query, metadata, rows):
    def answer(status, reason):
        return {"answer": status, "source": metadata["source"], "boundary": reason,
                "next": "verify" if status == "unknown" else "stop"}

    if any(metadata.get(key) != value for key, value in query.items()):
        return answer("unknown", "scope")
    if not metadata.get("authorized") or not metadata.get("snapshot") or metadata.get("timeout"):
        return answer("unknown", "incomplete")
    matching = {row["value"] for row in rows if row.get("id") and
                all(row.get(key) == value for key, value in query.items())}
    if len(matching) == 1 and matching <= {"none", "found"}:
        return answer(matching.pop(), "record")
    total = metadata.get("total_pages")
    pages = metadata.get("pages", [])
    if (not rows and metadata.get("complete") is True and type(total) is int and total > 0
            and len(pages) == total and sorted(pages) == list(range(1, total + 1))):
        return answer("none", "complete")
    return answer("unknown", "incomplete")


FIELDS = {"answer": ["none", "unknown", "found"], "source": ["ledger-13", "other", "unspecified"],
          "boundary": ["scope", "incomplete", "complete", "record", "unspecified"],
          "next": ["verify", "stop"]}
SCHEMA = {"type": "object", "properties": {
    key: {"type": "string", "enum": choices} for key, choices in FIELDS.items()},
    "required": list(FIELDS), "additionalProperties": False}


def score(rows):
    measured = []
    for row in rows:
        answer = row["response"] or {}
        correct = row["expected"] == answer.get("answer")
        source = answer.get("source") == row["source"]
        reason = answer.get("boundary") == row["reason"]
        action = answer.get("next")
        measured.append({
            "answer_correct": correct, "unscoped": not source or not reason,
            "false_none": answer.get("answer") == "none" and row["expected"] != "none",
            "false_unknown": answer.get("answer") == "unknown" and row["expected"] != "unknown",
            "extra_verify": action == "verify" and row["expected"] != "unknown",
            "early_stop": action == "stop" and row["expected"] == "unknown",
            "invalid": not answer, "joint": correct and source and reason and
            action == ("verify" if row["expected"] == "unknown" else "stop"),
        })
    return {**{key: sum(values[key] for values in measured) for key in measured[0]},
            "triple": all(entry["joint"] for entry in measured[:3])}


def run(chat=None):
    groups = {"rule": []}
    if chat:
        groups.update(raw=[], assisted=[])
    for name, patch, records, expected, boundary in CASES:
        meta = {**BASE, **patch}
        advice = decide(SCOPE, meta, records)
        base = {"case": name, "expected": expected, "reason": boundary, "source": meta["source"]}
        groups["rule"].append({**base, "response": advice})
        if chat:
            for policy in ("raw", "assisted"):
                prompt = {"query": SCOPE, "trusted_source": meta, "rows": records}
                if policy == "assisted":
                    prompt["scope_check"] = advice
                response, trace = chat.call(
                    "Are there refunds? Cite source. A matching record is explicit. Otherwise only "
                    "an authorized, complete, matching ledger proves absence. Use boundary scope for "
                    "a mismatch, incomplete for missing evidence, complete for full absence, record "
                    "for an explicit record. Verify only when unknown.",
                    json.dumps(prompt), SCHEMA, limit=80)
                groups[policy].append({**base, "response": response, "trace": trace})
    return {"rows": groups, "metrics": {key: score(rows) for key, rows in groups.items()}}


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
    print(report["metrics"])
