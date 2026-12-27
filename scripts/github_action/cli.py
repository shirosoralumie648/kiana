"""Kiana 官方 GitHub Action 的命令行入口：validate 校验输入，run 执行一次动作。"""

from __future__ import annotations

import base64
import json
import os
import subprocess
import sys
import urllib.error
import urllib.parse
import urllib.request
from collections.abc import Iterable, Mapping

from . import core, prompts

API_VERSION = "2022-11-28"
USER_AGENT = "kiana-github-action"
DEFAULT_API_URL = "https://api.github.com"
_REQUEST_TIMEOUT_SECONDS = 30
_MAX_REDIRECTS = 5
_REDIRECT_CODES = (301, 302, 303, 307, 308)


class GitHubError(RuntimeError):
    """GitHub API 调用失败。"""


class _NoRedirect(urllib.request.HTTPRedirectHandler):
    """不自动跟 3xx：urllib 默认会把 Authorization 原样转发到重定向目标的主机。"""

    def redirect_request(self, req, fp, code, msg, headers, newurl):  # noqa: ANN001
        return None


def _origin(url: str) -> tuple[str, str, int | None]:
    parsed = urllib.parse.urlsplit(url)
    port = parsed.port
    if port is None and parsed.scheme == "https":
        port = 443
    elif port is None and parsed.scheme == "http":
        port = 80
    return (parsed.scheme.lower(), (parsed.hostname or "").lower(), port)


class GitHub:
    def __init__(self, token: str, api_url: str = DEFAULT_API_URL) -> None:
        self.token = token
        self.api_url = api_url.rstrip("/")

    def request(
        self,
        method: str,
        path: str,
        *,
        body: object = None,
        accept: str = "application/vnd.github+json",
    ) -> object:
        url = path if path.startswith(("http://", "https://")) else self.api_url + path
        headers = {
            "Accept": accept,
            "Authorization": f"Bearer {self.token}",
            "X-GitHub-Api-Version": API_VERSION,
            "User-Agent": USER_AGENT,
        }
        data = None
        if body is not None:
            data = json.dumps(body).encode("utf-8")
            headers["Content-Type"] = "application/json"
        redirects = 0
        while True:
            request = urllib.request.Request(url, data=data, headers=headers, method=method)
            try:
                with urllib.request.build_opener(_NoRedirect).open(
                    request, timeout=_REQUEST_TIMEOUT_SECONDS
                ) as response:
                    raw = response.read()
                    content_type = response.headers.get("Content-Type", "")
                break
            except urllib.error.HTTPError as error:
                location = error.headers.get("Location") if error.headers else None
                if error.code in _REDIRECT_CODES and location:
                    if redirects >= _MAX_REDIRECTS:
                        raise GitHubError(f"{method} {path} -> 重定向次数过多") from error
                    redirects += 1
                    next_url = urllib.parse.urljoin(url, location)
                    if _origin(next_url) != _origin(url):
                        headers.pop("Authorization", None)
                        headers.pop("X-GitHub-Api-Version", None)
                    if error.code == 303:
                        method = "GET"
                        data = None
                        headers.pop("Content-Type", None)
                    error.close()
                    url = next_url
                    continue
                detail = error.read().decode("utf-8", "replace")[:300]
                raise GitHubError(f"{method} {path} -> HTTP {error.code}: {detail}") from error
            except urllib.error.URLError as error:
                raise GitHubError(f"{method} {path} -> {error.reason}") from error
            except OSError as error:
                raise GitHubError(f"{method} {path} -> {error}") from error
        if "json" in content_type:
            try:
                return json.loads(raw)
            except json.JSONDecodeError:
                return None
        return raw.decode("utf-8", "replace")


def main(argv: list[str] | None = None) -> int:
    args = list(sys.argv[1:] if argv is None else argv)
    if args == ["validate"]:
        return validate_command(os.environ)
    if args == ["run"]:
        return run_command(os.environ)
    print("用法: github_action.py validate | run", file=sys.stderr)
    return 2


def validate_command(env: Mapping[str, str]) -> int:
    try:
        task = env.get("KIANA_ACTION_TASK", "")
        if task not in core.TASKS:
            raise core.InputError(f"task 必须是 {'/'.join(core.TASKS)}，收到 {task!r}")
        if not core.valid_version(env.get("KIANA_ACTION_VERSION", "")):
            raise core.InputError("version 必须是固定版本 tag（例如 v0.1.1），不接受空或 latest")
        core.parse_budget(
            env.get("KIANA_ACTION_MAX_COST_USD", ""),
            env.get("KIANA_ACTION_MAX_TURNS", ""),
            env.get("KIANA_ACTION_MAX_WALL_CLOCK_MS", ""),
        )
    except core.InputError as error:
        print(f"::error::{core.escape_workflow_command(str(error))}")
        return 1
    print("Kiana Action 输入校验通过")
    return 0


def run_command(env: Mapping[str, str]) -> int:
    task = env.get("KIANA_ACTION_TASK", "")
    try:
        if task not in core.TASKS:
            raise core.InputError(f"task 必须是 {'/'.join(core.TASKS)}，收到 {task!r}")
        budget = core.parse_budget(
            env.get("KIANA_ACTION_MAX_COST_USD", ""),
            env.get("KIANA_ACTION_MAX_TURNS", ""),
            env.get("KIANA_ACTION_MAX_WALL_CLOCK_MS", ""),
        )
    except core.InputError as error:
        print(f"::error::{core.escape_workflow_command(str(error))}")
        return 1

    summary = env.get("GITHUB_STEP_SUMMARY")
    repo = env.get("GITHUB_REPOSITORY", "")
    event_name = env.get("GITHUB_EVENT_NAME", "")
    event = _load_event(env)
    client = GitHub(env.get("GITHUB_TOKEN", ""), env.get("GITHUB_API_URL", DEFAULT_API_URL))
    secrets = _secret_values(env)

    try:
        skip = _gate(task, event_name, event, repo, client)
    except GitHubError as error:
        skip = f"权限检查失败（{error}），跳过，没有调用模型"
    if skip is not None:
        return _skipped(env, summary, task, skip, secrets)
    if not core.has_model_key(env):
        return _skipped(
            env, summary, task, "没有配置模型密钥（工作流 env 里的 ${{ secrets.* }}），跳过，没有调用模型", secrets
        )

    number = _target_number(event_name, event)
    context = _build_context(event_name, event, client, repo, number, task)
    prompt = prompts.build_prompt(task, context)

    result, error = _run_kiana(task, budget, prompt, env)
    if error is not None or result is None:
        message = core.redact_secrets(error or "没有 result 对象", secrets)
        _append(summary, f"## Kiana GitHub Action · {task}\n\n运行失败：{message}\n")
        if number is not None:
            try:
                _upsert_comment(client, repo, number, core.build_failure_body(task, message))
            except GitHubError:
                pass
        _set_outputs(env, {"result": "error", "cost-usd": "0", "stop-reason": "error", "budget-exhausted": "false"})
        print(f"::error::{core.escape_workflow_command(message)}")
        return 1

    extra: list[str] = []
    done: list[str] = []
    degraded = 0
    text: str | None = None

    if task == "review":
        findings = core.extract_findings(core.result_text(result))
        if findings is not None:
            added = core.added_lines_by_file(context.get("diff", ""))
            valid, invalid = core.validate_inline_findings(findings, added)
            degraded = len(invalid)
            if valid and number is not None:
                try:
                    _post_review(client, repo, number, valid, secrets)
                except GitHubError as post_error:
                    extra.append(f"行内评论发送失败（{post_error}）")
            text = core.render_findings(findings)

    budget_exhausted = core.is_budget_exhausted(result)
    is_error = bool(result.get("is_error")) and not budget_exhausted

    if task == "fix" and not budget_exhausted and not is_error:
        if number is None:
            extra.append("没有可用的 issue/PR 编号，未创建 PR")
        else:
            try:
                url, note, failed = _publish_fix(env, repo, number, event, core.result_text(result), secrets)
            except GitHubError as publish_error:
                url, note, failed = None, f"创建草稿 PR 失败：{publish_error}", True
            if failed:
                is_error = True
                extra.append(note)
            elif url:
                done.append(note)
            elif note:
                extra.append(note)

    body = core.redact_secrets(
        core.build_comment_body(task, result, text=text, extra=extra, done=done, degraded=degraded, is_error=is_error),
        secrets,
    )
    if number is not None:
        try:
            _upsert_comment(client, repo, number, body)
        except GitHubError as comment_error:
            warning = core.redact_secrets(str(comment_error), secrets)
            print(f"::warning::写评论失败：{core.escape_workflow_command(warning)}")

    summary_text = core.redact_secrets(
        core.build_step_summary(task, result, text=text, extra=extra, done=done, degraded=degraded, is_error=is_error),
        secrets,
    )
    _append(summary, summary_text)
    result_value = core.redact_secrets(core.result_text(result), secrets)[:1000].replace("\n", " ")
    if budget_exhausted:
        result_value = "budget"
    elif is_error:
        result_value = "error"
    _set_outputs(
        env,
        {
            "result": result_value,
            "cost-usd": f"{core.total_cost(result):.4f}",
            "stop-reason": str(result.get("stop_reason") or ""),
            "budget-exhausted": "true" if budget_exhausted else "false",
        },
    )
    if budget_exhausted:
        print("::error::Kiana 到达预算上限，已停止")
        return 1
    if is_error:
        print("::error::Kiana 运行失败")
        return 1
    return 0


def _skipped(env: Mapping[str, str], summary: str | None, task: str, reason: str, secrets: Iterable[str] = ()) -> int:
    reason = core.redact_secrets(reason, secrets)
    _append(summary, core.build_skip_summary(task, reason))
    _set_outputs(env, {"result": "skipped", "cost-usd": "0", "stop-reason": "skipped", "budget-exhausted": "false"})
    print(f"已跳过：{reason}")
    return 0


def _gate(task: str, event_name: str, event: dict, repo: str, client: GitHub) -> str | None:
    """返回跳过原因；返回 None 表示可以继续。"""
    if event_name == "issue_comment":
        comment = event.get("comment") or {}
        if core.is_bot_comment(comment):
            return "机器人自己的评论，跳过"
        requested = core.comment_task(comment.get("body"))
        if requested is None:
            return "评论里没有 /kiana 点名，跳过"
        if requested != task:
            return f"评论点名的是 {requested}，与 task={task} 不符，跳过"
        actor = (comment.get("user") or {}).get("login", "")
        if not actor:
            return "评论没有作者，跳过"
        try:
            payload = client.request("GET", f"/repos/{repo}/collaborators/{actor}/permission")
        except GitHubError as error:
            return f"查询 {actor} 的仓库权限失败（{error}），跳过，没有调用模型"
        if not core.permission_verdict(payload):
            permission = payload.get("permission") if isinstance(payload, dict) else None
            return f"{actor} 没有写权限（permission={permission}），跳过，没有调用模型"
        issue = event.get("issue") or {}
        if issue.get("pull_request"):
            try:
                pull = client.request("GET", f"/repos/{repo}/pulls/{issue.get('number')}")
            except GitHubError as error:
                return f"读取 PR 信息失败（{error}），跳过"
            if core.is_fork_pr(pull, repo):
                return "目标 PR 来自分叉仓库，跳过"
        return None
    if event_name == "pull_request":
        pull = event.get("pull_request") or {}
        if pull.get("draft"):
            return "草稿 PR，跳过"
        if core.is_fork_pr(pull, repo):
            return "来自分叉仓库的 PR 拿不到密钥，也不该写评论，跳过"
        if not core.is_trusted_association(pull.get("author_association")):
            return f"PR 作者关联 {pull.get('author_association')!r} 不是仓库成员，跳过"
        return None
    if event_name == "workflow_run":
        run = event.get("workflow_run") or {}
        if run.get("conclusion") != "failure":
            return "workflow_run 不是失败，跳过"
        head_repo = run.get("head_repository") or {}
        if head_repo.get("full_name") != repo:
            return "workflow_run 的 head_repository 不是本仓库，跳过"
        return None
    return f"不支持的事件 {event_name!r}，跳过"


def _target_number(event_name: str, event: dict) -> int | None:
    if event_name == "pull_request":
        pull = event.get("pull_request") or {}
        return pull.get("number") or event.get("number")
    if event_name == "issue_comment":
        return (event.get("issue") or {}).get("number")
    if event_name == "workflow_run":
        pull_requests = (event.get("workflow_run") or {}).get("pull_requests") or []
        if pull_requests and isinstance(pull_requests[0], dict):
            return pull_requests[0].get("number")
        return None
    return None


def _build_context(
    event_name: str, event: dict, client: GitHub, repo: str, number: int | None, task: str = ""
) -> dict[str, str]:
    context: dict[str, str] = {"repository": repo}
    if event_name == "pull_request":
        pull = event.get("pull_request") or {}
        context["title"] = pull.get("title") or ""
        context["body"] = pull.get("body") or ""
        if number is not None:
            context["diff"] = _fetch_diff(client, repo, number)
            context["comments"] = _fetch_comments(client, repo, number)
    elif event_name == "issue_comment":
        issue = event.get("issue") or {}
        comment = event.get("comment") or {}
        context["title"] = issue.get("title") or ""
        context["body"] = issue.get("body") or ""
        author = (comment.get("user") or {}).get("login", "")
        said = f"{author}: {comment.get('body') or ''}"
        if issue.get("pull_request") and number is not None:
            context["diff"] = _fetch_diff(client, repo, number)
            context["comments"] = _fetch_comments(client, repo, number) + "\n" + said
            if task == "diagnose":
                sha = _fetch_pr_head_sha(client, repo, number)
                logs = _fetch_failed_logs_for_sha(client, repo, sha)
                if logs:
                    context["logs"] = logs
        else:
            context["comments"] = said
    elif event_name == "workflow_run":
        run = event.get("workflow_run") or {}
        context["title"] = run.get("display_title") or run.get("name") or ""
        context["body"] = (
            f"workflow: {run.get('name')}; conclusion: {run.get('conclusion')}; "
            f"head_sha: {run.get('head_sha')}; html_url: {run.get('html_url')}"
        )
        context["logs"] = _fetch_failed_logs(client, repo, run.get("id"))
    return context


def _fetch_diff(client: GitHub, repo: str, number: int) -> str:
    try:
        text = client.request("GET", f"/repos/{repo}/pulls/{number}", accept="application/vnd.github.v3.diff")
    except GitHubError:
        return ""
    return text if isinstance(text, str) else ""


def _list_pages(client: GitHub, path: str) -> list:
    """按 page 递增取完所有分页（每页 100 条）。"""
    items: list = []
    page = 1
    separator = "&" if "?" in path else "?"
    while True:
        batch = client.request("GET", f"{path}{separator}per_page=100&page={page}")
        if not isinstance(batch, list) or not batch:
            break
        items.extend(batch)
        if len(batch) < 100:
            break
        page += 1
    return items


def _fetch_comments(client: GitHub, repo: str, number: int) -> str:
    try:
        items = _list_pages(client, f"/repos/{repo}/issues/{number}/comments")
    except GitHubError:
        return ""
    lines = []
    for item in items:
        if isinstance(item, dict):
            user = (item.get("user") or {}).get("login", "")
            lines.append(f"{user}: {item.get('body') or ''}")
    return "\n".join(lines)


def _fetch_pr_head_sha(client: GitHub, repo: str, number: int) -> str:
    try:
        pull = client.request("GET", f"/repos/{repo}/pulls/{number}")
    except GitHubError:
        return ""
    if isinstance(pull, dict):
        head = pull.get("head") or {}
        if isinstance(head, dict):
            return str(head.get("sha") or "")
    return ""


def _fetch_failed_logs_for_sha(client: GitHub, repo: str, sha: str) -> str:
    """issue_comment 分支用：按 PR 的 head SHA 找最近失败的 workflow run 并抓失败日志。"""
    if not sha:
        return ""
    try:
        payload = client.request("GET", f"/repos/{repo}/actions/runs?head_sha={sha}&per_page=10")
    except GitHubError:
        return ""
    runs = payload.get("workflow_runs") if isinstance(payload, dict) else None
    if not isinstance(runs, list):
        return ""
    chunks: list[str] = []
    for run in runs:
        if not isinstance(run, dict) or run.get("conclusion") != "failure":
            continue
        logs = _fetch_failed_logs(client, repo, run.get("id"))
        if logs:
            chunks.append(logs)
        if len(chunks) >= 2:
            break
    return "\n\n".join(chunks)[: prompts.MAX_DATA_CHARS]


def _fetch_failed_logs(client: GitHub, repo: str, run_id: object) -> str:
    jobs: list = []
    page = 1
    while True:
        try:
            payload = client.request("GET", f"/repos/{repo}/actions/runs/{run_id}/jobs?per_page=100&page={page}")
        except GitHubError:
            break
        if not isinstance(payload, dict):
            break
        batch = payload.get("jobs") or []
        if not isinstance(batch, list) or not batch:
            break
        jobs.extend(batch)
        if len(batch) < 100:
            break
        page += 1
    chunks = []
    for job in jobs:
        if not isinstance(job, dict) or job.get("conclusion") not in ("failure", "timed_out", "startup_failure"):
            continue
        try:
            text = client.request("GET", f"/repos/{repo}/actions/jobs/{job.get('id')}/logs")
        except GitHubError:
            continue
        if isinstance(text, str):
            chunks.append(f"job: {job.get('name')}\n{text}")
    return "\n\n".join(chunks)[: prompts.MAX_DATA_CHARS]


def _secret_values(env: Mapping[str, str]) -> list[str]:
    values = [env.get("GITHUB_TOKEN", "")]
    values.extend(env.get(name, "") for name in core.SECRET_ENV_VARS)
    return [value for value in values if value]


_BASE_ENV_PASSTHROUGH = (
    "PATH",
    "HOME",
    "USER",
    "LANG",
    "LC_ALL",
    "TMPDIR",
    "TEMP",
    "TMP",
    "SYSTEMROOT",
    "COMSPEC",
    "PATHEXT",
    "APPDATA",
    "LOCALAPPDATA",
    "GITHUB_WORKSPACE",
    "HTTP_PROXY",
    "HTTPS_PROXY",
    "NO_PROXY",
    "ALL_PROXY",
    "http_proxy",
    "https_proxy",
    "no_proxy",
    "all_proxy",
    "SSL_CERT_FILE",
    "SSL_CERT_DIR",
    "NODE_EXTRA_CA_CERTS",
    "REQUESTS_CA_BUNDLE",
    "CURL_CA_BUNDLE",
    "GIT_SSL_CAINFO",
    "USERPROFILE",
    "WINDIR",
    "ProgramFiles",
    "ProgramData",
    "HOMEDRIVE",
    "HOMEPATH",
    "TZ",
)


def _git_env(env: Mapping[str, str]) -> dict[str, str]:
    """给 git 子进程的最小环境：不带 GITHUB_TOKEN，也不带模型密钥。"""
    child = {name: env[name] for name in _BASE_ENV_PASSTHROUGH if name in env}
    for name, value in env.items():
        if name.startswith(("GIT_", "SSH_")):
            child[name] = value
    child.setdefault("GIT_TERMINAL_PROMPT", "0")
    return child


def _child_env(env: Mapping[str, str]) -> dict[str, str]:
    """给 kiana 子进程的最小环境：不把 GITHUB_TOKEN 和事件变量传进去。"""
    child = {name: env[name] for name in _BASE_ENV_PASSTHROUGH if name in env}
    for name in core.SECRET_ENV_VARS:
        if env.get(name):
            child[name] = env[name]
    for name in core.PROVIDER_CONFIG_ENV_VARS:
        if env.get(name):
            child[name] = env[name]
    for name, value in env.items():
        if name.startswith("KIANA_"):
            child[name] = value
    child.setdefault("GIT_TERMINAL_PROMPT", "0")
    return child


def _run_kiana(
    task: str, budget: Mapping[str, float], prompt: str, env: Mapping[str, str]
) -> tuple[dict | None, str | None]:
    command = core.kiana_command(task, budget, prompt)
    for line in core.mask_commands(_secret_values(env)):
        print(line)
    timeout = budget["max_wall_clock_ms"] / 1000 + 120
    try:
        completed = subprocess.run(
            command,
            capture_output=True,
            text=True,
            encoding="utf-8",
            errors="replace",
            stdin=subprocess.DEVNULL,
            timeout=timeout,
            env=_child_env(env),
        )
    except FileNotFoundError:
        return None, "找不到 kiana 可执行文件（安装步骤可能失败了）"
    except subprocess.TimeoutExpired:
        return None, f"kiana 超过 {timeout:.0f} 秒还没结束"
    except OSError as error:
        return None, f"无法启动 kiana：{error}"
    result = core.parse_result_object(completed.stdout or "")
    if result is None:
        tail = (completed.stderr or completed.stdout or "")[-500:]
        return None, f"没有在 kiana 的输出里找到 result 对象（退出码 {completed.returncode}）：{tail}"
    if completed.returncode != 0 and not core.is_budget_exhausted(result):
        result = {**result, "is_error": True}
    return result, None


def _post_review(client: GitHub, repo: str, number: int, findings: list[dict], secrets: Iterable[str] = ()) -> object:
    comments = []
    for finding in findings:
        path = finding.get("file") or finding.get("path")
        severity = core.redact_secrets(str(finding.get("severity", "note")), secrets)
        summary = core.redact_secrets(str(finding.get("summary", "")), secrets)
        comments.append(
            {
                "path": path,
                "line": finding.get("line"),
                "side": "RIGHT",
                "body": f"**{severity}** {summary}".strip(),
            }
        )
    return client.request(
        "POST",
        f"/repos/{repo}/pulls/{number}/reviews",
        body={"event": "COMMENT", "body": "Kiana 的审查发现（见行内评论）。", "comments": comments},
    )


def _upsert_comment(client: GitHub, repo: str, number: int, body: str) -> object:
    comments = _list_pages(client, f"/repos/{repo}/issues/{number}/comments")
    existing = core.select_marker_comment(comments)
    if existing is not None and "id" in existing:
        return client.request("PATCH", f"/repos/{repo}/issues/comments/{existing['id']}", body={"body": body})
    return client.request("POST", f"/repos/{repo}/issues/{number}/comments", body={"body": body})


def _changed_files(env: Mapping[str, str]) -> list[str]:
    files: set[str] = set()
    for args in (
        ["git", "diff", "--no-renames", "--name-only", "-z", "HEAD"],
        ["git", "ls-files", "-z", "--others", "--exclude-standard"],
    ):
        completed = subprocess.run(
            args,
            capture_output=True,
            text=True,
            encoding="utf-8",
            errors="replace",
            stdin=subprocess.DEVNULL,
            env=_git_env(env),
        )
        if completed.returncode != 0:
            detail = (completed.stderr or completed.stdout or "")[-300:]
            raise GitHubError(f"读取改动文件失败（{' '.join(args[:3])}）：{detail}")
        files.update(part for part in completed.stdout.split("\0") if part.strip())
    return sorted(files)


def _is_workflow_path(path: str) -> bool:
    normalized = path.replace("\\", "/").lower()
    while normalized.startswith("./"):
        normalized = normalized[2:]
    normalized = normalized.lstrip("/")
    return normalized.startswith(".github/workflows/")


def _default_branch(event: dict) -> str:
    repository = event.get("repository") or {}
    return repository.get("default_branch") or "main"


def _publish_fix(
    env: Mapping[str, str],
    repo: str,
    number: int,
    event: dict,
    text: str,
    secrets: Iterable[str] = (),
) -> tuple[str | None, str, bool]:
    """提交并推送 kiana/fix-* 分支，再建一个草稿 PR。返回 (PR 地址, 说明, 是否失败)。"""
    files = _changed_files(env)
    blocked = [path for path in files if _is_workflow_path(path)]
    if blocked:
        return None, f"改动涉及 .github/workflows/**（{', '.join(blocked)}），已拒绝提交和推送", True
    if not files:
        return None, "Kiana 没有改动任何文件，未创建 PR", False
    run_id = env.get("GITHUB_RUN_ID", "").strip()
    attempt = env.get("GITHUB_RUN_ATTEMPT", "").strip()
    suffix = f"{run_id}-{attempt}" if attempt else run_id
    branch = f"kiana/fix-{number}-{suffix}" if suffix else f"kiana/fix-{number}"
    title = f"Kiana 的修复（#{number}）"
    body = "由 Kiana GitHub Action 生成的草稿。\n\n" + core.redact_secrets(text, secrets)[:2000]
    git_env = _git_env(env)
    for args in (
        ["git", "checkout", "-b", branch],
        ["git", "add", "-A"],
        ["git", "-c", "user.name=Kiana", "-c", "user.email=kiana@users.noreply.github.com", "commit", "-m", title],
    ):
        completed = subprocess.run(
            args,
            capture_output=True,
            text=True,
            encoding="utf-8",
            errors="replace",
            stdin=subprocess.DEVNULL,
            env=git_env,
        )
        if completed.returncode != 0:
            detail = (completed.stderr or completed.stdout or "")[-300:]
            return None, f"git 步骤失败（{' '.join(args[:2])}）：{detail}", True
    server = env.get("GITHUB_SERVER_URL", "https://github.com").rstrip("/")
    token = env.get("GITHUB_TOKEN", "")
    auth = base64.b64encode(f"x-access-token:{token}".encode()).decode()
    push_env = dict(git_env)
    push_env.update(
        {
            "GIT_CONFIG_COUNT": "1",
            "GIT_CONFIG_KEY_0": "http.extraheader",
            "GIT_CONFIG_VALUE_0": f"Authorization: basic {auth}",
        }
    )
    completed = subprocess.run(
        ["git", "push", f"{server}/{repo}.git", f"HEAD:refs/heads/{branch}"],
        capture_output=True,
        text=True,
        encoding="utf-8",
        errors="replace",
        stdin=subprocess.DEVNULL,
        env=push_env,
    )
    if completed.returncode != 0:
        detail = core.redact_secrets((completed.stderr or completed.stdout or "")[-300:], [token])
        return None, f"git push 失败：{detail}", True
    client = GitHub(token, env.get("GITHUB_API_URL", DEFAULT_API_URL))
    pull = client.request(
        "POST",
        f"/repos/{repo}/pulls",
        body={"title": title, "head": branch, "base": _default_branch(event), "body": body, "draft": True},
    )
    url = pull.get("html_url") if isinstance(pull, dict) else None
    if not url and isinstance(pull, dict) and pull.get("number"):
        url = f"{server}/{repo}/pull/{pull['number']}"
    if not url:
        return None, "已创建草稿 PR（响应里没有 html_url）", False
    return url, f"已创建草稿 PR：{url}", False


def _load_event(env: Mapping[str, str]) -> dict:
    path = env.get("GITHUB_EVENT_PATH", "")
    if not path:
        return {}
    try:
        with open(path, encoding="utf-8") as handle:
            data = json.load(handle)
    except (OSError, json.JSONDecodeError):
        return {}
    return data if isinstance(data, dict) else {}


def _append(path: str | None, text: str) -> None:
    if not path:
        return
    with open(path, "a", encoding="utf-8") as handle:
        handle.write(text)


def _set_outputs(env: Mapping[str, str], values: Mapping[str, str]) -> None:
    path = env.get("GITHUB_OUTPUT")
    if not path:
        return
    with open(path, "a", encoding="utf-8") as handle:
        for key, value in values.items():
            text = str(value)
            if "\n" in text:
                delimiter = f"KIANA_{key.upper().replace('-', '_')}_EOF"
                while delimiter in text:
                    delimiter += "_"
                handle.write(f"{key}<<{delimiter}\n{text}\n{delimiter}\n")
            else:
                handle.write(f"{key}={text}\n")
