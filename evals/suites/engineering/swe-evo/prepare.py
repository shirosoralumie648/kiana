"""Split pinned SWE-EVO rows into actor inputs and independent evaluator data (requires pyarrow)."""

import argparse
import hashlib
import json
import os
from pathlib import Path
import subprocess
import tempfile

import pyarrow as pa


def encode(data):
    return (json.dumps(data, ensure_ascii=False, indent=2) + "\n").encode()


def materialize(checkout, destination, reserve=False, next_reserve=False):
    selection = json.loads(Path(__file__).with_name("selection.json").read_text())
    revision = subprocess.check_output(["git", "-C", checkout, "rev-parse", "HEAD"], text=True).strip()
    if revision != selection["revision"]:
        raise ValueError("unexpected SWE-EVO revision")
    # Read committed content, regardless of the state of the external checkout.
    source = "hf_out/hf_dataset/test/data-00000-of-00001.arrow"
    data = subprocess.check_output(["git", "-C", checkout, "show", f"{revision}:{source}"])
    rows = pa.ipc.open_stream(data).read_all().to_pylist()
    by_id = {r["instance_id"]: r for r in rows}
    manifest = {"source": selection["source"], "revision": revision, "split": selection["split"],
                "arrow_sha256": hashlib.sha256(data).hexdigest(), "tasks": []}
    if destination.exists():
        raise ValueError(f"output already exists: {destination}")
    destination.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=destination.parent) as tmp:
        stage = Path(tmp, "stage")
        group = "next_reserve_instances" if next_reserve else "reserve_instances" if reserve else "instances"
        for task in selection[group]:
            row = by_id[task]
            public = {key: row[key] for key in ("repo", "base_commit", "problem_statement")}
            if not all(public.values()) or not all(row[k] for k in ("test_patch", "FAIL_TO_PASS", "PASS_TO_PASS", "image")):
                raise ValueError(f"incomplete official task {task}")
            for key, payload in (("actor", public), ("verifier", row)):
                folder = stage / key / task
                folder.mkdir(parents=True)
                (folder / "task.json").write_bytes(encode(payload))
            manifest["tasks"].append({"id": task, "repo": row["repo"], "base": row["base_commit"],
                                      "image_ref": row["image"], "public_sha256": hashlib.sha256(encode(public)).hexdigest(),
                                      "verifier_sha256": hashlib.sha256(encode(row)).hexdigest(),
                                      "fail_to_pass": len(row["FAIL_TO_PASS"]), "pass_to_pass": len(row["PASS_TO_PASS"])})
        (stage / "manifest.json").write_bytes(encode(manifest))
        stage.rename(destination)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("checkout", type=Path)
    parser.add_argument("destination", type=Path)
    group = parser.add_mutually_exclusive_group()
    group.add_argument("--reserve", action="store_true")
    group.add_argument("--next-reserve", action="store_true")
    args = parser.parse_args()
    os.umask(0o077)
    materialize(args.checkout, args.destination, args.reserve, args.next_reserve)
