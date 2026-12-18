#!/usr/bin/env python3
"""Check complete JSONL logs from probe_personal_desk_local.py and print a compact JSON report.

Keep failed trials. Do not copy replies, stderr, work paths, IDs or workspace
fingerprints into this report. Inputs must come from the synthetic probe.
"""
import argparse
import hashlib
import json
from pathlib import Path


def digest(path):
    checksum = hashlib.sha256()
    with path.open("rb") as source:
        for chunk in iter(lambda: source.read(2**20), b""):
            checksum.update(chunk)
    return checksum.hexdigest()


def require(condition, message):
    if not condition:
        raise ValueError(message)


def check_digest(value):
    require(len(value) == 64 and all(c in "0123456789abcdef" for c in value), "invalid SHA-256")
    return value


def read_log(path):
    raw = path.read_bytes()
    rows = [json.loads(line) for line in raw.splitlines()]
    require(len(rows) >= 3 and "failed" in rows[-1], "incomplete run")
    first, *measurements, end = rows
    conditions = {k: check_digest(first[k]) for k in ("modelSha256", "serverSha256")}
    conditions["context"] = first["context"]
    report = {"kianaSha256": check_digest(first["kianaSha256"]), "maxTurns": first["maxTurns"],
              "logSha256": hashlib.sha256(raw).hexdigest()}
    if "probeSha256" in first:
        report["probeSha256"] = check_digest(first["probeSha256"])
    if "exactJson" in first:
        report["exactJson"] = first["exactJson"]
    checks = end["checks"]
    require(checks and all(isinstance(value, bool) for value in checks.values()), "invalid check results")
    failed = [name for name, passed in checks.items() if not passed]
    require(failed == end["failed"], "failed list differs from the checks")
    cases = {}
    receipts = {}
    supplementary = 0
    for row in measurements:
        if "case" in row:
            name = row["case"]
            require(name not in cases, "duplicate case")
            require(type(row["requests"]) is int and row["requests"] >= 0, "invalid request count")
            case = {key: row[key] for key in ("exit", "requests", "observedTools")}
            for key in ("elapsedMs", "plannerRequests"):
                if key in row:
                    case[key] = row[key]
            if "checks" in row:
                for label, result in row["checks"].items():
                    require(checks[name + "." + label] is result, "case checks differ from final results")
                case["checks"] = row["checks"]
            if "replyObservation" in row:
                reply = row["replyObservation"]
                require(type(reply["code"]) is int and type(reply["chars"]) is int and reply["chars"] >= 0
                        and type(reply["numberPresent"]) is bool, "invalid answer observation")
                require(all(key in case["checks"] for key in ("answer", "bound", "private", "noModel")),
                        "missing answer checks")
                require(not case["checks"]["answer"] or (reply["numberPresent"] and reply["chars"] >= 5
                                                         and reply["code"] == 0), "inconsistent exact answer")
                case["replyObservation"] = {k: reply[k] for k in ("code", "chars", "numberPresent")}
            if any(tag in row.get("reply", "").lower() for tag in (
                    "<pm-home", "<pm-portfolio", "<personal-agenda", "<personal-facts")):
                case["rawTagsInExcerpt"] = True
            cases[name] = case
        elif "project" in row:
            name = row["project"]
            require(name not in receipts, "duplicate receipt")
            receipt = {key: row[key] for key in ("state", "lifecycle")}
            progress = row["progress"]
            for key in ("milestones", "workerStatus", "stopReason", "leadTokens", "workerTokens",
                        "toolCalls", "checks", "escalated"):
                if progress.get(key) is not None:
                    receipt[key] = progress[key]
            if progress.get("checkResults") is not None:
                receipt["checkResults"] = [{key: item[key] for key in ("family", "status")}
                                           for item in progress["checkResults"]]
            receipts[name] = receipt
        elif "supplementaryRequests" in row:
            groups = [k for k in ("readComparison", "topicComparison") if k in row]
            require(len(groups) == 1 and groups[0] not in report, "unexpected or duplicate comparison")
            key = groups[0]
            scores = row[key]
            columns = list(scores.values())
            require(columns and all(isinstance(col, list) and len(col) == len(columns[0])
                                    and all(isinstance(v, bool) for v in col) for col in columns),
                    "comparison is not paired")
            count = sum(map(len, columns))
            require(count == row["supplementaryRequests"], "supplementary count mismatch")
            supplementary += count
            report[key] = scores
        elif "skipped" in row:
            report.setdefault("skipped", []).append(row["skipped"])
        else:
            raise ValueError("unknown record")
    require(cases and sum(case["requests"] for case in cases.values()) == end["requests"],
            "CLI request count mismatch")
    report.update(cliRequests=end["requests"], checks=len(checks), failed=failed, cases=cases,
                  receipts=receipts, supplementaryRequests=supplementary)
    if all("elapsedMs" in case for case in cases.values()):
        report["cliElapsedMs"] = sum(case["elapsedMs"] for case in cases.values())
    return conditions, report


def summarize(paths, kiana=None):
    expected = {}
    if kiana:
        expected = {"kianaSha256": digest(kiana),
                    "probeSha256": digest(Path(__file__).with_name("probe_personal_desk_local.py"))}
    runs = {}
    common = None
    for path in paths:
        require(path.stem not in runs, "ambiguous log names")
        conditions, summary = read_log(path)
        require(common is None or common == conditions, "different model, server or context window")
        for key, value in expected.items():
            require(summary.get(key) == value, f"{path.name} does not match {key}")
        common = conditions
        runs[path.stem] = summary
    require(common, "no runs")
    return {**common, "runs": runs}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--kiana", type=Path,
                        help="Also require all logs to match this binary and the current probe script")
    parser.add_argument("logs", type=Path, nargs="+")
    args = parser.parse_args()
    try:
        result = summarize(args.logs, args.kiana)
    except (OSError, ValueError, TypeError, AttributeError, KeyError) as error:
        parser.error(f"Cannot summarize probe logs: {error}")
    print(json.dumps(result, ensure_ascii=False, indent=2))


if __name__ == "__main__":
    main()
