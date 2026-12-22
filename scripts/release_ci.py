#!/usr/bin/env python3
"""GitHub operations for Kiana releases. Build and packaging live in release.py."""

from __future__ import annotations

import argparse
from collections.abc import Callable
from decimal import Decimal
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import time
from typing import TypeVar
from urllib.parse import urlencode
import xml.etree.ElementTree as ET

from check_release_artifacts import read_json, sha256
from release import require, version

T = TypeVar("T")
WORKSPACE_REPORT = "evidence/CI/nextest.xml"


def gh(*args: str) -> str:
    return subprocess.check_output(["gh", *args], text=True).strip()


def api(path: str):
    return json.loads(gh("api", "repos/" + os.environ["GITHUB_REPOSITORY"] + "/" + path))


def tag_commit(tag: str) -> str:
    ref = api(f"git/ref/tags/{tag}")["object"]
    if ref["type"] == "tag":
        ref = api("git/tags/" + ref["sha"])["object"]
    require(ref["type"] == "commit", "Expected a tag pointing to a commit")
    return ref["sha"]


def workflow_runs(sha: str, event: str = "push") -> list[dict]:
    q = urlencode(dict(head_sha=sha, event=event, status="success", per_page=100))
    return api("actions/runs?" + q)["workflow_runs"]


def kept(run: str, artifact: str) -> bool:
    return any(a["name"] == artifact and not a["expired"]
               for a in api(f"actions/runs/{run}/artifacts?per_page=100")["artifacts"])


def full_gate(runs: list[dict], sha: str) -> str:
    """The gate-check run that tested this commit and still has its record.

    A run for a documents-only commit skips the tests, so it is green but has no record. See ci_scope.py.
    """
    passed = (trusted_run([run], sha, "gate-check") for run in runs)
    return next((run for run in passed if run and kept(run, "verify-evidence")), "")


def trusted_run(runs: list[dict], sha: str, workflow: str, branch: str | None = None, event: str = "push") -> str:
    # Only a successful push in this repository can produce a promotable
    # candidate or test record. An automatic candidate is the one exception:
    # its branch was made by the workflow token, which starts no push run.
    # Never select by artifact name alone.
    for run in runs:
        if (run["path"] == f".github/workflows/{workflow}.yml"
                and run["head_sha"] == sha and run["event"] == event
                and run["conclusion"] == "success"
                and (run.get("head_repository") or {}).get("full_name") == os.environ["GITHUB_REPOSITORY"]
                and (branch is None or run["head_branch"] == branch)):
            return str(int(run["id"]))
    return ""


def resolve() -> None:
    ref = os.environ["GITHUB_REF"]
    sha = gh_git_head()
    require(sha == os.environ["GITHUB_SHA"], "Checkout does not match the workflow commit")
    if ref.startswith("refs/tags/"):
        tag = ref.removeprefix("refs/tags/")
    else:
        require(ref.startswith("refs/heads/release/v"), "Choose a release/v* branch or a v* tag")
        tag = ref.removeprefix("refs/heads/release/")
    version(tag)
    platform_signing = os.environ.get("PLATFORM_SIGNING", "false")
    require(platform_signing in ("true", "false"), "KIANA_PLATFORM_SIGNING must be true or false")
    requested = os.environ.get("PUBLISH", "false") == "true"
    require(not requested or ref == "refs/tags/" + tag, "Publishing requires running on the exact tag")
    publish = requested or (ref.startswith("refs/tags/") and os.environ["GITHUB_EVENT_NAME"] == "push")
    gate = candidate = ""
    if publish:
        require(tag_commit(tag) == sha, "Release tag moved")
        runs = workflow_runs(sha)
        gate = full_gate(runs, sha)
        require(bool(gate), f"No successful gate-check push with a test record for {sha}. "
                            "Run CI on this commit first, or tag the newest commit that changed the program.")
        if platform_signing == "false":
            candidate = trusted_run(runs, sha, "release", f"release/{tag}")
            if not candidate and os.environ.get("AUTOMATIC") == "true":
                # The candidate run starts this one from its last job and may need a moment to end.
                candidate = read_after_write(
                    lambda: trusted_run(workflow_runs(sha, "workflow_dispatch"), sha, "release", f"release/{tag}",
                                        "workflow_dispatch"),
                    bool, "The verified candidate run has not ended", (15,) * 20)
            if candidate and not kept(candidate, "release-candidate"):
                candidate = ""  # A fresh build is safer than a stale artifact.
    with open(os.environ["GITHUB_OUTPUT"], "a", encoding="utf-8") as f:
        print(f"sha={sha}", f"tag={tag}", f"publish={str(publish).lower()}",
              f"gate={gate}", f"candidate={candidate}", sep="\n", file=f)


def gh_git_head() -> str:
    return subprocess.check_output(["git", "rev-parse", "HEAD"], text=True).strip()


def workspace_results(root: Path) -> tuple[dict[str, int], int]:
    """Count each case once in the full nextest run, including tests that passed on retry."""
    try:
        report = ET.parse(root / WORKSPACE_REPORT).getroot()
    except ET.ParseError as error:
        raise ValueError(f"Invalid nextest XML: {error}") from error
    cases = report.findall("testsuite/testcase")
    require(report.tag == "testsuites" and report.get("tests") == str(len(cases)),
            "Incomplete nextest report")
    require(report.get("failures") == report.get("errors") == "0", "Nextest reported failures")
    skipped = flaky = 0
    for case in cases:
        outcomes = {entry.tag for entry in case}
        require(not outcomes.intersection({"failure", "error"}), "Nextest contains a failed test")
        if "skipped" in outcomes:
            skipped += 1
        elif outcomes.intersection({"flakyFailure", "flakyError"}):
            # Multiple unsuccessful attempts still belong to one passing test.
            flaky += 1
    require(report.get("skipped") == str(skipped) and skipped < len(cases),
            "Nextest skipped count is inconsistent or no tests ran")
    elapsed = report.get("time", "")
    require(bool(re.fullmatch(r"[0-9]+(?:\.[0-9]+)?", elapsed)), "Invalid nextest duration")
    duration_ms = int(Decimal(elapsed) * 1000)
    return dict(passed=len(cases) - skipped, failed=0, skipped=skipped, flaky=flaky), duration_ms


def metrics(root: Path) -> None:
    counts, duration_ms = workspace_results(root)
    with open(os.environ["GITHUB_OUTPUT"], "a", encoding="utf-8") as output:
        for key in ("passed", "skipped", "flaky"):
            print(f"{key}={counts[key]}", file=output)
        print(f"duration_ms={duration_ms}", file=output)


def evidence(root: Path, run: str) -> None:
    """Bind the G0 record to the exact upstream run as well as its commit and tree."""
    files = list((root / "gate-records/G0").glob("*.json"))
    require(len(files) == 1, "Expected exactly one G0 record")
    record = read_json(files[0])
    cert = record["certification"]
    require(cert["repository"] == os.environ["GITHUB_REPOSITORY"]
            and str(cert["run_id"]) == run and cert["workflow"] == "gate-check",
            "G0 record does not belong to the selected CI run")
    subprocess.run([sys.executable, "scripts/check_gate_records.py", "--require-certified", "G0",
                    "--base", root, "--records-dir", root / "gate-records"], check=True)
    require(sum(item["path"] == WORKSPACE_REPORT for item in record["evidence"]) == 1,
            "G0 must bind exactly one workspace nextest report")
    counts, duration_ms = workspace_results(root)
    require(record["counts"] == counts and record["duration_ms"] == duration_ms,
            "G0 counts or duration disagree with nextest")


def read_after_write(read: Callable[[], T], ready: Callable[[T], bool], message: str,
                     delays: tuple[int, ...] = (1, 2, 4, 8, 16)) -> T:
    """Retry stale list results only. Never replay a write or suppress a validation error."""
    result = read()
    for delay in delays:
        if ready(result):
            return result
        print(f"{message}. Checking again in {delay}s.", flush=True)
        time.sleep(delay)
        result = read()
    require(ready(result), message)
    return result


def missing_assets(assets: list[dict], expected: dict[str, str]) -> list[str]:
    """A retry may fill an incomplete draft. Never overwrite or discard another file."""
    pending = expected.copy()
    for item in assets:
        name = item["name"]
        require(name in pending and item.get("state") == "uploaded" and item.get("digest") == pending[name],
                f"Unexpected, partial or changed GitHub asset: {name}")
        del pending[name]
    return sorted(pending)


def publish(tag: str, sha: str, dist: Path) -> None:
    version(tag)
    require(os.environ["GITHUB_REF"] == "refs/tags/" + tag and sha == gh_git_head() == tag_commit(tag),
            "Cannot publish a different commit or ref")
    # A matching draft is recognizable even when an upload was interrupted.
    title = f"Kiana {tag}"
    marker = f"<!-- kiana-release:{sha} -->"
    notes = (dist / "CHANGELOG.md").read_text(encoding="utf-8").strip() + "\n\n" + marker

    def matching_releases() -> list[dict]:
        matches = [r for r in api("releases?per_page=100") if r["tag_name"] == tag]
        require(len(matches) <= 1, "Ambiguous release tag")
        return matches

    matching = matching_releases()
    if not matching:
        args = ["release", "create", tag, "--draft", "--verify-tag", "--target", sha,
                "--title", title, "--notes", notes]
        if "-" in tag:
            args.append("--prerelease")
        gh(*args)
        # A successful create can precede the draft's appearance in the releases list.
        matching = read_after_write(matching_releases, bool, "Cannot find the new draft")
    release = matching[0]

    def check_draft(current: dict) -> None:
        require(current["draft"] and current["id"] == release["id"] and current["tag_name"] == tag
                and current["target_commitish"] == sha and current["name"] == title
                and current["prerelease"] == ("-" in tag)
                and (current["body"] or "").replace("\r\n", "\n").strip() == notes,
                "Release is public or the draft was edited. Inspect it before retrying.")

    check_draft(release)
    endpoint = f"releases/{release['id']}/assets?per_page=100"
    # Every poll must compare with the same pre-upload bytes, even if a local file changes.
    expected = {p.name: "sha256:" + sha256(p) for p in dist.iterdir()}

    def pending_assets() -> list[str]:
        return missing_assets(api(endpoint), expected)

    missing = pending_assets()
    if missing:
        gh("release", "upload", tag, *(str(dist / name) for name in missing))
    read_after_write(pending_assets, lambda pending: not pending, "GitHub did not receive every asset")
    # A maintainer may have edited the release while the large archives were uploading.
    check_draft(api(f"releases/{release['id']}"))
    require(tag_commit(tag) == sha, "Release tag moved during upload")
    # Patch the exact draft we inspected, not another draft sharing its tag.
    result = json.loads(gh("api", "-X", "PATCH",
                           f"repos/{os.environ['GITHUB_REPOSITORY']}/releases/{release['id']}",
                           "-F", "draft=false", "-f", "make_latest=" + ("false" if "-" in tag else "true")))
    require(not result["draft"] and result["tag_name"] == tag, "Draft was not published")
    print(result["html_url"])


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    subs = parser.add_subparsers(required=True, dest="cmd")
    subs.add_parser("resolve")
    subs.add_parser("metrics").add_argument("directory", type=Path)
    check = subs.add_parser("evidence")
    check.add_argument("directory", type=Path)
    check.add_argument("run")
    submit = subs.add_parser("publish")
    submit.add_argument("--tag", required=True)
    submit.add_argument("--commit", required=True)
    args = parser.parse_args()
    if args.cmd == "resolve":
        resolve()
    elif args.cmd == "metrics":
        metrics(args.directory)
    elif args.cmd == "evidence":
        evidence(args.directory, args.run)
    else:
        publish(args.tag, args.commit, Path("dist"))


if __name__ == "__main__":
    try:
        main()
    except (ValueError, KeyError, OSError, subprocess.CalledProcessError) as error:
        sys.exit(f"release-ci: {error}")
