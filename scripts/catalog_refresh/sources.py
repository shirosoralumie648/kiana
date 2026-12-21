"""Read only allowlisted metadata. Providers never choose a transport or a credential."""
import json
import math
import os
import re
import urllib.parse
import urllib.request
from decimal import Decimal, InvalidOperation
from pathlib import Path

PUBLIC = {"models-dev": "https://models.dev/api.json",
          "openrouter": "https://openrouter.ai/api/v1/models"}
OFFICIAL = {"anthropic": "https://api.anthropic.com/v1/models",
            "google": "https://generativelanguage.googleapis.com/v1beta/models",
            "openai": "https://api.openai.com/v1/models"}
MAX_BYTES = 32 << 20
FIELDS = ("contextWindow", "maxTokens", "reasoning", "input", "cost",
          "thinkingLevels", "tools")
COSTS = ("input", "output", "cacheRead", "cacheWrite")
ORIGIN = {"models.dev": 1, "OpenRouter": 2, "official": 3, "builtin": 0}
MODEL_ID = re.compile(r"[A-Za-z0-9_~@][A-Za-z0-9._:/~@+\-]{0,255}\Z")


def valid_id(key):
    return isinstance(key, str) and bool(MODEL_ID.fullmatch(key)) and ".." not in key and "//" not in key


class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *args):
        raise ValueError("unexpected redirect from model catalog")


def get(url, headers):
    request = urllib.request.Request(url, headers={"Accept": "application/json", **headers})
    with urllib.request.build_opener(NoRedirect).open(request, timeout=30) as response:
        body = response.read(MAX_BYTES + 1)
    if len(body) > MAX_BYTES:
        raise ValueError("catalog response too large")
    return json.loads(body)


def official(provider, key):
    headers = {"google": {"x-goog-api-key": key},
               "openai": {"Authorization": f"Bearer {key}"},
               "anthropic": {"x-api-key": key, "anthropic-version": "2023-06-01"}}[provider]
    rows, query = [], {"pageSize": 100} if provider == "google" else {}
    field = "models" if provider == "google" else "data"
    for _ in range(25):
        url = OFFICIAL[provider]
        if query:
            url += "?" + urllib.parse.urlencode(query)
        page = get(url, headers)
        rows.extend(page[field])
        if provider == "google" and page.get("nextPageToken"):
            query["pageToken"] = page["nextPageToken"]
        elif provider == "anthropic" and page.get("has_more"):
            query["after_id"] = page["last_id"]
        else:
            return {field: rows}
    raise ValueError("incomplete official model list")


def load(directory=None):
    if directory:
        folder = Path(directory)
        data = {k: json.loads((folder / f"{k}.json").read_bytes())
                for k in (*PUBLIC, *OFFICIAL) if (folder / f"{k}.json").is_file()}
    else:
        data = {k: get(url, {}) for k, url in PUBLIC.items()}
        for provider in OFFICIAL:
            key = os.environ.get(f"CATALOG_SOURCE_{provider.upper()}_KEY")
            if key:
                data[provider] = official(provider, key)
            else:
                print(f"Skipping {provider} official list (optional source key absent)")
    if not isinstance(data.get("models-dev"), dict) or not data["models-dev"]:
        raise ValueError("missing models.dev feed")
    if not isinstance(data.get("openrouter", {}).get("data"), list) or not data["openrouter"]["data"]:
        raise ValueError("missing OpenRouter feed")
    return data


def tokens(value):
    return value if type(value) is int and 0 < value <= 100_000_000 else None


def price(value, multiplier):
    try:
        if type(value) not in (int, float, str) or len(str(value)) > 36:
            return None
        amount = Decimal(str(value)) * multiplier
        if amount.is_finite() and 0 <= amount <= 1_000_000 and math.isfinite(float(amount)):
            return float(amount)
    except (ValueError, InvalidOperation, ArithmeticError):
        pass
    return None


def pricing(row, router=False):
    if not isinstance(row, dict):
        return None
    names = (("prompt", "completion", "input_cache_read", "input_cache_write") if router
             else ("input", "output", "cache_read", "cache_write"))
    amounts = [price(row.get(k), 1_000_000 if router else 1) for k in names]
    if None in amounts[:2]:
        return None
    return {k: v for k, v in zip(COSTS, amounts) if v is not None}


def inputs(value):
    if isinstance(value, list) and "text" in value:
        return ["text", "image"] if "image" in value else ["text"]
    return None


def flag(value):
    return value if type(value) is bool else None


def interactive(key, output):
    # A secondary text output on image/audio generators is not chat.
    # Batch and policy-classification routes share the same listing.
    return (valid_id(key) and output == ["text"]
            and not re.search(r"(?:^|[/:._-])(?:batch|guard|classifier|moderation)(?:$|[/:._-])", key, re.I))


def collect(data, providers):
    """Lower-ranked sources can fill gaps in an official row, never replace it."""
    fields = {}
    official_ids = {}
    def add(provider, key, source, **values):
        if provider not in providers or not valid_id(key):
            return
        target = fields.setdefault((provider, key), {})
        for field, value in values.items():
            if value is None:
                continue
            if field == "cost":
                for name, number in value.items():
                    target["cost." + name] = (number, source)
            else:
                target[field] = (value, source)

    for provider, info in data["models-dev"].items():
        if provider not in providers:
            continue
        for key, row in info["models"].items():
            if row.get("id") != key or row.get("status") == "deprecated":
                continue
            kinds = row.get("modalities") or {}
            if not interactive(key, kinds.get("output")):
                continue
            limits = row.get("limit") or {}
            add(provider, key, "models.dev", contextWindow=tokens(limits.get("context")),
                maxTokens=tokens(limits.get("output")), input=inputs(kinds.get("input")),
                reasoning=flag(row.get("reasoning")), tools=flag(row.get("tool_call")),
                cost=pricing(row.get("cost")))
    for row in data["openrouter"]["data"]:
        key = row.get("id")
        arch = row.get("architecture") or {}
        if not interactive(key, arch.get("output_modalities")):
            if valid_id(key):
                fields.pop(("openrouter", key), None)
            continue
        request_fee = (row.get("pricing") or {}).get("request")
        if request_fee is not None and price(request_fee, 1) != 0:
            # Per-request charges cannot be represented as USD per token.
            fields.pop(("openrouter", key), None)
            continue
        top = row.get("top_provider") or {}
        params = row.get("supported_parameters")
        fields_or = dict(contextWindow=tokens(row.get("context_length") or top.get("context_length")),
                         maxTokens=tokens(top.get("max_completion_tokens")),
                         input=inputs(arch.get("input_modalities")),
                         tools="tools" in params if isinstance(params, list) else None,
                         reasoning="reasoning" in params if isinstance(params, list) else None)
        add("openrouter", key, "OpenRouter", **fields_or, cost=pricing(row.get("pricing"), True))
        # Native and routed products can have different limits and billing.
        # Feed entries can only override metadata on their own exact route.
    for provider in OFFICIAL:
        if provider not in data:
            continue
        found = set()
        for row in data[provider]["models" if provider == "google" else "data"]:
            if provider == "google":
                if "generateContent" not in row.get("supportedGenerationMethods", []):
                    continue
                key = row["name"].removeprefix("models/")
                add(provider, key, "official", contextWindow=tokens(row.get("inputTokenLimit")),
                    maxTokens=tokens(row.get("outputTokenLimit")), reasoning=flag(row.get("thinking")))
            else:
                key = row["id"]
                if provider == "anthropic":
                    add(provider, key, "official", contextWindow=tokens(row.get("max_input_tokens")),
                        maxTokens=tokens(row.get("max_tokens")))
            if valid_id(key):
                found.add(key)
        if not found:
            raise ValueError("empty official source: " + provider)
        official_ids[provider] = found
    return fields, official_ids
