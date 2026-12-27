#!/usr/bin/env python3
"""真模型测试的计划、录制脱敏、汇总和发版前渠道通过表。

只使用 Python 标准库，不访问网络，不打印任何密钥值、请求头或响应体原文。

子命令：
  plan               按目录选择最便宜型号，估算花费并检查凭据与预算
  runnable           从计划 JSON 输出可运行渠道的 TSV
  summarize          汇总真模型运行结果、花费和超期样例
  check-fixtures     检查回放样例的 schema、敏感字段和条数
  sanitize           把录制原始目录脱敏后写到新目录
  release-checklist  生成发版前的渠道通过表
"""

from __future__ import annotations

import argparse
from datetime import date, datetime
import json
import math
import os
from pathlib import Path
import re
import sys

# 与 crates/kiana-ai/src/env_api_keys.rs 保持一致；目录或映射变化时由后续 issue 同步。
PROVIDER_ENV = {
    "github-copilot": ("COPILOT_GITHUB_TOKEN",),
    "anthropic": ("ANTHROPIC_API_KEY",),
    "google": ("GEMINI_API_KEY", "GOOGLE_API_KEY"),
    "ant-ling": ("ANT_LING_API_KEY",),
    "qwen-token-plan": ("QWEN_TOKEN_PLAN_API_KEY",),
    "qwen-token-plan-cn": ("QWEN_TOKEN_PLAN_CN_API_KEY",),
    "qwen-token-plan-individual": ("QWEN_TOKEN_PLAN_API_KEY",),
    "openai": ("OPENAI_API_KEY",),
    "azure": ("AZURE_OPENAI_API_KEY",),
    "nvidia": ("NVIDIA_API_KEY",),
    "deepseek": ("DEEPSEEK_API_KEY",),
    "google-vertex": ("GOOGLE_CLOUD_API_KEY",),
    "groq": ("GROQ_API_KEY",),
    "cerebras": ("CEREBRAS_API_KEY",),
    "xai": ("XAI_API_KEY",),
    "typesafe": ("TYPESAFE_API_KEY",),
    "radius": ("RADIUS_API_KEY",),
    "openrouter": ("OPENROUTER_API_KEY",),
    "vercel-ai-gateway": ("AI_GATEWAY_API_KEY",),
    "zai": ("ZAI_API_KEY",),
    "zai-coding-cn": ("ZAI_CODING_CN_API_KEY",),
    "mistral": ("MISTRAL_API_KEY",),
    "minimax": ("MINIMAX_API_KEY",),
    "minimax-cn": ("MINIMAX_CN_API_KEY",),
    "moonshotai": ("MOONSHOT_API_KEY",),
    "moonshotai-cn": ("MOONSHOT_API_KEY",),
    "huggingface": ("HF_TOKEN",),
    "fireworks": ("FIREWORKS_API_KEY",),
    "together": ("TOGETHER_API_KEY",),
    "baseten": ("BASETEN_API_KEY",),
    "kimi-coding": ("KIMI_API_KEY",),
    "meta": ("META_API_KEY",),
    "cloudflare-workers-ai": ("CLOUDFLARE_API_KEY",),
    "cloudflare-ai-gateway": ("CLOUDFLARE_API_KEY",),
    "xiaomi": ("XIAOMI_API_KEY",),
    "xiaomi-token-plan-cn": ("XIAOMI_TOKEN_PLAN_CN_API_KEY",),
    "xiaomi-token-plan-ams": ("XIAOMI_TOKEN_PLAN_AMS_API_KEY",),
    "xiaomi-token-plan-sgp": ("XIAOMI_TOKEN_PLAN_SGP_API_KEY",),
}

AMBIENT_PROVIDERS = {"amazon-bedrock", "google-vertex"}
OAUTH_ONLY_PROVIDERS = {"openai-codex"}
SAFE_ENV_KEYS = {"AZURE_OPENAI_BASE_URL"}

# 发版和脱敏时额外按敏感环境变量检查的名字（不包含普通配置名）。
EXTRA_SENSITIVE_ENV = {
    "ANTHROPIC_AUTH_TOKEN",
    "AWS_ACCESS_KEY_ID",
    "AWS_SECRET_ACCESS_KEY",
    "AWS_SESSION_TOKEN",
    "AWS_BEARER_TOKEN_BEDROCK",
    "CLOUDFLARE_API_KEY",
    "CLOUDFLARE_ACCOUNT_ID",
    "CLOUDFLARE_GATEWAY_ID",
    "AZURE_OPENAI_API_KEY",
    "AZURE_OPENAI_RESOURCE_NAME",
    "GOOGLE_APPLICATION_CREDENTIALS",
    "GOOGLE_CLOUD_API_KEY",
}

# 样例里出现即视为泄露的字段名（小写并去掉 -/_ 后比较）。
SENSITIVE_KEYS = {
    "requestid",
    "xrequestid",
    "xamznrequestid",
    "xmsrequestid",
    "cfray",
    "accountid",
    "organization",
    "organizationid",
    "orgid",
    "userid",
    "email",
    "apikey",
    "authorization",
    "cookie",
    "setcookie",
    "sessionid",
    "traceid",
    "clientid",
    "xapikey",
    "token",
    "secret",
    "password",
    "credential",
    "credentials",
    "accesstoken",
    "refreshtoken",
    "idtoken",
}

SENSITIVE_KEY_WORDS = (
    "apikey",
    "token",
    "secret",
    "auth",
    "password",
    "credential",
    "cookie",
    "session",
    "email",
    "requestid",
    "organization",
    "userid",
    "accountid",
    "cfray",
    "traceid",
    "clientid",
)

SECRET_PATTERNS = (
    ("私钥块", re.compile(r"-----BEGIN [A-Z ]*PRIVATE KEY-----.*?(?:-----END [A-Z ]*PRIVATE KEY-----|$)", re.S)),
    ("Bearer", re.compile(r"Bearer\s+[A-Za-z0-9._~+/=-]{8,}")),
    ("sk 密钥", re.compile(r"\bsk-[A-Za-z0-9_-]{8,}")),
    ("GitHub 令牌", re.compile(r"\b(?:gh[pousr]_[A-Za-z0-9]{20,}|github_pat_[A-Za-z0-9_]{20,})")),
    ("AWS 密钥", re.compile(r"\bAKIA[0-9A-Z]{16}\b")),
    ("Google 密钥", re.compile(r"\bAIza[0-9A-Za-z_-]{20,}")),
    ("邮箱", re.compile(r"[A-Za-z0-9._%+-]+@[A-Za-z0-9.-]+\.[A-Za-z]{2,}")),
    ("URL 查询参数", re.compile(r"([?&](?:api_key|key|token|access_token)=)(?!\[已脱敏\])[^&\s\"'<>]+")),
)

FIXTURE_FIELDS = ("case", "provider", "model", "api", "recorded_at", "source")
ALLOWED_SOURCES = {"live", "offline-fixture"}
OVERFLOW_CALL = re.compile(r'(?<!local_)model\(\s*"([^"]+)"\s*,\s*"([^"]+)"')


def _sensitive_env_names() -> set[str]:
    names = set(EXTRA_SENSITIVE_ENV)
    for values in PROVIDER_ENV.values():
        names.update(values)
    return names


SENSITIVE_ENV_NAMES = _sensitive_env_names()


def _is_sensitive_key(key: str) -> bool:
    normalized = re.sub(r"[-_]", "", key).lower()
    if normalized in SENSITIVE_KEYS:
        return True
    return any(word in normalized for word in SENSITIVE_KEY_WORDS)


def _is_sensitive_env_key(key: str) -> bool:
    if _is_sensitive_key(key):
        return True
    normalized = re.sub(r"[-_]", "", key).lower()
    return any(word in normalized for word in ("apikey", "token", "secret", "auth", "password", "credential"))


def _env_set(env: dict[str, str], name: str) -> bool:
    value = env.get(name)
    return isinstance(value, str) and value.strip() != ""


def _parse_date(value: str | None, label: str = "--today") -> date:
    if value is None:
        return date.today()
    try:
        return date.fromisoformat(value)
    except (TypeError, ValueError) as exc:
        raise ValueError(f"{label} 不是有效日期（需要 YYYY-MM-DD）：{value}") from exc


def _cost_pair(model: dict) -> tuple[float, float]:
    cost = model.get("cost") if isinstance(model, dict) else None
    if not isinstance(cost, dict):
        return 0.0, 0.0

    def number(key: str) -> float:
        value = cost.get(key, 0)
        if isinstance(value, bool) or not isinstance(value, (int, float)):
            return 0.0
        return float(value)

    return number("input"), number("output")


def load_catalog(data_dir: Path | str) -> dict[str, list[dict]]:
    """读取目录数据，返回 provider -> chat 模型列表。"""
    root = Path(data_dir)
    if not root.is_dir():
        raise ValueError(f"目录不存在：{root}")
    catalog: dict[str, list[dict]] = {}
    for path in sorted(root.glob("*.json")):
        if path.name.startswith(".") or path.name.endswith(".manifest.json"):
            continue
        try:
            data = json.loads(path.read_text(encoding="utf-8"))
        except (OSError, json.JSONDecodeError) as exc:
            raise ValueError(f"目录文件解析失败：{path.name}") from exc
        models: list[dict] = []
        if isinstance(data, dict):
            for api_name, entries in data.items():
                if not isinstance(entries, dict):
                    continue
                for key, model in entries.items():
                    if not isinstance(model, dict):
                        continue
                    if not (str(key).startswith("chat:") or model.get("type") == "chat"):
                        continue
                    model_id = model.get("id")
                    if not isinstance(model_id, str) or not model_id:
                        model_id = str(key)[5:] if str(key).startswith("chat:") else str(key)
                    entry = dict(model)
                    entry["id"] = model_id
                    entry.setdefault("api", api_name)
                    models.append(entry)
        catalog[path.stem] = models
    return catalog


def cheapest_model(models: list[dict]) -> dict | None:
    """正价模型里按 (input, output, id) 取最小；全为 0 时在全部模型里按同键取最小。"""
    if not models:
        return None

    def key(model: dict) -> tuple[float, float, str]:
        input_price, output_price = _cost_pair(model)
        return input_price, output_price, str(model.get("id", ""))

    priced = [m for m in models if any(price > 0 for price in _cost_pair(m))]
    pool = priced or models
    return min(pool, key=key)


def _credential_status(provider: str, env: dict[str, str]) -> tuple[bool, bool, str, str]:
    """返回 (key_present, ambient, key_note, special_status)。"""
    if provider in OAUTH_ONLY_PROVIDERS:
        return False, False, "需要 OAuth auth.json，环境变量里没有映射", "没测（需要 OAuth auth.json）"
    if provider == "amazon-bedrock":
        if _env_set(env, "AWS_PROFILE") or (
            _env_set(env, "AWS_ACCESS_KEY_ID") and _env_set(env, "AWS_SECRET_ACCESS_KEY")
        ) or _env_set(env, "AWS_BEARER_TOKEN_BEDROCK"):
            return True, True, "使用 AWS 环境凭据（ambient）", ""
        return (
            False,
            True,
            "缺少 AWS_PROFILE、AWS_ACCESS_KEY_ID+AWS_SECRET_ACCESS_KEY 或 AWS_BEARER_TOKEN_BEDROCK",
            "",
        )
    if provider == "google-vertex":
        if _env_set(env, "GOOGLE_CLOUD_API_KEY"):
            return True, False, "已配置 GOOGLE_CLOUD_API_KEY", ""
        if _env_set(env, "GOOGLE_APPLICATION_CREDENTIALS"):
            return True, True, "使用 ADC（GOOGLE_APPLICATION_CREDENTIALS），可能还需要 GOOGLE_CLOUD_PROJECT 和 GOOGLE_CLOUD_LOCATION", ""
        return False, True, "缺少 GOOGLE_CLOUD_API_KEY 或 GOOGLE_APPLICATION_CREDENTIALS", ""
    if provider == "azure":
        if not _env_set(env, "AZURE_OPENAI_API_KEY"):
            return False, False, "缺少 AZURE_OPENAI_API_KEY", ""
        if not (_env_set(env, "AZURE_OPENAI_BASE_URL") or _env_set(env, "AZURE_OPENAI_RESOURCE_NAME")):
            return False, False, "缺少 AZURE_OPENAI_BASE_URL 或 AZURE_OPENAI_RESOURCE_NAME", ""
        return True, False, "已配置 AZURE_OPENAI_API_KEY 和 Azure 地址", ""
    if provider in ("cloudflare-workers-ai", "cloudflare-ai-gateway"):
        if not _env_set(env, "CLOUDFLARE_API_KEY"):
            return False, False, "缺少 CLOUDFLARE_API_KEY", ""
        if not _env_set(env, "CLOUDFLARE_ACCOUNT_ID"):
            return False, False, "缺少 CLOUDFLARE_ACCOUNT_ID", ""
        if provider == "cloudflare-ai-gateway" and not _env_set(env, "CLOUDFLARE_GATEWAY_ID"):
            return False, False, "缺少 CLOUDFLARE_GATEWAY_ID", ""
        return True, False, "已配置 CLOUDFLARE_API_KEY 和 Cloudflare 配置", ""
    candidates = PROVIDER_ENV.get(provider)
    if candidates is None:
        return False, False, "没有已知的环境变量映射", ""
    for name in candidates:
        if _env_set(env, name):
            return True, False, f"已配置 {name}", ""
    if len(candidates) == 1:
        return False, False, f"缺少 {candidates[0]}", ""
    return False, False, "缺少 " + " 或 ".join(candidates), ""


def _parse_overflow_calls(source_path: Path | None) -> tuple[list[tuple[str, str]] | None, str]:
    if source_path is None:
        return None, "未找到 context_overflow 用例文件"
    try:
        text = Path(source_path).read_text(encoding="utf-8")
    except OSError:
        return None, f"读取不到 context_overflow 用例文件：{source_path}"
    calls = OVERFLOW_CALL.findall(text)
    if not calls:
        return None, f"没有从 {source_path} 解析到 model(\"provider\", \"id\") 调用"
    return calls, ""


def _overflow_estimate(
    provider: str,
    selected: dict | None,
    catalog: dict[str, list[dict]],
    calls: list[tuple[str, str]] | None,
    parse_note: str,
) -> tuple[float, list[str]]:
    notes: list[str] = []
    if selected is None:
        return 0.0, notes
    input_price, output_price = _cost_pair(selected)
    if calls is None:
        calls_for_provider: list[tuple[str, str]] = []
        fallback_note = parse_note
    else:
        calls_for_provider = [pair for pair in calls if pair[0] == provider]
        fallback_note = f"context_overflow 里没有 {provider} 的用例"
    if not calls_for_provider:
        count = 35
        context_window = selected.get("contextWindow")
        window = float(context_window) if isinstance(context_window, (int, float)) and not isinstance(context_window, bool) else 0.0
        estimate = count * ((window + 10_000.0) * input_price + 50.0 * output_price) / 1_000_000.0
        notes.append(f"{fallback_note}，按选中型号 {count} 条估算")
        return estimate, notes
    by_id = {str(m.get("id")): m for m in catalog.get(provider, [])}
    total = 0.0
    known = 0
    for _, model_id in calls_for_provider:
        model = by_id.get(model_id)
        if model is None:
            notes.append(f"context_overflow 里有目录中不存在的模型 {model_id}，已跳过")
            continue
        window_value = model.get("contextWindow")
        if isinstance(window_value, bool) or not isinstance(window_value, (int, float)):
            notes.append(f"context_overflow 模型 {model_id} 缺少 contextWindow，已跳过")
            continue
        known += 1
        in_price, out_price = _cost_pair(model)
        total += ((float(window_value) + 10_000.0) * in_price + 50.0 * out_price) / 1_000_000.0
    if known == 0:
        count = 35
        window = float(selected.get("contextWindow") or 0)
        total = count * ((window + 10_000.0) * input_price + 50.0 * output_price) / 1_000_000.0
        notes.append(f"context_overflow 的 {provider} 用例没有可用目录模型，按选中型号 {count} 条估算")
    return total, notes


def build_plan(
    provider: str = "anthropic",
    model: str = "",
    max_usd: float = 5.0,
    include_context_overflow: bool = False,
    requests: int = 2,
    data_dir: Path | str = "crates/kiana-ai/data",
    env: dict[str, str] | None = None,
    today: date | str | None = None,
    overflow_file: Path | str | None = "crates/kiana-ai/tests/context_overflow.rs",
) -> dict:
    """生成计划。预算超限时仍返回计划，由调用方检查 total_estimated_usd。"""
    if isinstance(max_usd, bool) or not isinstance(max_usd, (int, float)):
        raise ValueError("--max-usd 必须是数字")
    if not math.isfinite(float(max_usd)) or float(max_usd) < 0:
        raise ValueError("--max-usd 必须是非负有限数字")
    if isinstance(requests, bool) or not isinstance(requests, int) or requests < 0:
        raise ValueError("--requests 必须是非负整数")
    if provider == "all" and model:
        raise ValueError("provider=all 时不能同时指定 --model")
    env_map = dict(os.environ if env is None else env)
    catalog = load_catalog(data_dir)
    if provider == "all":
        selected_providers = sorted(catalog)
    else:
        if provider not in catalog:
            raise ValueError(f"未知 provider：{provider}")
        selected_providers = [provider]
    plan_date = _parse_date(today.isoformat() if isinstance(today, date) else today)
    calls: list[tuple[str, str]] | None = None
    parse_note = ""
    if include_context_overflow:
        source = Path(overflow_file) if overflow_file is not None else None
        calls, parse_note = _parse_overflow_calls(source)

    rows: list[dict] = []
    total_estimated = 0.0
    for name in selected_providers:
        models = catalog.get(name, [])
        if not models:
            rows.append(
                {
                    "provider": name,
                    "model": "",
                    "api": "",
                    "key_present": False,
                    "key_note": "目录里没有 chat 模型",
                    "runnable": False,
                    "status": "没测（没有 chat 模型）",
                    "estimated_usd": 0.0,
                    "requests": 0,
                    "overflow_estimated_usd": 0.0,
                    "notes": ["目录里没有 chat 模型"],
                }
            )
            continue
        chosen: dict | None
        if model:
            chosen = next((m for m in models if str(m.get("id")) == model), None)
            if chosen is None:
                raise ValueError(f"目录里没有模型 {name}/{model}")
        else:
            chosen = cheapest_model(models)
        assert chosen is not None
        input_price, output_price = _cost_pair(chosen)
        base_estimate = requests * (300.0 * input_price + 200.0 * output_price) / 1_000_000.0
        overflow_estimate = 0.0
        notes: list[str] = []
        if include_context_overflow:
            overflow_estimate, overflow_notes = _overflow_estimate(
                name, chosen, catalog, calls, parse_note
            )
            notes.extend(overflow_notes)
        key_present, _ambient, key_note, special_status = _credential_status(name, env_map)
        runnable = bool(key_present)
        if special_status:
            status = special_status
            runnable = False
        elif key_present:
            status = "可运行"
        else:
            status = "没测（缺密钥）"
        estimated = base_estimate + overflow_estimate
        if runnable:
            total_estimated += estimated
        rows.append(
            {
                "provider": name,
                "model": str(chosen.get("id", "")),
                "api": str(chosen.get("api", "")),
                "key_present": bool(key_present),
                "key_note": key_note,
                "runnable": runnable,
                "status": status,
                "estimated_usd": round(estimated, 8),
                "requests": requests,
                "overflow_estimated_usd": round(overflow_estimate, 8),
                "notes": notes,
            }
        )
    return {
        "max_usd": float(max_usd),
        "include_context_overflow": bool(include_context_overflow),
        "total_estimated_usd": round(total_estimated, 8),
        "providers": rows,
    }


def format_plan(plan: dict) -> str:
    lines = [
        "| 渠道 | 型号 | 预计 USD | 凭据/状态 |",
        "| --- | --- | --- | --- |",
    ]
    for row in plan.get("providers", []):
        credential = row.get("status", "")
        note = row.get("key_note", "")
        if note:
            credential = f"{credential}；{note}"
        lines.append(
            f"| {row.get('provider', '')} | {row.get('model', '') or '—'} | "
            f"{float(row.get('estimated_usd', 0.0)):.4f} | {credential} |"
        )
    lines.append("")
    lines.append(
        f"总预计 USD：{float(plan.get('total_estimated_usd', 0.0)):.4f}"
        f"（上限 {float(plan.get('max_usd', 0.0)):.2f}）"
    )
    return "\n".join(lines)


def runnable_lines(plan: dict) -> list[str]:
    if float(plan.get("total_estimated_usd", 0.0) or 0.0) > float(plan.get("max_usd", 0.0) or 0.0):
        return []
    lines = []
    for row in plan.get("providers", []):
        if row.get("runnable") is True and row.get("model"):
            lines.append(f"{row.get('provider', '')}\t{row.get('model', '')}")
    return lines


def _fixture_records(root: Path | str) -> list[dict]:
    """读取样例目录，返回带 `_path` 的记录；无效文件跳过，供提醒和清单使用。"""
    base = Path(root)
    records: list[dict] = []
    if not base.is_dir():
        return records
    for path in sorted(base.rglob("*.json")):
        if not path.is_file():
            continue
        try:
            data = json.loads(path.read_text(encoding="utf-8"))
        except (OSError, json.JSONDecodeError):
            continue
        items = data if isinstance(data, list) else [data]
        for item in items:
            if isinstance(item, dict):
                record = dict(item)
                record["_path"] = str(path)
                records.append(record)
    return records


def _load_results(results_dir: Path | str | None) -> dict[str, list[dict]]:
    grouped: dict[str, list[dict]] = {}
    if not results_dir:
        return grouped
    root = Path(results_dir)
    if not root.is_dir():
        return grouped
    for path in sorted(root.glob("*.json")):
        if not path.is_file():
            continue
        try:
            data = json.loads(path.read_text(encoding="utf-8"))
        except (OSError, json.JSONDecodeError):
            continue
        if not isinstance(data, dict):
            continue
        provider = data.get("provider")
        if not (isinstance(provider, str) and provider):
            provider = path.stem
        if isinstance(provider, str) and provider:
            grouped.setdefault(provider, []).append(data)
    return grouped


def _load_exit_codes(path: Path | str | None) -> dict[str, list[int]]:
    codes: dict[str, list[int]] = {}
    if not path:
        return codes
    file = Path(path)
    if not file.is_file():
        return codes
    for line in file.read_text(encoding="utf-8").splitlines():
        line = line.strip()
        if not line:
            continue
        parts = line.split("\t")
        if len(parts) < 2:
            continue
        provider = parts[0].strip()
        try:
            code = int(parts[1].strip())
        except ValueError:
            code = 1
        if provider:
            codes.setdefault(provider, []).append(code)
    return codes


def _stale_fixtures(records: list[dict], today: date) -> list[str]:
    stale: list[str] = []
    for record in records:
        recorded = record.get("recorded_at")
        if not isinstance(recorded, str):
            continue
        try:
            day = date.fromisoformat(recorded)
        except ValueError:
            continue
        days = (today - day).days
        if days > 90:
            stale.append(
                f"- {record.get('provider', '')}/{record.get('model', '')} "
                f"{record.get('case', '')} 录制于 {recorded}：需要重录（已 {days} 天）"
            )
    return stale


def summarize(
    plan: dict,
    results_dir: Path | str | None = None,
    exit_codes_path: Path | str | None = None,
    fixtures_dir: Path | str | None = None,
    today: date | str | None = None,
) -> dict:
    """汇总运行结果，返回状态行、Markdown 文本和失败标志。"""
    summary_date = _parse_date(today.isoformat() if isinstance(today, date) else today)
    grouped = _load_results(results_dir)
    codes = _load_exit_codes(exit_codes_path)
    rows: list[dict] = []
    for entry in plan.get("providers", []):
        provider = str(entry.get("provider", ""))
        results = grouped.get(provider, [])
        passed = sum(int(r.get("passed", 0) or 0) for r in results)
        failed = sum(int(r.get("failed", 0) or 0) for r in results)
        cost = sum(float(r.get("cost_usd", 0.0) or 0.0) for r in results)
        provider_codes = codes.get(provider, [])
        exit_failed = any(code != 0 for code in provider_codes)
        model = str(entry.get("model", ""))
        plan_status = str(entry.get("status", ""))
        no_chat = not model or plan_status == "没测（没有 chat 模型）"
        if failed > 0 or exit_failed:
            status = "失败"
        elif passed > 0:
            status = "通过"
        elif no_chat:
            status = "没测（没有 chat 模型）"
        elif entry.get("key_present") is False:
            status = "没测（缺密钥）"
        else:
            status = "没测（未运行）"
        note = status
        if status == "没测（缺密钥）" and entry.get("key_note"):
            note = f"{status}；{entry['key_note']}"
        rows.append(
            {
                "provider": provider,
                "model": model,
                "passed": passed,
                "failed": failed,
                "cost_usd": cost,
                "estimated_usd": float(entry.get("estimated_usd", 0.0) or 0.0),
                "status": status,
                "note": note,
            }
        )
    extra_failures: list[str] = []
    plan_providers = {str(entry.get("provider", "")) for entry in plan.get("providers", [])}
    for provider, provider_codes in sorted(codes.items()):
        if provider in plan_providers:
            continue
        if any(code != 0 for code in provider_codes):
            extra_failures.append(f"{provider} 退出码 {provider_codes[-1]}")
    lines = [
        "| 渠道 | 型号 | 通过数 | 失败数 | 花费 USD | 预计 USD | 状态/备注 |",
        "| --- | --- | --- | --- | --- | --- | --- |",
    ]
    for row in rows:
        lines.append(
            f"| {row['provider']} | {row['model'] or '—'} | {row['passed']} | {row['failed']} | "
            f"{row['cost_usd']:.4f} | {row['estimated_usd']:.4f} | {row['note']} |"
        )
    for extra in extra_failures:
        lines.append("")
        lines.append(f"额外失败：{extra}")
    stale: list[str] = []
    if fixtures_dir is not None:
        stale = _stale_fixtures(_fixture_records(fixtures_dir), summary_date)
        if stale:
            lines.append("")
            lines.append("超过 90 天需要重录的样例：")
            lines.extend(stale)
    markdown = "\n".join(lines)
    any_failed = any(row["status"] == "失败" for row in rows) or bool(extra_failures)
    any_passed = any(row["status"] == "通过" for row in rows)
    return {
        "rows": rows,
        "extra_failures": extra_failures,
        "stale": stale,
        "markdown": markdown,
        "any_failed": any_failed,
        "any_passed": any_passed,
    }


def _collect_strings(value, path: str, output: list[tuple[str, str]]) -> None:
    if isinstance(value, dict):
        for key, item in value.items():
            child = f"{path}.{key}" if path else str(key)
            if isinstance(item, str):
                output.append((child, item))
            else:
                _collect_strings(item, child, output)
    elif isinstance(value, list):
        for index, item in enumerate(value):
            child = f"{path}[{index}]"
            if isinstance(item, str):
                output.append((child, item))
            else:
                _collect_strings(item, child, output)
    elif isinstance(value, str):
        output.append((path or "$", value))


def _scan_sensitive_keys(value, path: str, rel: str, errors: list[str]) -> None:
    if isinstance(value, dict):
        for key, item in value.items():
            child = f"{path}.{key}" if path else str(key)
            if _is_sensitive_key(str(key)):
                errors.append(f"{rel}: 敏感字段 {child}（规则 {re.sub(r'[-_]', '', str(key)).lower()}）")
            _scan_sensitive_keys(item, child, rel, errors)
    elif isinstance(value, list):
        for index, item in enumerate(value):
            _scan_sensitive_keys(item, f"{path}[{index}]", rel, errors)


def _validate_fixture(item, rel: str, errors: list[str], warnings: list[str], today: date) -> None:
    if not isinstance(item, dict):
        errors.append(f"{rel}: 样例必须是 JSON 对象")
        return
    version = item.get("schema_version")
    if isinstance(version, bool) or version != 1:
        errors.append(f"{rel}: schema_version 必须为 1")
    for field in FIXTURE_FIELDS:
        value = item.get(field)
        if not isinstance(value, str) or not value.strip():
            errors.append(f"{rel}: 缺少非空字段 {field}")
    source = item.get("source")
    if isinstance(source, str) and source and source not in ALLOWED_SOURCES:
        errors.append(f"{rel}: source 只能是 live 或 offline-fixture")
    recorded = item.get("recorded_at")
    if isinstance(recorded, str) and recorded.strip():
        try:
            day = date.fromisoformat(recorded)
        except ValueError:
            errors.append(f"{rel}: recorded_at 不是有效日期")
        else:
            days = (today - day).days
            if days > 90:
                warnings.append(f"{rel}: 需要重录（已 {days} 天）")
            elif days < 0:
                warnings.append(f"{rel}: recorded_at 晚于今天（未来日期）")
    response = item.get("response")
    if not isinstance(response, dict):
        errors.append(f"{rel}: response 必须是对象")
    else:
        status = response.get("status")
        if isinstance(status, bool) or not isinstance(status, int):
            errors.append(f"{rel}: response.status 必须是整数")
        headers = response.get("headers")
        if not isinstance(headers, dict):
            errors.append(f"{rel}: response.headers 必须是对象")
        else:
            for name, value in headers.items():
                if not isinstance(name, str) or name.lower() != "content-type":
                    errors.append(f"{rel}: response.headers 只允许 content-type")
                if not isinstance(value, str):
                    errors.append(f"{rel}: response.headers 的值必须是字符串")
        if not isinstance(response.get("body"), str):
            errors.append(f"{rel}: response.body 必须是字符串")
    expect = item.get("expect")
    if not isinstance(expect, dict):
        errors.append(f"{rel}: expect 必须是对象")
    env = item.get("env")
    if env is not None:
        if not isinstance(env, dict):
            errors.append(f"{rel}: env 必须是对象")
        else:
            for key, value in env.items():
                if not isinstance(key, str) or not isinstance(value, str):
                    errors.append(f"{rel}: env 的键和值必须是字符串")
                    continue
                if _is_sensitive_env_key(key):
                    errors.append(f"{rel}: env 含不允许的键 {key}")
    _scan_sensitive_keys(item, "", rel, errors)
    strings: list[tuple[str, str]] = []
    _collect_strings(item, "", strings)
    for path, text in strings:
        for rule_name, pattern in SECRET_PATTERNS:
            if pattern.search(text):
                errors.append(f"{rel}: 字符串值命中规则“{rule_name}”（{path}）")


def check_fixtures(
    root: Path | str = "crates/kiana-ai/tests/fixtures/live-recordings",
    min_cases: int = 0,
    today: date | str | None = None,
    env: dict[str, str] | None = None,
) -> dict:
    """检查样例目录。返回 {ok, errors, warnings, count, files}。"""
    check_date = _parse_date(today.isoformat() if isinstance(today, date) else today)
    env_map = dict(os.environ if env is None else env)
    base = Path(root)
    errors: list[str] = []
    warnings: list[str] = []
    count = 0
    files = 0
    if not base.is_dir():
        errors.append(f"目录不存在：{base}")
        return {"ok": False, "errors": errors, "warnings": warnings, "count": 0, "files": 0}
    secret_env = []
    for name in sorted(SENSITIVE_ENV_NAMES):
        value = env_map.get(name)
        if isinstance(value, str) and len(value) >= 8:
            secret_env.append((name, value))
    for path in sorted(base.rglob("*.json")):
        if not path.is_file():
            continue
        files += 1
        rel = str(path.relative_to(base))
        try:
            data = json.loads(path.read_text(encoding="utf-8"))
        except (OSError, json.JSONDecodeError) as exc:
            errors.append(f"{rel}: JSON 解析失败（{type(exc).__name__}）")
            continue
        items = data if isinstance(data, list) else [data]
        for item in items:
            count += 1
            item_errors: list[str] = []
            item_warnings: list[str] = []
            _validate_fixture(item, rel, item_errors, item_warnings, check_date)
            errors.extend(item_errors)
            warnings.extend(item_warnings)
            strings: list[tuple[str, str]] = []
            _collect_strings(item, "", strings)
            for name, value in secret_env:
                if any(value in text for _, text in strings):
                    errors.append(f"{rel}: 包含环境变量 {name} 的值")
    if count < min_cases:
        errors.append(f"样例数 {count} 少于要求 {min_cases}")
    return {
        "ok": not errors,
        "errors": errors,
        "warnings": warnings,
        "count": count,
        "files": files,
    }


def _sanitize_string(text: str, counters: dict[str, int]) -> str:
    result = text
    for rule_name, pattern in SECRET_PATTERNS:
        if rule_name == "URL 查询参数":
            result, hits = pattern.subn(r"\1[已脱敏]", result)
        elif rule_name == "Bearer":
            result, hits = pattern.subn("Bearer [已脱敏]", result)
        else:
            result, hits = pattern.subn("[已脱敏]", result)
        if hits:
            counters[rule_name] = counters.get(rule_name, 0) + hits
    return result


def _sanitize_value(value, counters: dict[str, int], key_name: str | None = None):
    if isinstance(value, dict):
        result: dict = {}
        if key_name == "headers":
            for header, header_value in value.items():
                if str(header).lower() == "content-type" and isinstance(header_value, str):
                    result["content-type"] = _sanitize_string(header_value, counters)
                else:
                    counters["响应头"] = counters.get("响应头", 0) + 1
            return result
        if key_name == "env":
            for env_key, env_value in value.items():
                if not _is_sensitive_env_key(str(env_key)):
                    if isinstance(env_value, str):
                        result[env_key] = _sanitize_string(env_value, counters)
                    else:
                        result[env_key] = _sanitize_value(env_value, counters)
                else:
                    counters["env 过滤"] = counters.get("env 过滤", 0) + 1
            return result
        for key, item in value.items():
            if _is_sensitive_key(str(key)):
                counters["敏感字段"] = counters.get("敏感字段", 0) + 1
                continue
            result[key] = _sanitize_value(item, counters, str(key))
        return result
    if isinstance(value, list):
        return [_sanitize_value(item, counters) for item in value]
    if isinstance(value, str):
        return _sanitize_string(value, counters)
    return value


def sanitize_dir(
    input_dir: Path | str,
    output_dir: Path | str,
    results_dir: Path | str | None = None,
) -> dict:
    """把原始录制目录脱敏后写到输出目录；原始目录只读不改。"""
    del results_dir  # 结果 JSON 不含响应内容，当前不复制，保留参数供工作流调用。
    source = Path(input_dir)
    target = Path(output_dir)
    target.mkdir(parents=True, exist_ok=True)
    counters: dict[str, int] = {}
    files = 0
    if source.is_dir():
        for path in sorted(source.rglob("*.json")):
            if not path.is_file():
                continue
            rel = path.relative_to(source)
            try:
                data = json.loads(path.read_text(encoding="utf-8"))
            except (OSError, json.JSONDecodeError) as exc:
                raise ValueError(f"原始录制解析失败：{rel}") from exc
            sanitized = _sanitize_value(data, counters)
            destination = target / rel
            destination.parent.mkdir(parents=True, exist_ok=True)
            destination.write_text(
                json.dumps(sanitized, ensure_ascii=False, indent=2) + "\n",
                encoding="utf-8",
            )
            files += 1
    return {"files": files, "counters": counters}


def format_sanitize(stats: dict) -> str:
    counters = stats.get("counters", {})
    lines = [f"处理文件：{stats.get('files', 0)}"]
    if counters:
        detail = "，".join(f"{name} {counters[name]} 处" for name in sorted(counters))
        lines.append(f"脱敏命中：{detail}")
    else:
        lines.append("脱敏命中：无")
    return "\n".join(lines)


def _result_date(result: dict) -> date | None:
    for key in ("finished_at", "started_at"):
        value = result.get(key)
        if not isinstance(value, str) or not value.strip():
            continue
        text = value.strip()
        if text.endswith("Z"):
            text = text[:-1] + "+00:00"
        try:
            return datetime.fromisoformat(text).date()
        except ValueError:
            try:
                return date.fromisoformat(text[:10])
            except ValueError:
                continue
    return None


def release_checklist(
    fixtures_dir: Path | str = "crates/kiana-ai/tests/fixtures/live-recordings",
    data_dir: Path | str = "crates/kiana-ai/data",
    results_dir: Path | str | None = None,
    today: date | str | None = None,
) -> dict:
    """生成发版前每个渠道最后一次通过日期的表。"""
    check_date = _parse_date(today.isoformat() if isinstance(today, date) else today)
    catalog = load_catalog(data_dir)
    records = _fixture_records(fixtures_dir)
    grouped = _load_results(results_dir)
    rows: list[dict] = []
    for provider in sorted(catalog):
        models = catalog.get(provider, [])
        cheapest = cheapest_model(models)
        cheapest_id = str(cheapest.get("id", "")) if cheapest else ""
        if not models:
            rows.append(
                {
                    "provider": provider,
                    "last_pass": "",
                    "model": "—",
                    "cost_usd": 0.0,
                    "status": "没测（没有 chat 模型）",
                    "note": "目录里没有 chat 模型",
                }
            )
            continue
        provider_records = [r for r in records if r.get("provider") == provider]
        offline_count = sum(1 for r in provider_records if r.get("source") == "offline-fixture")
        passes: list[tuple[date, str]] = []
        for record in provider_records:
            if record.get("source") != "live":
                continue
            expect = record.get("expect")
            if not isinstance(expect, dict):
                continue
            if expect.get("stop_reason") not in ("stop", "toolUse"):
                continue
            recorded = record.get("recorded_at")
            if not isinstance(recorded, str):
                continue
            try:
                day = date.fromisoformat(recorded)
            except ValueError:
                continue
            model_id = str(record.get("model", ""))
            passes.append((day, model_id))
        results = grouped.get(provider, [])
        cost = sum(float(r.get("cost_usd", 0.0) or 0.0) for r in results)
        for result in results:
            try:
                passed = int(result.get("passed", 0) or 0)
            except (TypeError, ValueError):
                passed = 0
            if passed <= 0:
                continue
            day = _result_date(result)
            if day is None:
                continue
            model_id = str(result.get("model", "")) or cheapest_id
            passes.append((day, model_id))
        if not passes:
            note_parts = []
            if offline_count:
                note_parts.append(f"仅有离线样例 {offline_count} 条")
            rows.append(
                {
                    "provider": provider,
                    "last_pass": "",
                    "model": cheapest_id or "—",
                    "cost_usd": cost,
                    "status": "没测",
                    "note": "；".join(note_parts),
                }
            )
            continue
        passes.sort(key=lambda pair: (pair[0], pair[1]))
        last_day, last_model = passes[-1]
        days = (check_date - last_day).days
        if days > 90:
            status = f"需要重录（最后通过 {last_day.isoformat()}，已 {days} 天）"
            note = ""
        else:
            status = f"通过（{last_day.isoformat()}）"
            note = "日期晚于今天" if days < 0 else ""
        rows.append(
            {
                "provider": provider,
                "last_pass": last_day.isoformat(),
                "model": last_model or cheapest_id or "—",
                "cost_usd": cost,
                "status": status,
                "note": note,
            }
        )
    lines = [
        "| 渠道 | 最后通过日期 | 模型 | 花费 USD | 状态/备注 |",
        "| --- | --- | --- | --- | --- |",
    ]
    for row in rows:
        note = row["status"]
        if row.get("note"):
            note = f"{note}；{row['note']}"
        lines.append(
            f"| {row['provider']} | {row['last_pass'] or '—'} | {row['model'] or '—'} | "
            f"{row['cost_usd']:.4f} | {note} |"
        )
    return {"rows": rows, "markdown": "\n".join(lines)}


def _write_text(path: Path | str, text: str) -> None:
    target = Path(path)
    target.parent.mkdir(parents=True, exist_ok=True)
    target.write_text(text.rstrip("\n") + "\n", encoding="utf-8")


def _write_json(path: Path | str, data: dict) -> None:
    target = Path(path)
    target.parent.mkdir(parents=True, exist_ok=True)
    target.write_text(json.dumps(data, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")


def _parse_max_usd(text: str) -> float:
    try:
        value = float(text)
    except (TypeError, ValueError) as exc:
        raise ValueError(f"--max-usd 必须是数字：{text}") from exc
    if not math.isfinite(value) or value < 0:
        raise ValueError("--max-usd 必须是非负有限数字")
    return value


def _cmd_plan(args: argparse.Namespace) -> int:
    try:
        max_usd = _parse_max_usd(args.max_usd)
        plan = build_plan(
            provider=args.provider,
            model=args.model,
            max_usd=max_usd,
            include_context_overflow=args.include_context_overflow,
            requests=args.requests,
            data_dir=args.data_dir,
            today=args.today,
            overflow_file=args.context_overflow_file,
        )
    except ValueError as exc:
        print(f"错误：{exc}", file=sys.stderr)
        return 2
    _write_json(args.out, plan)
    print(format_plan(plan))
    if float(plan["total_estimated_usd"]) > float(plan["max_usd"]):
        print(
            f"错误：预计花费 {plan['total_estimated_usd']:.4f} 美元超过上限 "
            f"{plan['max_usd']:.2f} 美元，已停止，不运行真模型。",
            file=sys.stderr,
        )
        return 1
    return 0


def _cmd_runnable(args: argparse.Namespace) -> int:
    try:
        plan = json.loads(Path(args.plan).read_text(encoding="utf-8"))
    except (OSError, json.JSONDecodeError) as exc:
        print(f"错误：读取计划失败（{type(exc).__name__}）", file=sys.stderr)
        return 2
    for line in runnable_lines(plan):
        print(line)
    return 0


def _cmd_summarize(args: argparse.Namespace) -> int:
    try:
        plan = json.loads(Path(args.plan).read_text(encoding="utf-8"))
        result = summarize(
            plan,
            results_dir=args.results,
            exit_codes_path=args.exit_codes,
            fixtures_dir=args.fixtures,
            today=args.today,
        )
    except (OSError, json.JSONDecodeError, ValueError) as exc:
        print(f"错误：汇总失败（{exc}）", file=sys.stderr)
        return 2
    if args.out:
        _write_text(args.out, result["markdown"])
    print(result["markdown"])
    code = 0
    if args.fail_if_failed and result["any_failed"]:
        code = 1
    if args.fail_if_none_passed and not result["any_passed"]:
        code = 1
    return code


def _cmd_check_fixtures(args: argparse.Namespace) -> int:
    try:
        result = check_fixtures(
            root=args.dir,
            min_cases=args.min_cases,
            today=args.today,
        )
    except ValueError as exc:
        print(f"错误：{exc}", file=sys.stderr)
        return 2
    print(f"检查了 {result['files']} 个文件，{result['count']} 条样例。")
    for warning in result["warnings"]:
        print(f"提醒：{warning}")
    for error in result["errors"]:
        print(f"错误：{error}")
    if result["ok"]:
        print("样例检查通过。")
        return 0
    print(f"样例检查未通过（{len(result['errors'])} 项错误）。")
    return 1


def _cmd_sanitize(args: argparse.Namespace) -> int:
    try:
        stats = sanitize_dir(args.input, args.output, args.results)
    except ValueError as exc:
        print(f"错误：{exc}", file=sys.stderr)
        return 1
    print(format_sanitize(stats))
    return 0


def _cmd_release_checklist(args: argparse.Namespace) -> int:
    try:
        result = release_checklist(
            fixtures_dir=args.fixtures,
            data_dir=args.data_dir,
            results_dir=args.results,
            today=args.today,
        )
    except ValueError as exc:
        print(f"错误：{exc}", file=sys.stderr)
        return 2
    if args.out:
        _write_text(args.out, result["markdown"])
    print(result["markdown"])
    return 0


def build_parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(description="真模型测试计划、脱敏、汇总和发版清单")
    sub = parser.add_subparsers(dest="command", required=True)

    plan = sub.add_parser("plan", help="生成预计花费与可运行渠道")
    plan.add_argument("--provider", default="anthropic", help="渠道 id 或 all")
    plan.add_argument("--model", default="", help="覆盖单渠道的默认最便宜型号")
    plan.add_argument("--max-usd", default="5", help="总预算上限（美元）")
    plan.add_argument("--include-context-overflow", action="store_true", help="估算上下文溢出测试费用")
    plan.add_argument("--requests", type=int, default=2, help="每渠道普通用例请求数")
    plan.add_argument("--data-dir", default="crates/kiana-ai/data", help="模型目录目录")
    plan.add_argument("--out", default="target/live/plan.json", help="计划 JSON 输出路径")
    plan.add_argument("--today", default=None, help="固定日期（YYYY-MM-DD）")
    plan.add_argument(
        "--context-overflow-file",
        default="crates/kiana-ai/tests/context_overflow.rs",
        help="上下文溢出用例文件路径",
    )
    plan.set_defaults(func=_cmd_plan)

    runnable = sub.add_parser("runnable", help="输出可运行渠道 TSV")
    runnable.add_argument("--plan", required=True, help="计划 JSON")
    runnable.set_defaults(func=_cmd_runnable)

    summarize_cmd = sub.add_parser("summarize", help="汇总运行结果与花费")
    summarize_cmd.add_argument("--plan", required=True, help="计划 JSON")
    summarize_cmd.add_argument("--results", required=True, help="结果目录")
    summarize_cmd.add_argument("--exit-codes", default=None, help="退出码 TSV")
    summarize_cmd.add_argument("--fixtures", default=None, help="回放样例目录")
    summarize_cmd.add_argument("--out", default=None, help="汇总 Markdown 输出路径")
    summarize_cmd.add_argument("--fail-if-none-passed", action="store_true", help="没有通过渠道时返回非零")
    summarize_cmd.add_argument("--fail-if-failed", action="store_true", help="有失败渠道时返回非零")
    summarize_cmd.add_argument("--today", default=None, help="固定日期（YYYY-MM-DD）")
    summarize_cmd.set_defaults(func=_cmd_summarize)

    fixtures = sub.add_parser("check-fixtures", help="检查回放样例")
    fixtures.add_argument("--dir", default="crates/kiana-ai/tests/fixtures/live-recordings", help="样例目录")
    fixtures.add_argument("--min-cases", type=int, default=0, help="最少样例条数")
    fixtures.add_argument("--today", default=None, help="固定日期（YYYY-MM-DD）")
    fixtures.set_defaults(func=_cmd_check_fixtures)

    sanitize_cmd = sub.add_parser("sanitize", help="脱敏录制目录")
    sanitize_cmd.add_argument("--input", required=True, help="原始录制目录")
    sanitize_cmd.add_argument("--output", required=True, help="脱敏输出目录")
    sanitize_cmd.add_argument("--results", default=None, help="结果目录（预留）")
    sanitize_cmd.set_defaults(func=_cmd_sanitize)

    checklist = sub.add_parser("release-checklist", help="生成发版前渠道通过表")
    checklist.add_argument("--fixtures", default="crates/kiana-ai/tests/fixtures/live-recordings", help="样例目录")
    checklist.add_argument("--data-dir", default="crates/kiana-ai/data", help="模型目录目录")
    checklist.add_argument("--results", default=None, help="结果目录")
    checklist.add_argument("--out", default=None, help="清单 Markdown 输出路径")
    checklist.add_argument("--today", default=None, help="固定日期（YYYY-MM-DD）")
    checklist.set_defaults(func=_cmd_release_checklist)
    return parser


def main(argv: list[str] | None = None) -> int:
    parser = build_parser()
    args = parser.parse_args(argv)
    return int(args.func(args))


if __name__ == "__main__":
    sys.exit(main())
