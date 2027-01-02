#!/usr/bin/env python3
"""Release a version on its own once dev carries it and every check there is green.

`release.py bump` in the finishing pull request is the only signal. This script picks the commit, starts the
candidate build in release.yml, and after that build is verified moves master, tags the commit and publishes it.
A new major version is never started here.
"""

from __future__ import annotations

import argparse
import json
import os
import re
import subprocess
import sys

import devloop
import gate_status
from release import require, version
from release_ci import api, full_gate, gh, gh_git_head, read_after_write, workflow_runs

# Automatic runs promote verified candidates. Set to False for a build-only rehearsal.
PUBLISH = True
RELEASE = "release.yml"
LABEL = "release-failed"
MAX_ATTEMPTS = 4
NO_MACHINE = "was not acquired by Runner"
VERSION = re.compile(r'(?m)^version = "([0-9]+\.[0-9]+\.[0-9]+)"$')
CATALOG = re.compile(r"crates/kiana-ai/(data/|catalog-sources\.json$)")


def key(number: str) -> tuple[int, ...]:
    return tuple(map(int, number.split(".")))


def send(path: str, method: str, **data):
    out = subprocess.run(["gh", "api", f"repos/{os.environ['GITHUB_REPOSITORY']}/{path}", "-X", method, "--input", "-"],
                         input=json.dumps(data), capture_output=True, encoding="utf-8", check=False)
    require(out.returncode == 0, f"{method} {path}: {out.stderr.strip() or out.stdout.strip()}")
    return json.loads(out.stdout) if out.stdout.strip() else None


def refs(name: str) -> dict[str, str]:
    """An exact ref, or nothing. The plain ref endpoint answers a missing ref with an error."""
    return {item["ref"]: item["object"]["sha"] for item in api(f"git/matching-refs/{name}")
            if item["ref"] == f"refs/{name}"}


def put_ref(name: str, sha: str, *, force: bool = False) -> None:
    if refs(name):
        send(f"git/refs/{name}", "PATCH", sha=sha, force=force)
    else:
        send("git/refs", "POST", ref=f"refs/{name}", sha=sha)


def start(workflow: str, ref: str, **inputs: str) -> None:
    send(f"actions/workflows/{workflow}/dispatches", "POST", ref=ref, inputs=inputs)


def latest_release() -> str:
    return version(api("releases/latest")["tag_name"])


def check_results() -> list[dict[str, str]]:
    """For each push workflow: the newest conclusion of every commit on dev. An unfinished run is an empty string."""
    out = []
    for workflow in (gate_status.WORKFLOW, *gate_status.OTHERS):
        found: dict[str, str] = {}
        for run in api(f"actions/workflows/{workflow}/runs?branch={devloop.DEV}&event=push&per_page=100")["workflow_runs"]:
            found.setdefault(run["head_sha"], run["conclusion"] or "")
        out.append(found)
    return out


def unreleased(latest: str, head: str) -> dict[str, list[str]]:
    """Commits on dev by the version they carry, newest commit first, for versions newer than the latest release."""
    found: dict[str, list[str]] = {}
    for sha in devloop.git("rev-list", "--first-parent", "--max-count=2000", head).split():
        number = VERSION.search(devloop.git("show", f"{sha}:Cargo.toml"))
        if not number or key(number[1]) <= key(latest):
            break
        found.setdefault(number[1], []).append(sha)
    return found


def choose(latest: str, waiting: dict[str, list[str]], checks: list[dict[str, str]], runs: list[dict],
           tagged, tested) -> tuple[str, str] | str:
    """Return the version and commit to build next, or say why nothing starts. Older versions go first."""
    said = f"没有比 v{latest} 更新的版本号，不用发布。"
    for number in sorted(waiting, key=key):
        tag = "v" + number
        if key(number)[0] != key(latest)[0]:
            return f"{tag} 是大版本，要用户确认后手动发布。"
        if tagged(tag):
            said = f"{tag} 已经有标签了。没发布成功的话，在 GitHub 上重跑失败的任务。"
            continue
        green = [sha for sha in waiting[number] if all(found.get(sha) == "success" for found in checks)]
        if not green:
            if any(sha in found and not found[sha] for sha in waiting[number] for found in checks):
                return f"{tag} 的检查还没跑完。"
            said = f"{tag} 还没有检查全绿的提交。"
            continue
        sha = next(filter(tested, green), None)
        if sha is None:
            said = f"{tag} 检查全绿的提交都只改了文档，没有完整的测试记录。等下一个改程序的提交。"
            continue
        before = next((run for run in runs if run["head_sha"] == sha and run["head_branch"] == f"release/{tag}"), None)
        if before is None:
            return number, sha
        if before["conclusion"] == "success":
            built = f"{tag} 的安装包已经构建并验证过（{sha[:8]}）。"
            if PUBLISH:
                return built + f"未找到标签，请检查该次发布记录：{before['html_url']}"
            return built + "自动发布没有打开，所以没有公开。"
        said = f"{tag} 在 {sha[:8]} 上构建失败过，等修好后的新提交。"
    return said


def only_waited(run_id: str) -> bool:
    """True when GitHub gave up finding a machine for every job that did not pass.

    A newer push cancels waiting jobs too, and they look the same. Only GitHub's own note tells them apart.
    A job that only joins the others fails with them, and runs again with them.
    """
    jobs = api(f"actions/runs/{run_id}/jobs?filter=latest&per_page=100")["jobs"]
    bad = [job for job in jobs if job["conclusion"] not in (None, "success", "skipped", "neutral")
           and gate_status.failed_steps(job) != [gate_status.JOIN_STEP]]
    return bool(bad) and all(
        not job["steps"] and any(NO_MACHINE in (note["message"] or "")
                                 for note in api(f"check-runs/{job['id']}/annotations?per_page=20"))
        for job in bad)


def retry(run_id: str) -> bool:
    """Run such jobs again. A job that started and failed is never repeated here."""
    # GitHub refuses a rerun until the whole run has ended, and a run asks for this from its own last job.
    run = read_after_write(lambda: api(f"actions/runs/{run_id}"), lambda found: found["status"] == "completed",
                           f"Run {run_id} has not ended", (10,) * 18)
    if run["conclusion"] == "success" or not only_waited(run_id):
        return False
    if run["event"] == "pull_request" and refs(f"heads/{run['head_branch']}") != {
            f"refs/heads/{run['head_branch']}": run["head_sha"]}:
        print(f"{run['head_branch']} 已经有更新的提交，不重跑旧的。")  # It would cancel the newer run.
        return False
    if run["run_attempt"] >= MAX_ATTEMPTS:
        print(f"{run['name']} 已经试了 {run['run_attempt']} 次都没排到机器，不再重跑。")
        return False
    send(f"actions/runs/{run_id}/rerun-failed-jobs", "POST")
    print(f"{run['name']} 有任务没排到机器，已重跑：{run['html_url']}")
    return True


def next_release(finished_run: str, plan: bool = False) -> None:
    if finished_run and retry(finished_run):
        return
    runs = api(f"actions/workflows/{RELEASE}/runs?event=workflow_dispatch&per_page=100")["workflow_runs"]
    busy = [run for run in runs if run["status"] != "completed"]
    if busy:
        print(f"正在发布 {busy[0]['head_branch']}，这次先排队：{busy[0]['html_url']}")
        return
    latest = latest_release()
    picked = choose(latest, unreleased(latest, gh_git_head()), check_results(), runs,
                    lambda tag: bool(refs(f"tags/{tag}")), lambda sha: bool(full_gate(workflow_runs(sha), sha)))
    if isinstance(picked, str):
        print(picked)
        return
    tag, sha = "v" + picked[0], picked[1]
    if plan:
        print(f"会构建 {tag}，提交 {sha[:8]}，{'通过后自动公开' if PUBLISH else '只空跑，不公开'}。")
        return
    # The branch only names the candidate. release.yml accepts nothing else to build from.
    put_ref(f"heads/release/{tag}", sha, force=True)
    start(RELEASE, f"release/{tag}", automatic="true", publish="false")
    print(f"开始构建 {tag}，提交 {sha[:8]}。")


def contains(newer: str, older: str) -> bool:
    return api(f"compare/{older}...{newer}?per_page=1")["status"] in ("ahead", "identical")


def promote(tag: str, sha: str) -> None:
    """Publish exactly the candidate that this run has just verified. Safe to run again after a partial failure."""
    number, latest = version(tag), latest_release()
    require(os.environ["GITHUB_REF"] == f"refs/heads/release/{tag}" and sha == gh_git_head(),
            "Only the verified release branch can be promoted")
    require("-" not in tag and key(number) > key(latest) and key(number)[0] == key(latest)[0],
            f"{tag} cannot follow v{latest} automatically")
    if not PUBLISH:
        print(f"{tag} 已构建并验证。自动发布没有打开，到这里为止。")
        return
    require(contains(devloop.DEV, sha), f"{sha[:8]} is not on {devloop.DEV}")
    require(all(found.get(sha) == "success" for found in check_results()), f"The checks of {sha[:8]} are no longer green")
    before = api(f"git/ref/heads/{devloop.STABLE}")["object"]["sha"]
    existing = refs(f"tags/{tag}")
    if not contains(before, sha):
        require(contains(sha, before), f"{devloop.STABLE} has commits that {sha[:8]} lacks")
        put_ref(f"heads/{devloop.STABLE}", sha)
        # A ref moved with the workflow token starts no push workflow, so the catalog has to be started here.
        files = devloop.git("diff", "--name-only", before, sha).splitlines()
        if any(CATALOG.match(name) for name in files):
            start("catalog-publish.yml", devloop.STABLE)
    if not existing:
        made = send("git/tags", "POST", tag=tag, message=f"Kiana {tag}", object=sha, type="commit")
        if made is None:
            raise ValueError(f"GitHub returned no tag object for {tag}")
        put_ref(f"tags/{tag}", made["sha"])
    start(RELEASE, tag, automatic="true", publish="true")
    print(f"{tag} 已打标签，开始发布。")


def record(tag: str, results: dict[str, dict]) -> None:
    """Keep one open issue per version that could not be released, and let the next version start."""
    run = f"https://github.com/{os.environ['GITHUB_REPOSITORY']}/actions/runs/{os.environ['GITHUB_RUN_ID']}"
    title = f"{tag} 没能自动发布"
    known = [item for item in api(f"issues?labels={LABEL}&state=open&per_page=100") if item["title"] == title]
    bad = sorted(name for name, item in results.items() if item["result"] in ("failure", "cancelled"))
    if bad and only_waited(os.environ["GITHUB_RUN_ID"]) and int(os.environ["GITHUB_RUN_ATTEMPT"]) < MAX_ATTEMPTS:
        print("有任务没排到机器，这次结束后会自动重跑，先不开 issue。")
    elif bad:
        body = (f"`{tag}` 自动发布时停下了，没有公开任何文件，除非发布页上已经能看到它。\n\n"
                f"- 停在：{'、'.join(f'`{name}`' for name in bad)}\n- 记录：{run}\n\n## 怎么办\n\n"
                "1. 机器或网络的问题：在上面的页面重跑失败的任务。\n"
                "2. 代码的问题：修好后合进 `dev`，变绿后会用新提交重新构建。标签已经打出来的，不要移动它，改发下一个补丁版本。\n\n"
                "发布成功后会自动关闭。\n")
        if known:
            send(f"issues/{known[0]['number']}", "PATCH", body=body)
        else:
            try:
                send("labels", "POST", name=LABEL, color="b60205", description="自动发布停下了")
            except ValueError:
                pass  # The label exists after the first failure.
            send("issues", "POST", title=title, body=body, labels=[LABEL])
    elif results["release"]["result"] == "success":
        for item in known:
            send(f"issues/{item['number']}/comments", "POST", body=f"{tag} 已发布：{run}")
            send(f"issues/{item['number']}", "PATCH", state="closed", state_reason="completed")
        if refs(f"heads/release/{tag}"):
            gh("api", "-X", "DELETE", f"repos/{os.environ['GITHUB_REPOSITORY']}/git/refs/heads/release/{tag}")
    start("release-auto.yml", devloop.DEV, finished_run=os.environ["GITHUB_RUN_ID"])


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    subs = parser.add_subparsers(required=True, dest="cmd")
    look = subs.add_parser("next")
    look.add_argument("--finished-run", default="")
    look.add_argument("--plan", action="store_true", help="say what would start, and change nothing")
    subs.add_parser("retry").add_argument("--run", required=True)
    subs.add_parser("promote").add_argument("--tag", required=True)
    subs.add_parser("record").add_argument("--tag", required=True)
    args = parser.parse_args()
    os.environ.setdefault("GITHUB_REPOSITORY", gate_status.slug() or "")
    if args.cmd == "next":
        next_release(args.finished_run, args.plan)
    elif args.cmd == "retry":
        retry(args.run)
    elif args.cmd == "promote":
        promote(args.tag, os.environ["GITHUB_SHA"])
    else:
        record(args.tag, json.loads(os.environ["RESULTS"]))


if __name__ == "__main__":
    try:
        main()
    except (ValueError, KeyError, OSError, RuntimeError, subprocess.CalledProcessError) as error:
        sys.exit(f"auto-release: {error}")
