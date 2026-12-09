"""Run one SWE-EVO product trial on its base revision and export the patch for external scoring."""

import argparse
import hashlib
import json
import os
from pathlib import Path
import subprocess
import sys
import tarfile
import tempfile
import time

sys.path.insert(0, str(Path(__file__).resolve().parents[3] / "tools"))
from harbor_receipts import write_json
from native_work import DockerTrial, MODEL_CATALOG, NativeProtocolError, gateway_profile


def task_prompt(description):
    return ("Implement the release described below in this repository. Edit the working tree, run relevant "
            "local tests, and leave the complete changes in the workspace for independent acceptance. "
            "The checkout is the previous release. The environment has no public internet access.\n\n"
            + description)


def docker_git_diff(image, base, candidate, out):
    # Use an independent copy of Git's index and object store. Model-selected
    # HEAD and index are irrelevant, even if the client made its own commits.
    command = ["docker", "run", "--rm", "--network", "none", "--read-only", "--cap-drop", "ALL",
               "--user", f"{os.getuid()}:{os.getgid()}", "--security-opt", "no-new-privileges",
               "--tmpfs", "/tmp:rw,nosuid,nodev,size=1g,mode=1777",
               "--mount", f"type=bind,src={base},dst=/base,readonly",
               "--mount", f"type=bind,src={candidate},dst=/workspace,readonly",
               "--entrypoint", "/bin/sh", image, "-ec",
               'cp -R /base/.git /tmp/git && export GIT_DIR=/tmp/git GIT_WORK_TREE=/workspace HOME=/tmp '
               'GIT_CONFIG_NOSYSTEM=1 GIT_CONFIG_GLOBAL=/dev/null && git add -A && '
               'git diff --cached --binary --no-ext-diff HEAD']
    with out.open("xb") as buffer:
        subprocess.run(command, cwd=base, stdout=buffer, timeout=120, check=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--actor-input", type=Path, required=True, help="directory of task.json and base.tar")
    parser.add_argument("--image", required=True)
    parser.add_argument("--model", required=True)
    parser.add_argument("--reasoning-effort", default="low")
    parser.add_argument("--product", choices=["kiana","codex","claude-code"], required=True)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--base-url", required=True)
    parser.add_argument("--network", required=True)
    parser.add_argument("--env-file", type=Path, required=True)
    parser.add_argument("--timeout", type=int, required=True)
    args = parser.parse_args()
    profile = gateway_profile(args.model)
    if profile is None:
        parser.error("model missing from eval catalog")
    if not hasattr(tarfile, "data_filter"):
        raise RuntimeError("requires Python with safe tarfile data extraction")
    args.output = args.output.resolve()
    args.output.mkdir(parents=True, exist_ok=False, mode=0o700)
    product = args.product
    task = json.loads((args.actor_input / "task.json").read_text())
    prompt = task_prompt(task["problem_statement"])
    key = "OPENAI_API_KEY" if product == "codex" else "ANTHROPIC_AUTH_TOKEN"
    for line in args.env_file.read_text().splitlines():
        name, sep, value = line.partition("=")
        if sep and name.strip() == key:
            os.environ.setdefault(key, value.strip())
    if subprocess.check_output(["docker", "network", "inspect", "--format", "{{.Internal}}", args.network], text=True).strip() != "true":
        raise ValueError("public benchmark actors require an internal bridge")
    image = subprocess.check_output(["docker","image","inspect","--format","{{.Id}}",args.image], text=True).strip()
    with (args.actor_input / "base.tar").open("rb") as archive:
        commit = subprocess.check_output(["git","get-tar-commit-id"],stdin=archive,text=True).strip()
    if commit != task["base_commit"]:
        raise ValueError("source archive has different base commit")
    tag = args.output.name
    record = dict(product=product, model=args.model, image=image, base_commit=commit, task=args.actor_input.name,
                  timeout=args.timeout, wiretap_tag=tag, status="preparing", reward=None,
                  requested_effort=args.reasoning_effort, profile_sha256=hashlib.sha256(MODEL_CATALOG.read_bytes()).hexdigest(),
                  prompt_sha256=hashlib.sha256(prompt.encode()).hexdigest(),
                  effective_effort=profile["ultraEffort"] if args.reasoning_effort == "ultra" else args.reasoning_effort)
    record_path = args.output / "receipt.json"
    write_json(record_path, record)
    with tempfile.TemporaryDirectory(dir=args.output) as seed:
        with tarfile.open(args.actor_input / "base.tar") as archive:
            archive.extractall(seed, filter="data")
        git = ["git", "-C", seed, "-c", "user.name=Eval", "-c", "user.email=eval@localhost",
               "-c", "core.hooksPath=/dev/null", "-c", "commit.gpgSign=false"]
        subprocess.run([*git,"init","-q"], check=True)
        subprocess.run([*git,"add","--force","."], check=True)
        subprocess.run([*git,"commit","--quiet","-m","Benchmark base snapshot"], check=True)
        trial = DockerTrial(Path(seed), args.output / "actor", product, args.model, image,
                            args.base_url.rstrip("/") + "/trial/" + tag, args.timeout, args.network, args.reasoning_effort)
        record["status"] = "running"
        write_json(record_path, record)
        start = time.monotonic()
        trial.deadline = start + args.timeout
        try:
            record["turn"] = trial.client.turn(prompt, work="A" if product=="kiana" else None)
            record["status"] = "submitted"
        except subprocess.TimeoutExpired:
            record["status"] = "agent_timeout"
        except NativeProtocolError:
            record["status"] = "product_error"
        finally:
            record["agent_seconds"] = time.monotonic() - start
            write_json(record_path, record)
        staging = args.output / "candidate.patch.partial"
        docker_git_diff(image, Path(seed), trial.work, staging)
        staging.rename(args.output / "candidate.patch")
    print(record["status"], args.output / "candidate.patch")


if __name__ == "__main__":
    os.umask(0o077)
    main()
