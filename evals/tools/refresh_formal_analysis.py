"""Read new formal ledger snapshots and publish paired/usage analyses at their existing paths.

By default this polls until all 900 formal cells have terminal receipts. --once
checks one snapshot and returns nonzero on failure. Each report file is replaced
atomically; the publication record is replaced last, after all four files.
"""
import argparse
from contextlib import ExitStack
import fcntl
import hashlib
import json
import math
import os
from pathlib import Path
import sys
from tempfile import NamedTemporaryFile
import time

import compare_formal
import evo_grade_review
import formal_efficiency
import formal_report
import formal_usage


REPO = Path(__file__).resolve().parents[2]
REPORTS = Path("/data/kiana-evals/reports")
PAIRED = REPO / "reports/evaluations/formal-900-paired-2026-12-01"
REPORT_KEYS = ("paired_json", "paired_markdown", "usage_json", "usage_markdown")


def sha(data):
    return hashlib.sha256(data).hexdigest()


ANALYSIS_SHA = {Path(f).name:sha(Path(f).read_bytes()) for f in
                (__file__,compare_formal.__file__,formal_usage.__file__,formal_report.__file__,
                 formal_usage.cost.__file__,evo_grade_review.__file__,formal_efficiency.__file__,
                 formal_usage.swe_trace_binding.__file__,formal_usage.swe_grader_timing.__file__)}


def json_text(data):
    return json.dumps(data, ensure_ascii=False, indent=2, allow_nan=False) + "\n"


def load_optional(path):
    try:
        data = json.loads(path.read_bytes())
        return data if isinstance(data, dict) else {}
    except (FileNotFoundError, ValueError):
        return {}


def stage_and_publish(outputs):
    # Stage in each destination's filesystem. Failure during calculation or
    # staging preserves the last publication. A torn rename sequence leaves
    # the previous publication record in place and is repaired on the next poll.
    staged = []
    with ExitStack() as cleanup:
        for path, contents in outputs:
            path.parent.mkdir(parents=True, exist_ok=True)
            with NamedTemporaryFile(dir=path.parent, delete=False) as stream:
                tmp = Path(stream.name)
                cleanup.callback(tmp.unlink, missing_ok=True)
                stream.write(contents)
                stream.flush()
                os.fsync(stream.fileno())
            staged.append((tmp, path))
        for tmp, path in staged:
            os.replace(tmp, path)


def validate_paths(args, rows):
    outputs = [getattr(args,key).resolve() for key in (*REPORT_KEYS,"state","cache")]
    outputs.append(args.lock.resolve())
    source_runs = {Path(r["run"]).resolve() for r in rows if r.get("run")}
    forbidden = {args.report.resolve(),args.tariff.resolve()}
    if len(outputs) != len(set(outputs)) or any(p in forbidden or p.is_relative_to(args.wiretap_root.resolve())
            or any(p.is_relative_to(run) for run in source_runs) for p in outputs):
        raise ValueError("report destinations, cache and state must be distinct and outside source runs and inputs")


def refresh(args):
    content = args.report.read_bytes()
    source_digest = sha(content)
    ledger = json.loads(content)
    rows = ledger["trials"]
    validate_paths(args, rows)
    snapshot_terminal = sum(r["status"] in formal_report.CLOSED for r in rows)
    if (len(rows) != 900 or ledger["total"]["planned"] != len(rows)
            or ledger["total"]["terminal"] != snapshot_terminal):
        raise ValueError("expected consistent coverage for the 900 planned cells")
    finished = snapshot_terminal == len(rows)
    destinations = [getattr(args,k).resolve() for k in REPORT_KEYS]
    identity = {"ledger":str(args.report.resolve()), "ledger_sha256":source_digest,
                "tariff":str(args.tariff.resolve()), "tariff_sha256":sha(args.tariff.read_bytes()),
                "analysis_sha256":ANALYSIS_SHA,
                "trace_root":str(args.wiretap_root.resolve()), "seed":args.seed,"draws":args.bootstrap_draws}
    args.lock.parent.mkdir(parents=True, exist_ok=True)
    with args.lock.open("a") as lock:
        fcntl.flock(lock, fcntl.LOCK_EX)
        # A competing refresher may have read a later input while we waited.
        if args.report.read_bytes() != content:
            raise RuntimeError("ledger changed before acquiring publication lock")
        previous = load_optional(args.state)
        hashes = previous.get("outputs", {})
        if (previous.get("source") == identity and isinstance(hashes,dict)
                and all(p.is_file() and hashes.get(str(p)) == sha(p.read_bytes()) for p in destinations)):
            return finished, False

        paired = compare_formal.compare(ledger, draws=args.bootstrap_draws, seed=args.seed)
        paired["source"] = {"path":identity["ledger"],"sha256":source_digest}
        cache = load_optional(args.cache)
        usage = formal_usage.build(ledger,args.wiretap_root.resolve(),args.tariff.resolve(),cache)
        if usage["tariff_sha256"] != identity["tariff_sha256"]:
            raise RuntimeError("tariff changed during evaluation")
        usage.update(source_report=identity["ledger"], source_report_sha256=source_digest)
        efficiency=formal_efficiency.analyze(ledger,usage)
        usage["conditional_efficiency"]=efficiency
        footer = f"\n<!-- formal-ledger-sha256 {source_digest} -->\n"
        bodies = [json_text(paired),compare_formal.markdown(paired).rstrip()+"\n"+footer,
                  json_text(usage),formal_usage.markdown(usage).rstrip()+"\n\n"+formal_efficiency.markdown(efficiency).rstrip()+"\n"+footer]
        reports = [(path,body.encode()) for path,body in zip(destinations,bodies,strict=True)]
        state = {"schema_version":1,"source":identity, "outputs":{str(p):sha(b) for p,b in reports},
                 "planned":len(rows),"terminal":snapshot_terminal,"finished":finished}
        stage_and_publish([(args.cache,json_text(cache).encode()), *reports, (args.state,json_text(state).encode())])
        return finished, True


def run(args, *, sleep=time.sleep):
    while True:
        try:
            finished, changed = refresh(args)
            if changed:
                print("Formal reports refreshed" + ("; 900 terminal cells" if finished else ""), flush=True)
            if finished or args.once:
                return 0
        except Exception as exc:
            print(f"Refresh failed ({type(exc).__name__}): {exc}", file=sys.stderr, flush=True)
            if args.once:
                return 1
        sleep(args.interval)


def arguments(argv=None):
    p = argparse.ArgumentParser(description=__doc__)
    for name,default in (("report",REPORTS/"formal-900-live.json"),
            ("paired-json",PAIRED.with_suffix(".json")),("paired-markdown",PAIRED.with_suffix(".md")),
            ("usage-json",REPORTS/"formal-900-usage.json"),("usage-markdown",REPO/"target/kiana-eval-reports/three-way-formal-usage.md"),
            ("cache",REPORTS/"formal-usage-cache.json"),("wiretap-root",Path("/data/kiana-evals/wiretap/isolated-actors-dec01")),
            ("tariff",formal_usage.cost.DEFAULT_TARIFF)):
        p.add_argument("--"+name,type=Path,default=default)
    p.add_argument("--state",type=Path,help="Last successfully published hashes. Defaults next to the usage JSON.")
    p.add_argument("--bootstrap-draws",type=int,default=5000)
    p.add_argument("--seed",type=int,default=20261201)
    p.add_argument("--once",action="store_true")
    p.add_argument("--interval",type=float,default=60.0,help="Seconds between polls, also used for retries.")
    a = p.parse_args(argv)
    if not math.isfinite(a.interval) or a.interval <= 0 or a.bootstrap_draws < 2:
        p.error("interval must be positive and bootstrap draws at least two")
    a.state = a.state or a.usage_json.with_suffix(".refresh.json")
    a.lock = a.state.with_suffix(a.state.suffix + ".lock")
    return a


if __name__ == "__main__":
    try:
        raise SystemExit(run(arguments()))
    except KeyboardInterrupt:
        raise SystemExit(130)
