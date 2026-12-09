#!/usr/bin/env python3
"""Run the six SWE Pro controls serially. Retire only images acquired by this queue."""
import argparse
import json
import shutil
import subprocess
from pathlib import Path

from controls import run_control
from prepare import IMAGE_LOCK, REGISTRY, SELECTION, SOURCE, atomic_json, read_lock, verify_inputs


def verified_pair(directory, task, image):
    from controls import controls_verifier
    from public_verifier import PUBLIC_VERIFIER
    pair=[]
    for kind, expected in (("oracle", "1"), ("nop", "0")):
        try:
            result = json.loads((directory / kind / "result.json").read_text())
        except FileNotFoundError:
            return False
        if (result.get("verified") is not True or result.get("control") != kind or
            result.get("image") != image or result.get("task") != task or result.get("reward") != expected):
            return False
        pair.append(result)
    # Public controls are exclusively admitted through their registered task/attempt.
    return controls_verifier(pair)!=PUBLIC_VERIFIER


def evaluate(row, root, lock, args):
    key = row["id"]
    meta = lock[key]
    image = REGISTRY + "@" + meta["image_digest"]
    directory = args.output / key
    for previous in [*args.reuse, *sorted(directory.glob("attempt-*"))]:
        if verified_pair(previous, key, image):
            return {"status": "verified", "evidence": str(previous), "reused": True}
    cached = subprocess.run(["docker", "image", "inspect", image], stdout=subprocess.DEVNULL,
                            stderr=subprocess.PIPE, text=True)
    if cached.returncode and "no such" not in cached.stderr.lower():
        raise RuntimeError(cached.stderr.strip())
    acquired = False
    try:
        if cached.returncode:
            free = shutil.disk_usage(args.disk).free
            reserve = args.reserve_gib * 1024**3
            estimate = 4 * meta["compressed_layer_bytes"]
            if free < reserve + estimate:
                return {"status": "awaiting_disk", "available_bytes": free,
                        "reserve_bytes": reserve, "estimated_layer_bytes_unpacked": estimate}
            subprocess.run(["docker", "pull", "--platform", "linux/amd64", image], check=True,
                           timeout=1800, stdout=subprocess.DEVNULL)
            acquired = True
        directory.mkdir(parents=True, exist_ok=True)
        attempt = directory / f"attempt-{max((int(p.name[8:]) for p in directory.glob('attempt-*')), default=0)+1}"
        attempt.mkdir()
        results = [run_control(root / "tasks" / key, image, kind, attempt / kind, args.timeout)
                   for kind in ("oracle", "nop")]
        return {"status": "verified" if all(results) else "control_mismatch", "evidence": str(attempt)}
    finally:
        if acquired and not args.keep_images:
            # Non-forced deletion preserves any image in active use; Docker also
            # retains layers shared with separately referenced images.
            result = subprocess.run(["docker", "image", "rm", image], capture_output=True, text=True)
            if result.returncode:
                print(f"Retained {image}: {result.stderr.strip()}", flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--source", type=Path, default=SOURCE)
    parser.add_argument("--image-lock", type=Path, default=IMAGE_LOCK)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--reuse", action="append", type=Path, default=[], help="existing control evidence directory")
    parser.add_argument("--disk", type=Path, default=Path("/"), help="Docker engine backing filesystem mount point")
    parser.add_argument("--reserve-gib", type=float, default=10.0)
    parser.add_argument("--timeout", type=int, default=3000, help="seconds per control")
    parser.add_argument("--keep-images", action="store_true")
    args = parser.parse_args()
    if args.reserve_gib < 0 or args.timeout <= 0:
        parser.error("invalid reserve or timeout")
    selection = json.loads(SELECTION.read_text())
    root = verify_inputs(args.source, selection)
    lock = read_lock(selection, args.image_lock)
    rows = [r for r in selection["tasks"] if r["split"] == "calibration"]
    missing = [r["id"] for r in rows if r["id"] not in lock]
    if missing:
        parser.exit(1, f"Missing {len(missing)} image digests. Run prepare.py --freeze-images first.\n")
    args.output.mkdir(parents=True, exist_ok=True)
    report = {r["id"]: {"status":"pending"} for r in rows}
    for r in rows:
        try:
            report[r["id"]] = evaluate(r, root, lock, args)
        except (OSError, RuntimeError, subprocess.SubprocessError) as exc:
            report[r["id"]] = {"status":"control_error", "error":str(exc)}
        atomic_json(args.output / "queue_report.json", report)
        print(r["id"], report[r["id"]]["status"], flush=True)
    return 0 if all(item["status"] == "verified" for item in report.values()) else 1


if __name__ == "__main__":
    raise SystemExit(main())
