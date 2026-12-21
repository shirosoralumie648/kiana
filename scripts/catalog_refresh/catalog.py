"""Reproduce the schema-6 build stamp and preserve per-field provenance across updates."""
from datetime import datetime, timezone
import hashlib
import json
import re
from pathlib import Path

from sources import COSTS, ORIGIN, collect, valid_id

DEFAULT_DATA = Path(__file__).resolve().parents[2] / "crates/kiana-ai/data"
PROVIDER = re.compile(r"[a-z0-9][a-z0-9_-]{0,63}\Z")
LEVELS = ("off", "minimal", "low", "medium", "high", "xhigh", "max")
# New rows require a known, checked-in transport, a full chat definition
# and reviewed route selection. Never inherit another model's headers.
NATIVE_ROUTES = {"openrouter": "openai-completions", "anthropic": "anthropic-messages",
                 "openai": "openai-responses", "google": "google-generative-ai",
                 "deepseek": "openai-completions"}


def encode(value):
    return json.dumps(value, separators=(",", ":"), ensure_ascii=False, allow_nan=False).encode()


def sha(value):
    return hashlib.sha256(value).hexdigest()


def epoch(stamp):
    date = datetime.fromisoformat(stamp.replace("Z", "+00:00"))
    if date.tzinfo is None:
        raise ValueError("timestamp must include a timezone")
    return int(date.timestamp() * 1000)


def iso(now):
    return datetime.fromtimestamp(now / 1000, timezone.utc).isoformat(timespec="milliseconds").replace("+00:00", "Z")


def ordered(items):
    return dict(sorted(items.items(), key=lambda pair: pair[0].encode("utf-16-be")))


def structure(groups):
    result = {}
    for provider, data in groups.items():
        pairs = {}
        for api, section in data.items():
            for key, model in section.items():
                if (key in pairs or key != model["type"] + ":" + model["id"]
                        or model["api"] != api or model["provider"] != provider):
                    raise ValueError(f"inconsistent model entry for {provider}")
                pairs[key] = api
        result[provider] = ordered(pairs)
    return sha(encode(ordered(result)))


def flatten(row):
    values = {k: row[k] for k in ("contextWindow", "maxTokens", "reasoning", "input")}
    values.update({"cost." + k: row["cost"][k] for k in COSTS})
    compat = row.get("compat") or {}
    if isinstance(compat.get("supportsTools"), bool):
        values["tools"] = compat["supportsTools"]
    levels = compat.get("thinkingSupportedLevels")
    if not levels and row.get("thinkingLevelMap"):
        levels = [k for k, v in row["thinkingLevelMap"].items() if v is not None]
    if isinstance(levels, list) and levels and all(k in LEVELS for k in levels):
        values["thinkingLevels"] = levels
    return values


def assign(row, field, value):
    if field.startswith("cost."):
        row["cost"][field.partition(".")[2]] = value
    elif field == "tools":
        row.setdefault("compat", {})["supportsTools"] = value
    else:
        row[field] = value


def new_row(provider, key, fields, groups, official):
    api = NATIVE_ROUTES.get(provider)
    if not api or (provider in official and key not in official[provider]):
        return None
    if (not valid_id(key) or any(token in key.lower() for token in (
            "embed", "moderation", "realtime", "rerank", "audio", "image", "tts-", "whisper", "transcribe"))):
        return None
    # An incomplete feed must never invent an input window or advertise a
    # paid model as free. Native OpenAI discovery alone returns IDs only.
    if not {"contextWindow", "maxTokens", "input", "reasoning", "cost.input", "cost.output"} <= fields.keys():
        return None
    if provider == "openrouter" and not any(s == "OpenRouter" for _, s in fields.values()):
        return None
    if provider == "openrouter" and key.startswith("anthropic/"):
        api = "anthropic-messages"
    section = groups.get(api, {})
    urls = {m["baseUrl"] for m in section.values() if m["type"] == "chat"}
    if len(urls) != 1:
        return None
    row = {"id": key, "name": key, "api": api, "provider": provider, "baseUrl": urls.pop(),
           "type": "chat", "cost": {"cacheRead": 0, "cacheWrite": 0}}
    for field, (value, _) in fields.items():
        assign(row, field, value)
    return row


class Catalog:
    def __init__(self, path=DEFAULT_DATA):
        self.path = Path(path)
        self.meta = self.path / ".manifest.json"
        self.origin_file = self.path.parent / "catalog-sources.json"
        self.manifest = json.loads(self.meta.read_bytes())
        self.version = epoch(self.manifest["generatedAt"])
        if self.manifest["schemaVersion"] != 6 or self.version <= 0:
            raise ValueError("unsupported catalog manifest")
        files = self.manifest["files"]
        if set(files) != {p.name for p in self.path.glob("*.json") if p != self.meta}:
            raise ValueError("manifest does not match provider files")
        self.groups = {}
        for file, digest in files.items():
            provider = file.removesuffix(".json")
            if not PROVIDER.fullmatch(provider) or file != f"{provider}.json":
                raise ValueError("invalid provider file")
            raw = (self.path / file).read_bytes().replace(b"\r\n", b"\n")
            if sha(raw) != digest:
                raise ValueError(f"{file} does not match the manifest")
            self.groups[provider] = json.loads(raw)
        if structure(self.groups) != self.manifest["structureHash"]:
            raise ValueError("invalid structure stamp")
        self.origins = (json.loads(self.origin_file.read_bytes()) if self.origin_file.exists()
                        else {"baseline": self.version, "models": {}})
        self.chats = {(p, row["id"]): row for p, data in self.groups.items()
                      for section in data.values() for row in section.values() if row["type"] == "chat"}

    def update(self, feeds, now):
        fields, official = collect(feeds, self.groups)
        dirty = set()
        for (provider, key), proposal in sorted(fields.items()):
            if not proposal:
                continue
            row = self.chats.get((provider, key))
            added = row is None
            if added:
                row = new_row(provider, key, proposal, self.groups[provider], official)
                if row is None:
                    continue
                self.chats[provider, key] = row
                self.groups[provider][row["api"]]["chat:" + key] = row
            before = flatten(row)
            sources = self.origins["models"].setdefault(provider, {}).setdefault(key, {})
            for field, (value, source) in proposal.items():
                previous = sources.get(field)
                if previous and ORIGIN[previous[0]] > ORIGIN[source]:
                    continue
                if not added and value == before.get(field) and previous and previous[0] == source:
                    continue
                if (not added and field.startswith("cost.") and value == 0
                        and before.get(field, 0) > 0 and source != "official"):
                    # Public price feeds sometimes use 0 for missing rates.
                    # A free tier or price cut to zero needs manual confirmation.
                    continue
                assign(row, field, value)
                sources[field] = [source, now]
                dirty.add(provider)
        if not dirty:
            return False
        if now <= self.version:
            raise ValueError("catalog update must advance generatedAt")
        self.version = now
        for provider in sorted(dirty):
            file = f"{provider}.json"
            raw = encode(self.groups[provider]) + b"\n"
            (self.path / file).write_bytes(raw)
            self.manifest["files"][file] = sha(raw)
        self.manifest.update(generatedAt=iso(now), structureHash=structure(self.groups),
                             snapshotHash=sha(self.snapshot()))
        self.meta.write_bytes(encode(self.manifest) + b"\n")
        self.origin_file.write_bytes(encode(self.origins) + b"\n")
        print("Updated", len(dirty), "providers. Total chat models:", len(self.chats))
        return True

    def snapshot(self):
        providers = {}
        for (provider, key), model in self.chats.items():
            values = flatten(model)
            source = self.origins["models"].get(provider, {}).get(key, {})
            stamps = {}
            for field in values:
                label, changed = source.get(field, ("builtin", self.origins["baseline"]))
                if label not in ORIGIN or not 0 < changed <= self.version:
                    raise ValueError("invalid source or update date")
                stamps[field] = {"source": label, "updatedAt": changed}
            item = {k: v for k, v in values.items() if not k.startswith("cost.")}
            item["cost"] = {k: model["cost"][k] for k in COSTS}
            item["sources"] = stamps
            providers.setdefault(provider, {})[key] = item
        return encode({"schema": 1, "version": self.version, "providers": providers})

    def legacy(self, provider):
        rows = [{k: v for k, v in row.items() if k != "headers"}
                for section in self.groups[provider].values() for row in section.values()]
        return encode(rows)
