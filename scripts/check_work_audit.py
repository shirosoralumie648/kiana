#!/usr/bin/env python3
"""Verify the WP24 Work audit v1 envelope without displaying payload data."""

import argparse
import hashlib
import hmac
import json
import re
from pathlib import Path

SECRET = re.compile(
    r"\b(?:sk-[\w-]{4,}|gh[pousr]_[\w-]+|github_pat_[\w-]+|AKIA[A-Z0-9]{16})"
    r"|\bBearer\s+[\w.+/=-]+|-----BEGIN [A-Z ]*PRIVATE KEY-----"
    r"|\b(?:password|passwd|api[_-]?key|access[_-]?token|client[_-]?secret)"
    r"\s*=\s*[^\s]+",
    re.IGNORECASE,
)
SECRET_KEYS = {"password", "passwd", "apikey", "accesstoken", "clientsecret"}
REDACTED = {"", "[redacted]", "<redacted>", "***"}


def unique_object(pairs):
    result = {}
    for key, value in pairs:
        if key in result:
            raise ValueError("duplicate JSON key")
        result[key] = value
    return result


def contains_secret(value):
    if isinstance(value, dict):
        return any(
            contains_secret(key) or contains_secret(item)
            or (
                re.sub(r"[_-]", "", key.casefold()) in SECRET_KEYS
                and isinstance(item, str) and item.strip().casefold() not in REDACTED
            )
            for key, item in value.items()
        )
    if isinstance(value, list):
        return any(map(contains_secret, value))
    if isinstance(value, str):
        return SECRET.search(value) is not None
    return False


def validate(bundle):
    if not isinstance(bundle, dict):
        return ["bundle_invalid"]
    missing = [f"missing_{key}" for key in ("bundleVersion", "digest", "payload") if key not in bundle]
    if missing:
        return missing
    if set(bundle.keys()) != {"bundleVersion", "digest", "payload"}:
        return ["unexpected_envelope_fields"]
    if type(bundle["bundleVersion"]) is not int or bundle["bundleVersion"] != 1:
        return ["unsupported_version"]
    digest = bundle["digest"]
    if not isinstance(digest, str) or not re.fullmatch(r"[0-9a-f]{64}", digest):
        return ["digest_invalid"]
    payload = bundle["payload"]
    if not isinstance(payload, dict):
        return ["payload_invalid"]
    try:
        # WP24's lexical canonicalization is explicit. Generic Rust stringify
        # preserves insertion order for non-index keys and sorts index keys numerically.
        canonical = json.dumps(
            payload, sort_keys=True, separators=(",", ":"), ensure_ascii=False, allow_nan=False
        ).encode("utf-8")
        if contains_secret(payload):
            return ["secret_leak"]
    except (ValueError, RecursionError):
        return ["payload_invalid"]
    return [] if hmac.compare_digest(hashlib.sha256(canonical).hexdigest(), digest) else ["digest_mismatch"]


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("bundle", type=Path)
    parser.add_argument("--json", action="store_true")
    args = parser.parse_args(argv)
    try:
        raw = args.bundle.read_bytes()
    except OSError:
        errors, code = ["bundle_unreadable"], 2
    else:
        try:
            errors = validate(json.loads(raw.decode("utf-8"), object_pairs_hook=unique_object))
        except (ValueError, RecursionError):
            errors = ["payload_invalid"]
        code = int(bool(errors))
    print(json.dumps({"ok": not errors, "errors": errors}) if args.json else (
        ", ".join(errors) if errors else "OK: Work audit bundle verified"
    ))
    return code


if __name__ == "__main__":
    raise SystemExit(main())
