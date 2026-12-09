#!/usr/bin/env python3
"""Run the upstream gold and empty controls in separate local Docker containers."""
import argparse
import json
import hashlib
import shutil
import tempfile
import re
import subprocess
from pathlib import Path
import public_verifier


LEGACY_VERIFIER = {"version": 1, "shell": ["/bin/bash", "-lc"], "network": "none"}
CURRENT_VERIFIER = {"version": 2, "shell": ["/bin/bash", "-c"], "network": "none"}
VERIFIER_FILES = ("reward.txt", "output.json", "run-script-stdout.txt", "run-script-stderr.txt",
                  "runtime-paths.txt")


def frozen_verifier(record):
    profile = record.get("verifier_protocol", LEGACY_VERIFIER)
    if profile not in (LEGACY_VERIFIER, CURRENT_VERIFIER, public_verifier.PUBLIC_VERIFIER):
        raise ValueError(f"unknown verifier protocol: {profile!r}")
    return profile


def controls_verifier(records):
    profiles = [frozen_verifier(record) for record in records]
    if len(profiles) != 2 or profiles[0] != profiles[1]:
        raise ValueError("oracle and nop must use the same verifier shell and network")
    return profiles[0]


def verifier_command(task, image, kind, patch, protocol):
    if kind not in {"oracle", "nop", "patch"} or (kind == "patch") != (patch is not None):
        raise ValueError("expected an oracle, nop, or submitted patch")
    if protocol not in (CURRENT_VERIFIER, LEGACY_VERIFIER, public_verifier.PUBLIC_VERIFIER):
        raise ValueError("unknown verifier protocol")
    shell, flag = protocol["shell"]
    argv = ["docker", "create", "--platform", "linux/amd64", "--network", protocol["network"],
            "--cpus", "1", "--memory", "4g", "--mount", f"type=bind,src={task}/tests,dst=/tests,readonly"]
    legacy = protocol == LEGACY_VERIFIER
    commands = []
    if not legacy:
        # Upstream Harbor prepares this directory before the task script. Its
        # verifier silently skips its three raw-file copies if the dir is absent.
        commands += ["set -e", "mkdir -p /logs/verifier",
                     """{ printf 'PATH=%s\\n' "$PATH"; for tool in bash go python3 pytest node npm; do command -v "$tool" || :; done; } > /logs/verifier/runtime-paths.txt"""]
    if kind == "oracle":
        argv += ["--mount", f"type=bind,src={task}/solution,dst=/solution,readonly"]
        commands.append(("bash /solution/solve.sh" if legacy else "/solution/solve.sh") + " && "
                        + ("bash /tests/test.sh" if legacy else "exec /tests/test.sh"))
    elif kind == "patch":
        argv += ["--mount", f"type=bind,src={patch},dst=/tmp/submission.patch,readonly"]
        commands += ["set -e", "cd /app 2>/dev/null || cd /testbed",
                     "if test -s /tmp/submission.patch; then git apply --binary /tmp/submission.patch; fi",
                     "exec bash /tests/test.sh" if legacy else "exec /tests/test.sh"]
    else:
        commands.append("bash /tests/test.sh" if legacy else "exec /tests/test.sh")
    return argv + ["--entrypoint", shell, image, flag, "; ".join(commands)]


def collect_verifier_files(cid, dest):
    hashes = {}
    with tempfile.TemporaryDirectory(dir=dest) as tmp:
        copied = subprocess.run(["docker", "cp", f"{cid}:/logs/verifier/.", tmp],
                                capture_output=True, text=True, check=False)
        if copied.returncode:
            (dest/"artifact-copy-error.log").write_text(copied.stderr)
        for name in VERIFIER_FILES:
            file = Path(tmp)/name
            if file.is_file() and not file.is_symlink():
                shutil.copyfile(file, dest/name)
                digest = hashlib.sha256()
                with (dest/name).open("rb") as stream:
                    for block in iter(lambda: stream.read(1 << 20), b""):
                        digest.update(block)
                hashes[name] = digest.hexdigest()
    return hashes


def run_verifier(task, image, kind, patch, dest, timeout, protocol, *, registration=None):
    binding={}
    if protocol==public_verifier.PUBLIC_VERIFIER:
        if registration is None:
            raise ValueError('public verifier requires a registered task')
        reg,sha=public_verifier.read_registration(registration,task.name,image)
        if task.resolve()!=Path(reg["task_toml"]).parent:
            raise ValueError('wrong registered public task source')
        if kind=="patch":
            public_verifier.validated_pair(registration,task.name,image)
            if (dest.parent.name not in reg["native_trial_ids"] or dest.resolve()!=Path(reg["matrix"])/dest.parent.name/"grade"
                    or patch.resolve()!=dest.parent.resolve()/"candidate.patch"):
                raise ValueError("public verifier patch is outside its registered trial")
        elif dest.resolve()!=Path(reg["controls"])/kind:
            raise ValueError("public control outside its registered fresh pair")
        binding={"verifier_registration_sha256":sha}
    elif registration is not None:
        raise ValueError("registered public verifier requires the public profile")
    dest.mkdir(mode=0o700, parents=True)
    argv = verifier_command(task, image, kind, patch, protocol)
    invocation = {"verifier_protocol": protocol, "task": task.name, "image": image, "kind": kind,
                  "argv": argv, "timeout_seconds": timeout, **binding}
    (dest/"invocation.json").write_text(json.dumps(invocation, indent=2)+"\n")
    cid = subprocess.check_output(argv, text=True).strip()
    try:
        try:
            with (dest/"verifier.log").open("wb") as log:
                proc = subprocess.run(["docker", "start", "-a", cid], stdout=log,
                                      stderr=subprocess.STDOUT, timeout=timeout)
        except subprocess.TimeoutExpired:
            subprocess.run(["docker", "kill", cid], capture_output=True, check=False)
            collect_verifier_files(cid, dest)
            raise
        artifacts = collect_verifier_files(cid, dest)
        log = (dest/"verifier.log").read_text(errors="replace")
        required = re.search(r"^Required tests: (\d+)$", log, re.M)
        passed = re.search(r"^Required tests that passed: (\d+)$", log, re.M)
        reward = (dest/"reward.txt").read_text().strip() if "reward.txt" in artifacts else None
        ready = (protocol == LEGACY_VERIFIER or all(f in artifacts for f in VERIFIER_FILES))
        required = int(required[1]) if required else None
        passed = int(passed[1]) if passed else None
        consistent = (ready and required is not None and required > 0 and passed is not None
                      and 0 <= passed <= required and reward in ("0", "1")
                      and (reward == "1") == (passed == required) == (proc.returncode == 0))
        return {"verifier_protocol":protocol, **binding, "exit_code":proc.returncode, "reward":reward,
                "required":required, "passed":passed, "artifacts_sha256":artifacts, "consistent":consistent}
    finally:
        subprocess.run(["docker", "rm", "-f", cid], check=False, stdout=subprocess.DEVNULL)


def run_control(task, image, kind, dest, timeout, *, registration=None):
    if kind not in ("oracle", "nop"):
        raise ValueError("expected oracle or nop")
    if registration is None:
        result = run_verifier(task, image, kind, None, dest, timeout, CURRENT_VERIFIER)
    else:
        result = run_verifier(task, image, kind, None, dest, timeout, public_verifier.PUBLIC_VERIFIER,
                              registration=registration)
    verified = result["consistent"] and result["reward"] == ("1" if kind == "oracle" else "0")
    result.update(control=kind, image=image, task=task.name, verified=verified)
    (dest/"result.json").write_text(json.dumps(result, indent=2)+"\n")
    print(json.dumps(result), flush=True)
    return verified


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("task", type=Path)
    parser.add_argument("image", help="full image reference pinned to a sha256 digest")
    parser.add_argument("output", type=Path, help="new evidence directory")
    parser.add_argument("--timeout", type=int, default=3000)
    args = parser.parse_args()
    if not re.fullmatch(r"ghcr\.io/scaleapi/swe-bench_pro-v2@sha256:[a-f0-9]{64}", args.image):
        parser.error("expected a pinned upstream image")
    args.output.mkdir(parents=True, exist_ok=False)
    results = [run_control(args.task.resolve(), args.image, kind, args.output / kind, args.timeout)
               for kind in ("oracle", "nop")]
    return 0 if all(results) else 1


if __name__ == "__main__":
    raise SystemExit(main())
