"""Kiana 官方 GitHub Action 的纯函数：输入校验、权限判定、diff 行号、ResultObject 解析与文案。

这里不做网络和文件访问，方便在 `scripts/test_github_action.py` 里直接单测。
"""

from __future__ import annotations

import json
import math
import os
import re
from collections.abc import Iterable, Mapping, Sequence
from decimal import Decimal

MARKER = "<!-- kiana-action -->"
TASKS = ("review", "diagnose", "fix")
WRITE_PERMISSIONS = frozenset({"admin", "maintain", "write"})
BUDGET_STOP_REASONS = frozenset({"costCapped", "timeCapped", "turnCapped", "tokenCapped"})
TRUSTED_ASSOCIATIONS = frozenset({"OWNER", "MEMBER", "COLLABORATOR"})

DEFAULT_MAX_COST_USD = "1"
DEFAULT_MAX_TURNS = "20"
DEFAULT_MAX_WALL_CLOCK_MS = "600000"

READ_ONLY_TOOLS = "read,grep,find,ls"
FIX_TOOLS = "read,grep,find,ls,edit,write"
WORKFLOW_DENY = "glob:actions=write:.github/workflows/**"
GIT_DENY = "glob:actions=write:.git/**"

# docs/wiki/user/models-and-providers.md「支持的 provider」表里直接就是密钥值的环境变量（含各区域和
# token-plan 变体）。任意一个非空就算配置了模型密钥，也会被脱敏和 ::add-mask::。
MODEL_KEY_ENV_VARS = (
    "AI_GATEWAY_API_KEY",
    "ANTHROPIC_API_KEY",
    "ANTHROPIC_AUTH_TOKEN",
    "ANTHROPIC_OAUTH_TOKEN",
    "ANT_LING_API_KEY",
    "AWS_ACCESS_KEY_ID",
    "AWS_BEARER_TOKEN_BEDROCK",
    "AWS_SECRET_ACCESS_KEY",
    "AWS_SESSION_TOKEN",
    "AZURE_OPENAI_API_KEY",
    "BASETEN_API_KEY",
    "CEREBRAS_API_KEY",
    "CLOUDFLARE_API_KEY",
    "COPILOT_GITHUB_TOKEN",
    "DEEPSEEK_API_KEY",
    "FIREWORKS_API_KEY",
    "GEMINI_API_KEY",
    "GOOGLE_CLOUD_API_KEY",
    "GROQ_API_KEY",
    "HF_TOKEN",
    "KIMI_API_KEY",
    "META_API_KEY",
    "MINIMAX_API_KEY",
    "MINIMAX_CN_API_KEY",
    "MISTRAL_API_KEY",
    "MOONSHOT_API_KEY",
    "NVIDIA_API_KEY",
    "OPENAI_API_KEY",
    "OPENROUTER_API_KEY",
    "QWEN_TOKEN_PLAN_API_KEY",
    "QWEN_TOKEN_PLAN_CN_API_KEY",
    "RADIUS_API_KEY",
    "TOGETHER_API_KEY",
    "TYPESAFE_API_KEY",
    "XAI_API_KEY",
    "XIAOMI_API_KEY",
    "XIAOMI_TOKEN_PLAN_AMS_API_KEY",
    "XIAOMI_TOKEN_PLAN_CN_API_KEY",
    "XIAOMI_TOKEN_PLAN_SGP_API_KEY",
    "ZAI_API_KEY",
    "ZAI_CODING_CN_API_KEY",
)

# provider 的配置类变量（区域、profile、凭证文件路径、project 等）：不是密钥值，不脱敏、不遮罩，
# 但 _child_env 要透传给 kiana，否则 AWS/GCP/Azure 的配置会丢。
PROVIDER_CONFIG_ENV_VARS = (
    "ANTHROPIC_FEDERATION_RULE_ID",
    "ANTHROPIC_IDENTITY_TOKEN_FILE",
    "ANTHROPIC_ORGANIZATION_ID",
    "ANTHROPIC_SERVICE_ACCOUNT_ID",
    "ANTHROPIC_WORKSPACE_ID",
    "AWS_BEDROCK_SKIP_AUTH",
    "AWS_CONFIG_FILE",
    "AWS_CONTAINER_AUTHORIZATION_TOKEN_FILE",
    "AWS_CONTAINER_CREDENTIALS_FULL_URI",
    "AWS_CONTAINER_CREDENTIALS_RELATIVE_URI",
    "AWS_DEFAULT_PROFILE",
    "AWS_DEFAULT_REGION",
    "AWS_EC2_METADATA_DISABLED",
    "AWS_EC2_METADATA_SERVICE_ENDPOINT",
    "AWS_ENDPOINT_URL_STS",
    "AWS_PROFILE",
    "AWS_REGION",
    "AWS_ROLE_ARN",
    "AWS_ROLE_SESSION_NAME",
    "AWS_SHARED_CREDENTIALS_FILE",
    "AWS_STS_REGIONAL_ENDPOINTS",
    "AWS_WEB_IDENTITY_TOKEN_FILE",
    "AZURE_OPENAI_API_VERSION",
    "AZURE_OPENAI_BASE_URL",
    "AZURE_OPENAI_DEPLOYMENT_NAME_MAP",
    "AZURE_OPENAI_RESOURCE_NAME",
    "CLOUDFLARE_ACCOUNT_ID",
    "CLOUDFLARE_GATEWAY_ID",
    "GCE_METADATA_HOST",
    "GCE_METADATA_IP",
    "GCLOUD_PROJECT",
    "GOOGLE_APPLICATION_CREDENTIALS",
    "GOOGLE_CLOUD_LOCATION",
    "GOOGLE_CLOUD_PROJECT",
)

# 只有真正的密钥值才脱敏 / ::add-mask::。KIANA_API_KEY 是云端账号密钥，不算「配置了模型密钥」
# （has_model_key 不看它），但出现在环境里也要抹掉。
SECRET_ENV_VARS = MODEL_KEY_ENV_VARS + ("AWS_CONTAINER_AUTHORIZATION_TOKEN", "KIANA_API_KEY")


class InputError(ValueError):
    """用户输入不合法。"""


def parse_positive_float(raw: str, name: str) -> float:
    try:
        value = float(str(raw).strip())
    except (TypeError, ValueError) as error:
        raise InputError(f"{name} 必须是正数，收到 {raw!r}") from error
    if not math.isfinite(value) or value <= 0:
        raise InputError(f"{name} 必须是正数，收到 {raw!r}")
    return value


def parse_positive_int(raw: str, name: str) -> int:
    try:
        value = int(str(raw).strip(), 10)
    except (TypeError, ValueError) as error:
        raise InputError(f"{name} 必须是正整数，收到 {raw!r}") from error
    if value <= 0:
        raise InputError(f"{name} 必须是正整数，收到 {raw!r}")
    return value


def parse_budget(max_cost_usd: str, max_turns: str, max_wall_clock_ms: str) -> dict:
    """校验三个预算输入；空、0、负数和非数字都抛 InputError。"""
    return {
        "max_cost_usd": parse_positive_float(max_cost_usd, "--max-cost-usd"),
        "max_turns": parse_positive_int(max_turns, "--max-turns"),
        "max_wall_clock_ms": parse_positive_int(max_wall_clock_ms, "--max-wall-clock-ms"),
    }


def _format_cost(cost: float) -> str:
    """用十进制原文格式化花费上限，避免 :g 的 6 位有效数字舍入超过上限。"""
    text = format(Decimal(str(cost)), "f")
    if "." in text:
        text = text.rstrip("0").rstrip(".")
    return text or "0"


def budget_flags(budget: Mapping[str, float]) -> list[str]:
    """把预算转成每次调用 `kiana -p` 都显式带上的 flag。"""
    cost_text = _format_cost(budget["max_cost_usd"])
    return [
        "--max-cost-usd",
        cost_text,
        "--max-turns",
        str(int(budget["max_turns"])),
        "--max-wall-clock-ms",
        str(int(budget["max_wall_clock_ms"])),
    ]


_VERSION_RE = re.compile(r"^v\d+(?:\.\d+)*(?:[-+][0-9A-Za-z][0-9A-Za-z.-]*)?$")


def valid_version(version: str) -> bool:
    """固定版本 tag：v 开头，不接受空串和 latest。"""
    if not isinstance(version, str) or not version.strip():
        return False
    if version.strip().lower() == "latest":
        return False
    return bool(_VERSION_RE.fullmatch(version.strip()))


def permission_verdict(payload: object) -> bool:
    """`GET /repos/{owner}/{repo}/collaborators/{actor}/permission` 的响应是否代表写权限。"""
    if not isinstance(payload, dict):
        return False
    for key in ("permission", "role_name"):
        value = payload.get(key)
        if isinstance(value, str) and value.lower() in WRITE_PERMISSIONS:
            return True
    return False


def is_bot_comment(comment: object) -> bool:
    if not isinstance(comment, dict):
        return False
    user = comment.get("user")
    if not isinstance(user, dict):
        return False
    return user.get("type") == "Bot"


def is_trusted_association(value: object) -> bool:
    return isinstance(value, str) and value in TRUSTED_ASSOCIATIONS


def is_fork_pr(pull: object, repo: str) -> bool:
    if not isinstance(pull, dict):
        return True
    head = pull.get("head")
    if not isinstance(head, dict):
        return True
    head_repo = head.get("repo")
    if not isinstance(head_repo, dict):
        return True
    return head_repo.get("full_name") != repo


def has_model_key(env: Mapping[str, str]) -> bool:
    if any(env.get(name, "").strip() for name in MODEL_KEY_ENV_VARS):
        return True
    path = env.get("GOOGLE_APPLICATION_CREDENTIALS", "").strip()
    if not path:
        return False
    try:
        return os.path.isfile(path) and os.path.getsize(path) > 0
    except OSError:
        return False


def comment_task(body: object) -> str | None:
    """从 issue_comment 的正文里读出 `/kiana review|diagnose|fix` 点名。"""
    if not isinstance(body, str):
        return None
    for raw in body.splitlines():
        parts = raw.strip().split()
        if not parts or parts[0] != "/kiana":
            continue
        if len(parts) < 2:
            continue
        verb = parts[1].lower()
        if verb in TASKS:
            return verb
    return None


def select_marker_comment(comments: Sequence[dict], marker: str = MARKER) -> dict | None:
    """找带固定 marker 的已有 bot 评论（优先 github-actions[bot]，否则第一条）。"""
    candidates = [
        comment
        for comment in comments
        if isinstance(comment, dict)
        and isinstance(comment.get("body"), str)
        and marker in comment["body"]
        and is_bot_comment(comment)
    ]
    for comment in candidates:
        user = comment.get("user")
        if isinstance(user, dict) and user.get("login") == "github-actions[bot]":
            return comment
    return candidates[0] if candidates else None


_HUNK_RE = re.compile(r"^@@ -(\d+)(?:,(\d+))? \+(\d+)(?:,(\d+))? @@")


def added_lines_by_file(diff_text: str) -> dict[str, set[int]]:
    """从 unified diff 里取出每个文件新增的行号（行内评论只允许落在新增行上）。

    按 hunk 头里的 old/new 行数状态机解析，不用 `+++` 前缀判断内容行，
    否则以 `++` 开头的新增行会被当成文件头。
    """
    result: dict[str, set[int]] = {}
    path: str | None = None
    new_line = 0
    old_left = 0
    new_left = 0
    for raw in diff_text.splitlines():
        if old_left <= 0 and new_left <= 0:
            match = _HUNK_RE.match(raw)
            if match:
                new_line = int(match.group(3))
                old_left = int(match.group(2)) if match.group(2) is not None else 1
                new_left = int(match.group(4)) if match.group(4) is not None else 1
                continue
            if raw.startswith("+++ "):
                target = raw[4:].strip()
                if target == "/dev/null":
                    path = None
                else:
                    path = target[2:] if target.startswith("b/") else target
                    result.setdefault(path, set())
            continue
        if raw.startswith("+"):
            if path is not None:
                result[path].add(new_line)
            new_line += 1
            new_left -= 1
        elif raw.startswith("-"):
            old_left -= 1
        elif raw.startswith(" ") or raw == "":
            new_line += 1
            old_left -= 1
            new_left -= 1
    return result


def validate_inline_findings(findings: Sequence[dict], added: Mapping[str, set[int]]) -> tuple[list[dict], list[dict]]:
    """把 finding 分成可发行内评论的与需要降级进汇总评论的两组。"""
    valid: list[dict] = []
    degraded: list[dict] = []
    for finding in findings:
        if not isinstance(finding, dict):
            degraded.append(finding)
            continue
        path = finding.get("file") or finding.get("path")
        line = finding.get("line")
        ok = (
            isinstance(path, str)
            and isinstance(line, int)
            and not isinstance(line, bool)
            and line in added.get(path, set())
        )
        (valid if ok else degraded).append(finding)
    return valid, degraded


def parse_result_object(output: str) -> dict | None:
    """在可能混有日志的 stdout 里找出最后一条 type=result 的 JSON 对象。"""
    if not isinstance(output, str):
        return None
    for raw in reversed(output.splitlines()):
        line = raw.strip()
        if not line.startswith("{"):
            continue
        try:
            value = json.loads(line)
        except json.JSONDecodeError:
            continue
        if isinstance(value, dict) and value.get("type") == "result":
            return value
    try:
        value = json.loads(output)
    except (json.JSONDecodeError, TypeError):
        return None
    if isinstance(value, dict) and value.get("type") == "result":
        return value
    return None


def is_budget_exhausted(result: object) -> bool:
    if not isinstance(result, dict):
        return False
    return result.get("subtype") == "error_budget" or result.get("stop_reason") in BUDGET_STOP_REASONS


_BUDGET_LABELS = {"cost": "花费", "turn": "轮数", "token": "令牌", "wallClock": "时间"}


def describe_budget_stop(result: dict) -> str:
    """一句话写清上限、已用和没做完什么。"""
    budget = result.get("budget") if isinstance(result.get("budget"), dict) else {}
    kind = str(budget.get("kind") or "")
    label = _BUDGET_LABELS.get(kind, "预算")
    limit = budget.get("limit")
    used = budget.get("used")
    if limit is not None and used is not None:
        return f"到达{label}上限（limit={limit}，used={used}），已停止，剩下的工作没有做。"
    reason = result.get("stop_reason") or "预算"
    return f"到达{label}上限（{reason}），已停止，剩下的工作没有做。"


def total_cost(result: object) -> float:
    if not isinstance(result, dict):
        return 0.0
    value = result.get("total_cost_usd")
    if isinstance(value, (int, float)) and not isinstance(value, bool):
        return float(value)
    return 0.0


def result_text(result: object) -> str:
    if not isinstance(result, dict):
        return ""
    value = result.get("result")
    if isinstance(value, str) and value.strip():
        return value.strip()
    structured = result.get("structured_output")
    if structured is not None:
        return json.dumps(structured, ensure_ascii=False)
    return ""


def outcome_notes(result: object, *, extra: Sequence[str] = (), degraded: int = 0) -> list[str]:
    """“没做什么”的条目：被拒工具、降级的行内评论、预算停止说明。"""
    notes = [note for note in extra if note]
    if isinstance(result, dict):
        denials = result.get("permission_denials")
        if isinstance(denials, list) and denials:
            notes.append(f"{len(denials)} 次工具调用被权限拒绝")
    if degraded:
        notes.append(f"{degraded} 条行内评论不在 diff 新增行内，已并入汇总")
    if is_budget_exhausted(result):
        notes.append(describe_budget_stop(result))
    return notes


def extract_findings(text: object) -> list[dict] | None:
    """从 review 的文本结果里取 findings 列表；不是约定的 JSON 就返回 None。"""
    if not isinstance(text, str):
        return None
    candidates = [text.strip()]
    start = text.find("{")
    end = text.rfind("}")
    if start != -1 and end > start:
        candidates.append(text[start : end + 1])
    for candidate in candidates:
        try:
            value = json.loads(candidate)
        except json.JSONDecodeError:
            continue
        if isinstance(value, dict) and isinstance(value.get("findings"), list):
            return [item for item in value["findings"] if isinstance(item, dict)]
    return None


def render_findings(findings: Sequence[dict]) -> str:
    """把 findings 写成汇总评论里的 Markdown 列表。"""
    if not findings:
        return "没有发现问题。"
    lines = []
    for finding in findings:
        severity = finding.get("severity", "?")
        summary = finding.get("summary", "")
        where = ""
        if finding.get("file"):
            where = f"（`{finding['file']}`"
            if finding.get("line") is not None:
                where += f":{finding['line']}"
            where += "）"
        lines.append(f"- **{severity}** {summary}{where}")
    return "\n".join(lines)


def build_comment_body(
    task: str,
    result: object,
    *,
    text: str | None = None,
    extra: Sequence[str] = (),
    done: Sequence[str] = (),
    degraded: int = 0,
    is_error: bool | None = None,
) -> str:
    """更新同一条评论用的正文：固定 marker、结果、花费、没做。"""
    if is_error is None:
        is_error = isinstance(result, dict) and bool(result.get("is_error"))
    lines = [MARKER, f"### Kiana · {task}", ""]
    if text is None:
        text = result_text(result)
    if text:
        lines += [text, ""]
    if is_budget_exhausted(result):
        lines += ["**已停止：预算耗尽。**", ""]
    elif is_error:
        lines += ["**运行失败。**", ""]
    for item in done:
        lines.append(f"- {item}")
    turns = result.get("num_turns", 0) if isinstance(result, dict) else 0
    lines.append(f"- 花费：${total_cost(result):.4f}（{turns} 轮）")
    notes = outcome_notes(result, extra=extra, degraded=degraded)
    lines.append("- 没做：" + ("；".join(notes) if notes else "无"))
    return "\n".join(lines) + "\n"


def build_step_summary(
    task: str,
    result: object,
    *,
    text: str | None = None,
    extra: Sequence[str] = (),
    done: Sequence[str] = (),
    degraded: int = 0,
    is_error: bool | None = None,
) -> str:
    """$GITHUB_STEP_SUMMARY 的正文：做了什么、花了多少、没做什么。"""
    if is_error is None:
        is_error = isinstance(result, dict) and bool(result.get("is_error"))
    lines = [f"## Kiana GitHub Action · {task}", ""]
    if text is None:
        text = result_text(result)
    if text:
        lines += [text, ""]
    turns = result.get("num_turns", 0) if isinstance(result, dict) else 0
    if is_budget_exhausted(result):
        lines.append(f"- 做了什么：预算耗尽，{task} 没有做完（{turns} 轮）")
    elif is_error:
        lines.append(f"- 做了什么：运行失败，{task} 没有做完（{turns} 轮）")
    else:
        lines.append(f"- 做了什么：Kiana 完成了 {task}（{turns} 轮）")
    for item in done:
        lines.append(f"- {item}")
    lines.append(f"- 花费：${total_cost(result):.4f}")
    notes = outcome_notes(result, extra=extra, degraded=degraded)
    lines.append("- 没做：" + ("；".join(notes) if notes else "无"))
    return "\n".join(lines) + "\n"


def build_skip_summary(task: str, reason: str) -> str:
    return f"## Kiana GitHub Action · {task}\n\n已跳过：{reason}\n"


def build_failure_body(task: str, error: str) -> str:
    return f"{MARKER}\n### Kiana · {task}\n\n**运行失败：** {error}\n"


def redact_secrets(text: str, secrets: Iterable[str]) -> str:
    """把已知密钥从要输出的文字里抹掉。"""
    for secret in sorted({value for value in secrets if value}, key=len, reverse=True):
        text = text.replace(secret, "***")
    return text


def escape_workflow_command(text: str) -> str:
    """GitHub Actions workflow command 的值里 % 和换行要转义，否则会截断命令或注入新命令。"""
    return text.replace("%", "%25").replace("\r", "%0D").replace("\n", "%0A")


def mask_commands(secrets: Iterable[str]) -> list[str]:
    """给日志用的 ::add-mask:: 行。"""
    return [f"::add-mask::{escape_workflow_command(secret)}" for secret in secrets if secret]


def task_flags(task: str) -> list[str]:
    """按任务给出工具白名单、权限模式、沙箱和 deny 规则。"""
    if task in ("review", "diagnose"):
        return [
            "--tools",
            READ_ONLY_TOOLS,
            "--permission-mode",
            "read-only",
            "--sandbox",
            "read-only",
        ]
    if task == "fix":
        return [
            "--tools",
            FIX_TOOLS,
            "--permission-mode",
            "accept-edits",
            "--sandbox",
            "workspace-write",
            "--deny",
            WORKFLOW_DENY,
            "--deny",
            GIT_DENY,
        ]
    raise ValueError(f"未知 task: {task}")


def kiana_command(task: str, budget: Mapping[str, float], prompt: str) -> list[str]:
    """组装一次 `kiana -p` 调用的完整参数（预算 flag 每次都显式传）。"""
    return [
        "kiana",
        "-p",
        "--output-format",
        "json",
        "--no-session",
        "--yes",
        *task_flags(task),
        *budget_flags(budget),
        prompt,
    ]
