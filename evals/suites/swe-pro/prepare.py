#!/usr/bin/env python3
"""Verify the frozen SWE Pro inputs and optionally materialize digest-pinned Harbor suites."""
import argparse
import base64
from concurrent.futures import ThreadPoolExecutor
import hashlib
import json
from pathlib import Path
import shutil
import subprocess
import tempfile
import time

SELECTION = Path(__file__).with_name("selection.json")
REGISTRY = "ghcr.io/scaleapi/swe-bench_pro-v2"
SOURCE = Path("/data/kiana-evals/datasets/swe-bench-pro-66f9276")
IMAGE_LOCK = Path(__file__).with_name("images.json")


def atomic_json(path, value):
    path.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.NamedTemporaryFile(mode="w", encoding="utf-8", dir=path.parent, delete=False) as out:
        json.dump(value, out, indent=2)
        out.write("\n")
    Path(out.name).replace(path)


def verify_inputs(source, selection):
    revision = subprocess.check_output(["git", "-C", source, "rev-parse", "HEAD"], text=True).strip()
    if revision != selection["revision"]:
        raise ValueError(f"unexpected dataset revision: {revision}")
    root = source / "v2"
    checksums = (root / "SHA256SUMS").read_bytes()
    if hashlib.sha256(checksums).hexdigest() != selection["source_checksums_sha256"]:
        raise ValueError("upstream checksum manifest differs from freeze")
    manifest = {}
    for line in checksums.decode().splitlines():
        digest, path = line.split("  ", 1)
        manifest[path] = digest
    seen = set()
    for row in selection["tasks"]:
        key = row["id"]
        if Path(key).name != key or key in seen or row["image_tag"] != f"{REGISTRY}:{key}":
            raise ValueError(f"invalid frozen task: {key}")
        seen.add(key)
        task = root / "tasks" / key
        expected = {p for p in manifest if p.startswith(f"tasks/{key}/")}
        actual = {p.relative_to(root).as_posix() for p in task.rglob("*") if p.is_file() or p.is_symlink()}
        if not expected or actual != expected:
            raise ValueError(f"{key}: missing or additional files")
        for name in sorted(expected):
            content = root / name
            if content.is_symlink() or hashlib.sha256(content.read_bytes()).hexdigest() != manifest[name]:
                raise ValueError(f"checksum mismatch: {name}")
    return root


def image_descriptor(row):
    tag = row["image_tag"]
    for attempt in range(3):
        try:
            result = subprocess.check_output(["docker", "manifest", "inspect", "-v", tag],
                                             timeout=60, stderr=subprocess.PIPE)
            break
        except (subprocess.CalledProcessError, subprocess.TimeoutExpired):
            if attempt == 2:
                raise
            time.sleep(1 + attempt)
    info = json.loads(result)
    entries = info if isinstance(info, list) else [info]
    matches = [e for e in entries if e.get("Descriptor", {}).get("platform", {}).get("architecture") == "amd64"
               and e["Descriptor"]["platform"].get("os") == "linux"]
    if len(matches) != 1:
        raise ValueError(f"{tag}: expected one linux/amd64 manifest, got {len(matches)}")
    info = matches[0]
    descriptor = info["Descriptor"]
    raw = base64.b64decode(info["Raw"], validate=True)
    digest = "sha256:" + hashlib.sha256(raw).hexdigest()
    if descriptor["digest"] != digest or descriptor["platform"]["architecture"] != "amd64" or descriptor["platform"]["os"] != "linux":
        raise ValueError(f"{tag}: registry digest or platform mismatch")
    return {"image_digest": digest, "compressed_layer_bytes": sum(x["size"] for x in json.loads(raw)["layers"])}


def freeze_images(selection, path):
    current = {"revision": selection["revision"], "tasks": read_lock(selection, path)}
    atomic_json(path, current)
    missing = [row for row in selection["tasks"] if row["id"] not in current["tasks"]]
    with ThreadPoolExecutor(max_workers=4) as pool:
        results = pool.map(image_descriptor, missing)
        for row, value in zip(missing, results):
            current["tasks"][row["id"]] = value
            atomic_json(path, current)
            print(row["id"], value["image_digest"], value["compressed_layer_bytes"], flush=True)


def read_lock(selection, path):
    # The first registry pass wrote digests in selection.json; newer runs write
    # images.json. Refuse divergent digests when evidence exists in both files.
    fields = ("image_digest", "compressed_layer_bytes")
    digests = {row["id"]: {k: row[k] for k in fields}
               for row in selection["tasks"] if all(k in row for k in fields)}
    if path.exists():
        current = json.loads(path.read_text())
        if current["revision"] != selection["revision"]:
            raise ValueError("image lock belongs to another revision")
        for key, value in current["tasks"].items():
            if key in digests and digests[key] != value:
                raise ValueError(f"conflicting image lock for {key}")
            digests[key] = value
    return digests


def materialize(root, selection, lock, out, split):
    if out.exists():
        raise ValueError(f"output already exists: {out}")
    out.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=out.parent) as staging:
        dest = Path(staging) / "suite"
        dest.mkdir()
        for row in selection["tasks"]:
            if row["split"] != split:
                continue
            task = dest / row["id"]
            digest = lock[row["id"]]["image_digest"]
            if not digest.startswith("sha256:") or len(digest) != 71:
                raise ValueError(f"invalid image digest for {row['id']}")
            shutil.copytree(root / "tasks" / row["id"], task)
            for rel in ("task.toml", "environment/Dockerfile"):
                file = task / rel
                s = file.read_text()
                if s.count(row["image_tag"]) != 1:
                    raise ValueError(f"expected one upstream image reference in {file}")
                file.write_text(s.replace(row["image_tag"], REGISTRY + "@" + digest))
        dest.rename(out)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--source", type=Path, default=SOURCE)
    parser.add_argument("--image-lock", type=Path, default=IMAGE_LOCK)
    parser.add_argument("--freeze-images", action="store_true", help="resolve amd64 manifests only, without pulling layers")
    parser.add_argument("--materialize", type=Path, help="new directory for a pinned Harbor suite")
    parser.add_argument("--split", choices=["calibration", "formal"], default="calibration")
    args = parser.parse_args()
    selection = json.loads(SELECTION.read_text())
    root = verify_inputs(args.source, selection)
    print("verified", len(selection["tasks"]), "tasks at", selection["revision"], flush=True)
    if args.freeze_images:
        freeze_images(selection, args.image_lock)
    if args.materialize:
        materialize(root, selection, read_lock(selection, args.image_lock), args.materialize, args.split)


if __name__ == "__main__":
    main()
