"""Verify configured thinking levels on the actual requests from three isolated CLIs."""

import argparse
from concurrent.futures import ThreadPoolExecutor
import hashlib
import itertools
import json
import os
from pathlib import Path
import subprocess
import tempfile

from harbor_receipts import write_json
from native_work import DockerTrial, MODEL_CATALOG, NativeProtocolError


def get_requests(trace):
    requests = []
    for path in sorted(trace.glob("turn-*.req.json")):
        stem = path.name.split(".")[0]
        req = json.loads(path.read_text())
        meta = trace / (stem + ".meta.json")
        meta = json.loads(meta.read_text()) if meta.exists() else {}
        requests.append({
            "turn": stem, "model": req.get("model"),
            "effort": (req.get("reasoning") or req.get("output_config") or {}).get("effort"),
            "thinking": req.get("thinking"), "http_status": meta.get("status_code"),
            "returned_model": (meta.get("response_summary") or {}).get("model"),
        })
    return requests


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--output", type=Path, required=True)
    p.add_argument("--wiretap-root", type=Path, required=True)
    p.add_argument("--env-file", type=Path, required=True)
    p.add_argument("--network", required=True)
    p.add_argument("--base-url", required=True)
    p.add_argument("--image", default="kiana-eval-native:20261201")
    p.add_argument("--workers", type=int, default=3)
    p.add_argument("--timeout", type=int, default=240)
    args = p.parse_args()
    os.umask(0o077)
    if subprocess.check_output(["docker", "network", "inspect", "--format", "{{.Internal}}", args.network], text=True).strip() != "true":
        p.error("probe network must be internal")
    for line in args.env_file.read_text().splitlines():
        key, sep, value = line.partition("=")
        if sep and key.strip() in ("OPENAI_API_KEY", "ANTHROPIC_AUTH_TOKEN"):
            os.environ[key.strip()] = value.strip()
    image = subprocess.check_output(["docker", "image", "inspect", "--format", "{{.Id}}", args.image], text=True).strip()
    profiles = json.loads(MODEL_CATALOG.read_text())
    jobs = list(itertools.product(("low", "high", "ultra"), profiles, ("kiana", "codex", "claude-code")))
    args.output.mkdir(mode=0o700, parents=True, exist_ok=False)
    write_json(args.output / "plan.json", {"cells": jobs, "image": image, "gateway": args.base_url,
               "timeout_seconds": args.timeout, "network": args.network,
               "profile_sha256": hashlib.sha256(MODEL_CATALOG.read_bytes()).hexdigest()})

    def run(job):
        level, model, product = job
        expected = profiles[model]["ultraEffort"] if level == "ultra" else level
        tag = "__".join([args.output.name, model.split("/")[-1], product, level])
        out, trace = args.output / tag, args.wiretap_root / tag
        if trace.exists():
            raise ValueError("wiretap identity already used: " + tag)
        with tempfile.TemporaryDirectory() as seed:
            trial = DockerTrial(Path(seed), out, product, model, image, args.base_url.rstrip("/") + "/trial/" + tag,
                                args.timeout, args.network, level)
            try:
                trial.client.turn("Reply with OK. Do not use tools.")
                status = "completed"
            except subprocess.TimeoutExpired:
                status = "timeout"
            except NativeProtocolError:
                status = "product_error"
        reqs = get_requests(trace)
        verified = status == "completed" and bool(reqs) and all(
            r["model"] == model and r["returned_model"] == model and r["effort"] == expected
            and 200 <= (r["http_status"] or 0) < 300 for r in reqs)
        record = dict(product=product, model=model, requested=level, expected=expected,
                      status=status, requests=reqs, verified=verified)
        write_json(out / "probe.json", record)
        print(tag, status, verified, flush=True)
        return record

    with ThreadPoolExecutor(max_workers=args.workers) as pool:
        rows = list(pool.map(run, jobs))
    write_json(args.output / "report.json", {"planned": len(jobs), "verified": sum(r["verified"] for r in rows), "cells": rows})
    return int(not all(r["verified"] for r in rows))


if __name__ == "__main__":
    raise SystemExit(main())
