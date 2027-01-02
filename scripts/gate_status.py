#!/usr/bin/env python3
"""共享分支的检查现在是红是绿，从哪个提交开始红，红在哪里，谁在修。

用法：
  python3 scripts/gate_status.py                看状态；退出码 0 绿、1 红、2 未知
  python3 scripts/gate_status.py --batch-plan   只读预览；退出码 0 未满、1 暂停、2 未知
  python3 scripts/gate_status.py --claim 名字   在记录里写上谁在修，避免几个人同时修
  python3 scripts/gate_status.py --report       只给 CI 用：红了开一条 issue，绿了关掉

读不到结果时一律写“未知”，不会当成绿。
"""

import argparse
from contextlib import contextmanager
from datetime import datetime, timedelta, timezone
from http.client import HTTPException
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
from time import monotonic
import urllib.error
import urllib.request

import devloop

WORKFLOW = "gate-check.yml"
WORKFLOW_NAME = "gate-check"
OTHERS = ("cloud.yml", "ide.yml")  # They also run on every push to the shared branch.
LABEL = "gate-red"
REPORT_JOB = "gate-red"
BATCH_SIZE = 10
# 跑 nextest 并带重试（--profile ci，retries = 2）的任务；desktop 是 --retries 0，不算。
# 绿色 run 也会读这几个任务的日志来收集重试才过的测试，每个 run 最多 7 次 logs 请求。
RETRY_JOBS = ("verify-tests", "test-windows", "verify-seatbelt-macos", "sdk-real-binary")
# verify joins these jobs. Its first step fails when one of them did not pass, which is no problem of its own.
JOINED_JOBS = ("verify-lint", "verify-doctest", "verify-tests")
JOIN_STEP = "Stop unless every part passed"
FIXES = re.compile(r"^Fixes-red[:：]\s*(\S.*)$", re.M)
OVERRIDE = re.compile(r"^Red-ok[:：]\s*(\S.*)$", re.M)
ANSI = re.compile(r"\x1b\[[0-9;]*m")
STAMP = re.compile(r"^\ufeff?\d{4}-\d\d-\d\dT[\d:.]+Z ")
FAILED = (
    re.compile(r"^\s*(?:TRY \d+ )?(?:FAIL|TIMEOUT|TMT|SIG[A-Z]+) \[ *[\d.]+s\]\s*(?:\([^)]*\)\s*)?(\S+ \S+)\s*$"),
    re.compile(r"^(?:FAIL|ERROR): (?P<test>test\w+) \((?P<file>\w+)\."),
    re.compile(r"^test (\S+) \.\.\. FAILED$"),
    re.compile(r"^(?:not ok \d+ - |✖ )(?!failing tests)(.{3,200}?)(?: \([\d.]+ms\))?$"),
)
FLAKY = re.compile(r"^\s*FLAKY \d+/\d+ \[ *[\d.]+s\]\s*(?:\([^)]*\)\s*)?(\S+ \S+)\s*$")


def slug(root=devloop.ROOT):
    if os.environ.get("GITHUB_REPOSITORY"):
        return os.environ["GITHUB_REPOSITORY"]
    url = devloop.git("remote", "get-url", "origin", root=root, check=False).strip()
    found = re.search(r"(?:://|@).*?([\w.-]+)/([\w.-]+?)(?:\.git)?/?$", url)
    return f"{found[1]}/{found[2]}" if found else None


def _github_error(path, status, payload):
    """Show GitHub's validation messages in CI, not request fields or rejected values."""
    if not os.environ.get("GITHUB_ACTIONS"):
        return
    parts = [status]
    try:
        result = json.loads(payload)
    except ValueError:
        result = None
    if isinstance(result, dict):
        parts.append(result.get("message"))
        errors = result.get("errors")
        if isinstance(errors, list):
            for error in errors[:3]:
                if isinstance(error, dict):
                    error = error.get("message") or error.get("code")
                parts.append(error)
    reason = " ".join(part for part in parts if isinstance(part, str))
    print(f"GitHub {path}: {' '.join(reason.split())[:600]}", file=sys.stderr)


def api(path, method="GET", data=None, raw=False, *, timeout=None):
    """Return parsed JSON (or text), or None when GitHub cannot be read."""
    repo = slug()
    if not repo:
        return None
    path = f"repos/{repo}/{path}"
    body = json.dumps(data) if data is not None else None
    if shutil.which("gh"):
        words = ["gh", "api", path, "-X", method] + (["--input", "-"] if body else [])
        try:
            done = subprocess.run(words, input=body, capture_output=True, encoding="utf-8", errors="replace",
                                  timeout=timeout or 30, check=False)
            if not done.returncode:
                return done.stdout if raw else json.loads(done.stdout or "null")
            _github_error(path, done.stderr.strip()[:300], done.stdout)
        except (OSError, ValueError, subprocess.TimeoutExpired):
            pass
        # A lost reply may hide a successful write. Only reads can be replayed safely.
        if method != "GET":
            return None
    headers = {"Accept": "application/vnd.github+json", "User-Agent": "gate-status"}
    token = os.environ.get("GH_TOKEN") or os.environ.get("GITHUB_TOKEN")
    if token:
        headers["Authorization"] = f"Bearer {token}"
    request = urllib.request.Request(f"https://api.github.com/{path}", method=method, headers=headers,
                                     data=body.encode() if body else None)
    try:
        with urllib.request.urlopen(request, timeout=timeout or 20) as reply:
            text = reply.read().decode("utf-8", errors="replace")
            return text if raw else json.loads(text or "null")
    except urllib.error.HTTPError as error:
        with error:
            if os.environ.get("GITHUB_ACTIONS"):
                try:
                    payload = error.read(8192).decode("utf-8", errors="replace")
                except (OSError, HTTPException):
                    payload = ""
                _github_error(path, f"HTTP {error.code}", payload)
        return None
    except (OSError, ValueError, HTTPException):
        return None


@contextmanager
def isolated_git(root, deadline):
    """Read existing objects without touching the source index or fetching promised objects."""
    with tempfile.TemporaryDirectory() as temp:
        env = {k: v for k, v in os.environ.items() if not k.startswith("GIT_")}
        env.update(GIT_CONFIG_GLOBAL=os.devnull, GIT_CONFIG_NOSYSTEM="1")

        def git(*args, cwd=temp, check=True):
            remaining = deadline - monotonic()
            if remaining <= 0:
                raise TimeoutError
            return subprocess.run(["git", *args], cwd=cwd, env=env, capture_output=True, timeout=remaining, check=check)

        if git("rev-parse", "--is-shallow-repository", cwd=root).stdout.strip() != b"false":
            raise ValueError("incomplete history")
        objects = git("rev-parse", "--path-format=absolute", "--git-path", "objects", cwd=root)
        env["GIT_ALTERNATE_OBJECT_DIRECTORIES"] = os.fsdecode(objects.stdout.strip())
        git("init", "--template=", "-q")
        yield git


def trial_merge(left, right, root, deadline):
    """Return the number of conflicting files and, on success, the merged tree."""
    with isolated_git(root, deadline) as git:
        # Git 2.34 lacks merge-tree --write-tree. Populate only the index, not a full checkout.
        git("update-ref", "HEAD", left)
        git("read-tree", "HEAD")
        result = git(
            "-c",
            "user.name=gate",
            "-c",
            "user.email=gate@localhost",
            "merge",
            "--no-commit",
            "--no-ff",
            right,
            check=False,
        )
        if result.returncode == 0:
            return 0, git("write-tree").stdout.strip()
        if result.returncode == 1:
            names = git("diff", "--cached", "--name-only", "--diff-filter=U", "-z").stdout
            if names:
                return names.count(b"\0"), None
        raise ValueError("trial merge failed")


def conflict_count(next_sha, head_sha, root=devloop.ROOT, *, deadline=None):
    if not all(re.fullmatch("[0-9a-f]{40}", sha or "") for sha in (next_sha, head_sha)):
        return None
    if deadline is None:
        deadline = monotonic() + 5
    try:
        return trial_merge(next_sha, head_sha, root, deadline)[0]
    except (ValueError, OSError, subprocess.SubprocessError):
        return None


def open_batches():
    pulls = api(f"pulls?state=open&base={devloop.DEV}&sort=created&direction=asc&per_page=100", timeout=4)
    if not isinstance(pulls, list) or len(pulls) >= 100:
        return None
    batches = []
    for pr in pulls:
        if not isinstance(pr, dict) or not isinstance(pr.get("head"), dict):
            return None
        ref = pr["head"].get("ref")
        if not isinstance(ref, str) or not ref.strip():
            return None
        if ref.startswith("batch/"):
            if type(pr.get("number")) is not int or pr["number"] <= 0:
                return None
            batches.append(pr)
    return batches


def pending_landings(git, base, tip, synced_tree):
    """Only a content-identical sync of this exact dev commit proves an entire prefix was delivered."""
    log = git(
        "log",
        "--first-parent",
        "--reverse",
        "--no-show-signature",
        "--no-notes",
        "-z",
        "--format=%H %T %P%x09%s",
        f"{base}..{tip}",
        "--",
    ).stdout.decode("utf-8", errors="replace")
    rows, skipped = [], 0
    for row in log.split("\0"):
        if row:
            metadata, separator, subject = row.partition("\t")
            sha, tree, *parents = metadata.split()
            if not separator or not all(re.fullmatch(r"[0-9a-f]{40}", oid) for oid in (sha, tree, *parents)):
                raise ValueError
            if tree == synced_tree and len(parents) == 2 and parents[1] == base:
                # The merge must not have discarded pending changes on next.
                if git("rev-parse", f"{parents[0]}^{{tree}}").stdout.strip().decode() == tree:
                    skipped += len(rows) + 1
                    rows.clear()
                    continue
            pr = re.match(r"Merge pull request (#[0-9]+)\b", subject)
            rows.append((sha, pr[1] if pr else sha[:9]))
    return rows, skipped


def batch_window(base, tip, active, root):
    deadline = monotonic() + 5
    with isolated_git(root, deadline) as git:
        common = git("merge-base", base, tip).stdout.strip().decode()
        if not active and common != base:
            return None
        previous, latest = git("rev-parse", f"{base}^{{tree}}", f"{tip}^{{tree}}").stdout.splitlines()
        if previous == latest:
            return [], 0, 0
        rows, skipped = pending_landings(git, base, tip, None if active else previous.decode())

    # A prefix may contain only reversions or equivalent backports. Compare after
    # merging the baseline so its extra fixes cannot make an empty batch look new.
    for start in range(0, len(rows), BATCH_SIZE):
        cutoff = rows[min(start + BATCH_SIZE, len(rows)) - 1][0]
        conflicts, tree = trial_merge(cutoff, base, root, deadline)
        if conflicts or tree != previous:
            return rows[start:], conflicts, skipped + start
    return [], 0, skipped + len(rows)


def batch_plan(root=devloop.ROOT):
    """A dispatch hint only. The regular CI gate still has to pass before merging."""
    try:
        batches = open_batches()
        if batches is None or len(batches) > 1:
            return 2, "批次范围未知。请核对目标为 dev 的批次 PR，暂停普通派工。"
        active = batches[0] if batches else None
        base = active["head"]["sha"] if active else api(f"git/ref/heads/{devloop.DEV}", timeout=4)["object"]["sha"]
        tip = api(f"git/ref/heads/{devloop.NEXT}", timeout=4)["object"]["sha"]
        if not all(re.fullmatch(r"[0-9a-f]{40}", sha) for sha in (base, tip)):
            raise ValueError
        window = batch_window(base, tip, active, root)
        if window is None:
            return 1, "暂停普通派工。请先将 dev 合回 next，再重新核对范围。"
        rows, conflicts, skipped = window
        hold = bool(active) or bool(conflicts) or len(rows) >= BATCH_SIZE
        action = "暂停普通派工" if hold else "未满一批"
        if active:
            action += f"，先验收 #{active['number']}，以下只预览，合入后重算"
        elif conflicts:
            action += "，请核对截止提交与基线的冲突"
        elif hold:
            action += "，先切批验收"
        summary = f"{action}。基线 {base}，next {tip}。待核对 {len(rows)} 条。"
        if skipped:
            summary += f" 已跳过与基线合并后无差异的 {skipped} 条。"
        if conflicts:
            summary += f" 截止提交试合冲突 {conflicts} 个文件。"
        selected = rows[:BATCH_SIZE]
        if selected:
            summary += f"\n按合入顺序取前 {len(selected)} 条，截止 {selected[-1][0]}。\n"
            summary += " ".join(label for _, label in selected)
        return int(hold), summary
    except (AttributeError, KeyError, TypeError, ValueError, OSError, RuntimeError, subprocess.SubprocessError):
        return 2, "批次范围未知。暂停普通派工，请核对 GitHub 连接和完整本地历史后重试。"


def batch_status(now=None):
    """Advisory only. Use GitHub SHAs so concurrent fetches cannot mix local branch tips."""
    batches = open_batches()
    if batches is None:
        return "批次：未知（无法确认完整的 PR 列表）。"
    if not batches:
        return "批次：暂无。"
    tip = api(f"git/ref/heads/{devloop.NEXT}", timeout=4) or {}
    next_sha = tip.get("object", {}).get("sha")
    now = now or datetime.now(timezone.utc)
    oldest = min(datetime.fromisoformat(pr["created_at"].replace("Z", "+00:00")) for pr in batches)
    age = now - oldest
    yellow = age > timedelta(days=2)
    details = []
    deadline = monotonic() + 5
    for pr in batches:
        count = None
        if monotonic() < deadline:
            count = conflict_count(next_sha, pr["head"]["sha"], deadline=deadline)
        if count is not None and count > 10:
            yellow = True
        files = f"{count} 个文件" if count is not None else "未知"
        details.append(f"#{pr['number']} 冲突 {files}")
    duration = f"{age.days} 天 {age.seconds // 3600} 小时" if age >= timedelta() else "未知"
    return (f"批次{'（黄灯）' if yellow else ''}：最早已开 {duration}，与 {devloop.NEXT} "
            + "，".join(details) + "。暂停普通派工，只修本批阻塞项。")


def failed_tests(log):
    """Names of tests that finally failed. A test that passed on retry is flaky, not failed."""
    failed, flaky = [], set()
    for line in log.splitlines():
        line = STAMP.sub("", ANSI.sub("", line))
        retried = FLAKY.match(line)
        if retried:
            flaky.add(retried[1])
            continue
        for pattern in FAILED:
            found = pattern.match(line)
            if found:
                named = found.groupdict()
                name = f"{named['file']}.py {named['test']}" if named else found[1]
                failed += [name] if name not in failed else []
    return [name for name in failed if name not in flaky], sorted(flaky)


def failed_steps(job):
    return [step["name"] for step in job["steps"] if step.get("conclusion") in ("failure", "timed_out")]


def failed_jobs(run_id, retried=None):
    """[{job, steps, tests}] for one run, or None when it cannot be read. tests is None without log access.

    Pass a set as retried to also collect tests that only passed after a retry.
    """
    reply = api(f"actions/runs/{run_id}/jobs?per_page=100")
    if reply is None:
        return None
    found = []
    for job in reply["jobs"]:
        steps = failed_steps(job)
        red = job["conclusion"] in ("failure", "timed_out") and job["name"] != REPORT_JOB and steps != [JOIN_STEP]
        # A job that runs on several machines is named "verify-tests (2)".
        if not red and (retried is None or job["name"].split(" (")[0] not in RETRY_JOBS):
            continue
        log = api(f"actions/jobs/{job['id']}/logs", raw=True)
        failed, flaky = failed_tests(log) if log else (None, [])
        if retried is not None:
            retried.update(flaky)
        if not red:
            continue
        found.append(dict(job=job["name"], steps=steps, tests=failed))
    return found


def records(branch):
    """Only the workflow's own issues. An incomplete lookup cannot prove absence."""
    found = {}
    for page in range(1, 11):
        issues = api(f"issues?labels={LABEL}&state=open&per_page=100&page={page}")
        if not isinstance(issues, list):
            return None
        for issue in issues:
            body = issue.get("body") or ""
            if ("pull_request" not in issue and (issue.get("user") or {}).get("login") == "github-actions[bot]"
                    and body.startswith(f"`{branch}` 的检查是红的。")
                    and re.search(r"^<!-- gate-red run=([0-9]+) -->$", body, re.M)):
                found[issue["number"]] = issue
        if len(issues) < 100:
            return list(found.values())
    return None


def claim_issue(branch, state):
    """Find the sole open gate issue for this branch's current red run."""
    if state.get("state") != "红":
        return None, f"{branch} 当前不是红灯（{state.get('state', '未知')}），不写认领评论。"
    issues = records(branch)
    if issues is None:
        return None, "读不到完整的红灯记录，不写认领评论。"
    if len(issues) > 1:
        return None, "有多条红灯记录，无法确认唯一记录，不写认领评论。"
    if issues:
        recent = re.search(r"^- 最近一次：`([0-9a-f]{8,40})`(?:，|$)", issues[0]["body"], re.M)
        if recent and state.get("sha", "").startswith(recent[1]):
            return issues[0], None
    return None, "没有与当前红灯分支和提交匹配的未关闭记录，不写认领评论。"


def claim(issue):
    comments = api(f"issues/{issue['number']}/comments?per_page=100") or []
    names = [re.match(r"接手[:：]\s*(.+)", c["body"] or "") for c in comments]
    return next((f"{n[1].strip()}（{c['created_at'][:16].replace('T', ' ')} UTC）"
                 for n, c in reversed(list(zip(names, comments))) if n), None)


def read(branch):
    """State of every workflow together. One red makes the branch red, one unknown means it is not green."""
    found = [read_workflow(branch, name) for name in (WORKFLOW, *OTHERS)]
    for wanted in ("红", "未知"):
        same = [state for state in found if state["state"] == wanted]
        if same:
            return same[0] | dict(jobs=[job for state in same for job in state.get("jobs") or []])
    return found[0]


def read_workflow(branch, workflow, *, current_sha=None):
    """State of the newest finished run of one workflow, plus how long it has been red."""
    reply = api(f"actions/workflows/{workflow}/runs?branch={branch}&event=push&per_page=50")
    runs = reply and reply.get("workflow_runs")
    if not runs:
        return dict(state="未知", why=f"读不到 {workflow} 在 GitHub 的运行记录")
    if current_sha and (runs[0].get("head_sha") != current_sha or runs[0].get("status") != "completed"
                        or runs[0].get("conclusion") not in ("success", "failure", "timed_out")):
        return dict(state="未知", why=f"{workflow} 尚无这个提交的完整结果")
    done = [r for r in runs if r["conclusion"] in ("success", "failure", "timed_out")]
    if not done:
        return dict(state="未知", why=f"{workflow} 还没有跑完的检查")
    newest = done[0]
    state = dict(branch=branch, sha=newest["head_sha"], at=newest["created_at"], url=newest["html_url"],
                 running=[r["head_sha"] for r in runs if r["status"] != "completed"])
    if newest["conclusion"] == "success":
        return state | dict(state="绿")
    jobs = failed_jobs(newest["id"])
    if jobs == []:
        # GitHub calls a run failed when a job only waited too long for a machine. Nobody can repair that.
        return state | dict(state="未知", why=f"{workflow} 在 {newest['head_sha'][:8]} 有任务被取消，没有完整结果")
    streak = []
    for run in done:
        if run["conclusion"] == "success":
            break
        streak.append(run)
    if jobs is None:
        jobs = [dict(job=workflow, steps=[], tests=None)]
    return state | dict(state="红", streak=len(streak), since=streak[-1]["head_sha"], jobs=jobs)


def describe(jobs, indent=""):
    for job in jobs or []:
        yield f"{indent}- {job['job']}：{'；'.join(job['steps']) or '没有读到失败的步骤'}"
        if job["tests"] is None:
            yield f"{indent}  - 具体测试要登录后才能读日志"
        for name in (job["tests"] or [])[:15]:
            yield f"{indent}  - `{name}`"
        if job["tests"] and len(job["tests"]) > 15:
            yield f"{indent}  - 还有 {len(job['tests']) - 15} 个，见日志"


def repair_in_flight(state, root):
    """A newer pushed commit that says it fixes the red, still waiting for its own result."""
    for sha in state.get("running", []):
        note = devloop.git("log", "-30", "--format=%h%x00%B%x01", f"{state['sha']}..{sha}", root=root, check=False)
        for entry in note.split("\x01"):
            short, _, text = entry.strip().partition("\x00")
            if FIXES.search(text):
                return short, FIXES.search(text)[1]
    return None


def names_real_failure(claimed, jobs, recorded=""):
    """A repair has to name something that is red now: a job, a step, a test file or a test."""
    known = recorded.split("## 怎么修")[0]
    for job in jobs or []:
        known += "\n".join(["", job["job"], *job["steps"], *(job["tests"] or [])])
        if job["tests"] is None and not recorded:
            return True  # The log needs a login, so the name cannot be checked here.
    words = [w for w in re.split(r"[\s`,，、/]+", claimed) if len(w) >= 6]
    return any(word in known for word in words)


def push_problems(branch, commits, root=devloop.ROOT):
    """While the shared branch is red, only repairs may be pushed on top of it."""
    texts = {c: devloop.git("log", "-1", "--format=%B", c, root=root) for c in commits}

    def free(text):
        return OVERRIDE.search(text) or text.startswith("Revert ")

    if all(free(text) for text in texts.values()):
        return []
    state = read(branch)
    if state["state"] == "未知":
        print(f"共享分支的检查状态：未知（{state['why']}）。不能当成绿，推完请自己去看一眼。")
        return []
    if state["state"] == "绿":
        return []
    jobs = state["jobs"]
    issue, _ = claim_issue(branch, state)
    recorded = (issue["body"] or "") if issue else ""
    blocked = [c for c, text in texts.items() if not free(text)
               and not (FIXES.search(text) and names_real_failure(FIXES.search(text)[1], jobs, recorded))]
    if not blocked:
        return []
    repair = repair_in_flight(state, root)
    if repair:
        print(f"{branch} 还是红的，但修复 {repair[0]} 已经推上去，正在等结果。这次先放行，它没修好就要停下来。")
        return []
    where = "\n".join(describe(jobs, "    "))
    return [f"{branch} 的检查是红的（从 {state['since'][:8]} 起连续 {state['streak']} 次），先修好再加新功能。\n{where}\n"
            f"    修它的提交，在说明里写一行 Fixes-red: <上面的测试或任务名>，名字要对得上。\n"
            f"    确实要先推，写一行 Red-ok: <理由>，会进当天复盘。\n"
            f"    被拦的提交：{'、'.join(c[:8] for c in blocked)}"]


def stable_problems(tip, root=devloop.ROOT):
    """The stable branch only moves to a commit of the development branch whose every push check is green."""
    stable, dev = devloop.STABLE, devloop.DEV
    if not devloop.git("branch", "-r", "--contains", tip, "--list", f"origin/{dev}", root=root, check=False).strip():
        return [f"{stable} 只能前进到 {dev} 上已有的提交。先把改动合进 {dev}，变绿后再更新 {stable}。"
                f"已经合进去的话，本机记的 origin/{dev} 是旧的，先运行 git fetch origin。"]
    waiting = []
    for workflow in (WORKFLOW, *OTHERS):
        reply = api(f"actions/workflows/{workflow}/runs?head_sha={tip}&event=push&per_page=10")
        runs = reply and reply.get("workflow_runs")
        result = runs[0]["conclusion"] or "还没跑完" if runs else "读不到结果"
        if result != "success":
            waiting.append(f"{workflow}：{result}")
    return [f"{stable} 只放检查全绿的提交，{tip[:8]} 还不是。" + "；".join(waiting)] if waiting else []


def issue_body(branch, state, jobs, first_seen):
    lines = [f"`{branch}` 的检查是红的。修绿之前不加新功能，规则见 `AGENTS.md`。", "",
             f"- 从 `{state['since'][:8]}` 开始，已经连续 {state['streak']} 次",
             f"- 最近一次：`{state['sha'][:8]}`，{state['url']}", "", "## 红在哪里", "", *describe(jobs), "",
             "## 怎么修", "", "1. 先写上谁在修：`python3 scripts/gate_status.py --claim 名字`",
             "2. 在本机重现，修真正的原因。不能跳过测试，也不能只把等待时间调长。",
             "3. 提交说明里写一行 `Fixes-red: <测试或任务名>`。", "",
             "这条由 CI 维护，变绿后自动关闭。", "", f"<!-- gate-red run={first_seen} -->"]
    return "\n".join(lines) + "\n"


def latest_push(branch, run_id, sha):
    reply = api(f"actions/workflows/{WORKFLOW}/runs?branch={branch}&event=push&per_page=1")
    runs = reply and reply.get("workflow_runs")
    return bool(runs and runs[0].get("id") == run_id and runs[0].get("head_sha") == sha)


def update_issue(number, changes):
    saved = api(f"issues/{number}", "PATCH", changes)
    if not saved or saved.get("number") != number or any(saved.get(k) != v for k, v in changes.items()):
        print(f"::warning::未确认 #{number} 的更新结果，请到 GitHub 核实。")
        return False
    return True


def report(run_id, run_number, sha, results):
    """Keep exactly one open issue while the branch is red. Runs may finish out of order."""
    branch = os.environ["GITHUB_REF_NAME"]
    existing = records(branch)
    if existing is None or len(existing) > 1:
        print("无法确认本分支的红灯记录，保持不变。")
        return
    issue = existing[0] if existing else None
    seen = re.search(r"<!-- gate-red run=(\d+) -->", issue["body"] or "") if issue else None
    if seen and int(seen[1]) > run_number:
        print("已经有更新的结果，这次不改记录。")
        return
    # Reading job logs can take minutes. Compare immutable values again just before writing.
    expected = [(i["number"], i["body"]) for i in existing]

    def unchanged():
        current = records(branch)
        if (current is None or [(i["number"], i["body"]) for i in current] != expected
                or not latest_push(branch, run_id, sha)):
            print("推送或红灯记录已变，或无法核对，本次不写入。")
            return False
        return True

    bad = sorted(name for name, item in results.items() if item["result"] == "failure")
    if any(results.get(name, {}).get("result") == "cancelled" for name in JOINED_JOBS):
        bad = [name for name in bad if name != "verify"]
    checks = [read_workflow(branch, name, current_sha=sha) for name in OTHERS]
    others = [state for state in checks if state["state"] == "红"]
    if not bad and not others:
        if (not results or any(item["result"] not in ("success", "skipped") for item in results.values())
                or any(state["state"] != "绿" for state in checks)):
            print("检查没有全部完成，记录保持不变。")
        elif issue and unchanged():
            number = issue["number"]
            if update_issue(number, {"state": "closed", "state_reason": "completed"}):
                print(f"变绿，关闭 #{number}")
                if not api(f"issues/{number}/comments", "POST", {"body": f"`{sha[:8]}` 变绿了，自动关闭。"}):
                    print(f"::warning::未确认 #{number} 的关闭评论是否写入。")
        return
    if bad:
        before = read_workflow(branch, WORKFLOW)
        red_before = before["state"] == "红"
        state = dict(sha=sha, url=f"https://github.com/{slug()}/actions/runs/{run_id}",
                     since=before["since"] if red_before else sha,
                     streak=before.get("streak", 0) + 1 if red_before else 1)
        jobs = failed_jobs(run_id) or [dict(job=name, steps=[], tests=None) for name in bad]
    else:
        state, jobs = others[0], []
    jobs = jobs + [job for other in others for job in other["jobs"]]
    body = issue_body(branch, state, jobs, run_number)
    if issue:
        if unchanged() and update_issue(issue["number"], {"body": body}):
            print(f"更新 #{issue['number']}")
        return
    if not unchanged():
        return
    if not api(f"labels/{LABEL}"):
        label = api("labels", "POST", {"name": LABEL, "color": "b60205", "description": "共享分支的检查是红的"})
        if not label and not api(f"labels/{LABEL}"):
            print("::warning::未确认红灯标签，暂不建单。")
            return
    if not unchanged():
        return
    made = api("issues", "POST", {"title": f"{branch} 的检查红了，先修它", "body": body, "labels": [LABEL]})
    if not made or not made.get("number"):
        print("::warning::未确认新建结果，请到 GitHub 核实。")
        return
    number = made["number"]
    print(f"新建 #{number}")
    # Only retire our own duplicate if it is still the record we just created.
    twins = records(branch) or []
    if (any(i["number"] < number for i in twins)
            and any(i["number"] == number and i["body"] == body for i in twins)
            and latest_push(branch, run_id, sha)):
        update_issue(number, {"state": "closed", "state_reason": "not_planned"})


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--branch", default=devloop.SHARED_BRANCHES[0])
    parser.add_argument("--batch-plan", action="store_true")
    parser.add_argument("--json", action="store_true")
    parser.add_argument("--claim", metavar="名字")
    parser.add_argument("--report", action="store_true", help=argparse.SUPPRESS)
    args = parser.parse_args()
    if args.batch_plan:
        if args.claim is not None or args.report or args.json or args.branch != devloop.DEV:
            parser.error("--batch-plan 仅用于查看进入 dev 的批次，请单独运行")
        code, line = batch_plan()
        print(line)
        return code
    if args.report:
        try:
            report(int(os.environ["GITHUB_RUN_ID"]), int(os.environ["GITHUB_RUN_NUMBER"]),
                   os.environ["GITHUB_SHA"], json.loads(os.environ["GATE_RESULTS"]))
        except Exception as error:  # Bookkeeping must not turn the gate red by itself.
            print(f"::warning::没能更新红灯记录：{type(error).__name__}: {error}")
        return 0
    if args.claim:
        state = read(args.branch)
        issue, problem = claim_issue(args.branch, state)
        if problem:
            print(problem)
            return 0 if state.get("state") in ("绿", "未知") else 2
        if not issue:
            print("现在没有可认领的红灯记录。")
            return 2
        ok = api(f"issues/{issue['number']}/comments", "POST", {"body": f"接手：{args.claim}"})
        print(f"已写上：{args.claim} 在修 #{issue['number']}" if ok
              else f"没能写上（需要 GitHub 登录）。请直接告诉用户你在修 #{issue['number']}。")
        return 0 if ok else 2

    state = read(args.branch)
    if args.json:
        print(json.dumps(state, ensure_ascii=False, indent=2))
    elif state["state"] == "未知":
        print(f"{args.branch}：未知。{state['why']}。不能当成绿。")
    elif state["state"] == "绿":
        print(f"{args.branch}：绿（{state['sha'][:8]}）。" + (f"还有 {len(state['running'])} 次在跑。" if state["running"] else ""))
    else:
        issue, _ = claim_issue(args.branch, state)
        repair = repair_in_flight(state, devloop.ROOT)
        print(f"{args.branch}：红。从 {state['since'][:8]} 起连续 {state['streak']} 次，最近是 {state['sha'][:8]}。")
        print("\n".join(describe(state["jobs"])))
        print(f"谁在修：{(issue and claim(issue)) or '还没有人写'}" + (f"（#{issue['number']}）" if issue else ""))
        print(f"修复 {repair[0]} 已推，正在等结果。" if repair else "先修它，再加新功能。")
    if not args.json:
        try:
            print(batch_status())
        except Exception:  # Advisory failures must not change the gate exit code.
            print("批次：未知（无法获取批次信息）。")
    return {"绿": 0, "红": 1}.get(state["state"], 2)


if __name__ == "__main__":
    sys.exit(main())
