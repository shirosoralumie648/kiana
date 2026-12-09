"""Estimate gateway list-price usage from explicitly selected wiretap trial directories.

    python3 -B evals/tools/wiretap_cost.py /path/to/trace-a /path/to/trace-b

All USD fields are exact decimal strings. A lower bound covers observed, priced
usage at the supplied tariff, independent of whether the provider billed it.
Wiretap has no invoice, and a completed capture only covers requests it observed.
"""

import argparse
from collections import Counter
from decimal import Decimal
import hashlib
import json
from pathlib import Path
import re
import sys
from urllib.parse import urlsplit


DEFAULT_TARIFF = Path(__file__).resolve().parents[1] / "adapters/harbor/gateway_models.json"
MILLION = Decimal(1_000_000)
TURN = re.compile(r"^(turn-\d+)\.(meta\.json|req\.json|req\.raw|resp\.summary\.json)$")
ROUTES = {"/messages": "messages", "/responses": "responses", "/chat/completions": "chat"}


def decimal_text(amount):
    return format(amount.normalize(), "f")


def load_object(path, issues):
    try:
        value = json.loads(path.read_bytes())
        if isinstance(value, dict):
            return value
    except (FileNotFoundError, ValueError, UnicodeError):
        pass
    issues.append("missing_or_invalid_" + path.name.partition(".")[2])
    return {}


def field(mapping, key, issues):
    value = mapping.get(key)
    if value is not None and (type(value) is not int or value < 0):
        issues.append("invalid_token_counter")
        return None
    return value


def split_tokens(raw, protocol, issues):
    """Return disjoint observed counts; an unclassified portion has no assumed unit price."""
    counts = dict(input=None, cacheRead=None, cacheWrite=None, unclassifiedInput=None, output=None)
    if protocol == "messages":
        for category, key in (("input", "input_tokens"), ("cacheRead", "cache_read_input_tokens"),
                              ("cacheWrite", "cache_creation_input_tokens"), ("output", "output_tokens")):
            counts[category] = field(raw, key, issues)
    elif protocol in {"chat", "responses"}:
        chat = protocol == "chat"
        total_in = field(raw, "prompt_tokens" if chat else "input_tokens", issues)
        details = raw.get("prompt_tokens_details" if chat else "input_tokens_details") or {}
        if not isinstance(details, dict):
            issues.append("invalid_input_details")
            details = {}
        cached = field(details, "cached_tokens", issues)
        if cached is None and chat:
            cached = field(raw, "prompt_cache_hit_tokens", issues)
        written = field(details, "cache_write_tokens", issues)
        output_key = "completion_tokens" if chat else "output_tokens"
        counts.update(output=field(raw, output_key, issues), cacheRead=cached, cacheWrite=written)
        if total_in is not None:
            classified = (cached or 0) + (written or 0)
            if classified > total_in:
                # Overlapping or inconsistent counters cannot establish disjoint charges.
                issues.append("inconsistent_input_counters")
                counts.update(input=None, cacheRead=None, cacheWrite=None, unclassifiedInput=total_in)
            elif cached is None or written is None:
                counts["unclassifiedInput"] = total_in - classified
            else:
                counts["input"] = total_in - classified
        total = field(raw, "total_tokens", issues)
        if total is not None and total_in is not None and counts["output"] is not None:
            if total != total_in + counts["output"]:
                issues.append("inconsistent_total_tokens")
                return dict.fromkeys(counts)
    else:
        issues.append("unsupported_request_protocol")
    if counts["output"] is None:
        issues.append("missing_output_count")
    if counts["input"] is None:
        issues.append("unknown_input_breakdown")
    if counts["cacheRead"] is None:
        issues.append("unknown_cache_read_count")
    if counts["cacheWrite"] is None:
        issues.append("unknown_cache_write_count")
    return counts


def analyze_request(directory, turn, files, profiles):
    issues = []
    meta = load_object(directory / (turn + ".meta.json"), issues)
    if meta.get("trial_id") and meta["trial_id"] != directory.name:
        raise ValueError(f"{directory}/{turn} belongs to trial {meta['trial_id']!r}")
    if meta and (meta.get("trial_id") != directory.name or meta.get("turn") != int(turn.split("-")[1])):
        raise ValueError(f"missing or conflicting metadata identity at {directory}/{turn}")
    req = load_object(directory / (turn + ".req.json"), issues)
    response = meta.get("response_summary")
    if not isinstance(response, dict) or not response:
        response = (load_object(directory / (turn + ".resp.summary.json"), issues)
                    if "resp.summary.json" in files else {})
    requested_model, returned_model = req.get("model"), response.get("model")
    status = meta.get("status_code")
    failed = (type(status) is not int or not 200 <= status < 300 or bool(meta.get("error"))
              or bool(response.get("error")) or response.get("stop_reason") in {"failed", "cancelled", "incomplete"})
    if failed:
        issues.append("request_failed_or_interrupted")
    if response.get("usage_status") != "complete":
        issues.append("nonfinal_or_missing_usage")
    model = returned_model if isinstance(returned_model, str) else None
    prices = (profiles.get(model) or {}).get("tariffUsdPerMillion", {})
    if not prices:
        issues.append("unknown_response_model_or_tariff")
    if model != requested_model:
        issues.append("response_request_model_mismatch")
        # No charge policy is available for an aliased or rerouted model.
        prices = {}
    path = urlsplit(meta.get("path") or "").path
    protocol = next((protocol for suffix, protocol in ROUTES.items() if path.endswith(suffix)), None)
    raw = response.get("reported_usage")
    if not isinstance(raw, dict) or not raw:
        # Historical normalized summaries filled absent provider fields with zero.
        issues.append("no_provider_usage")
        raw = {}
    counts = split_tokens(raw, protocol, issues)
    components = {}
    for category, count in counts.items():
        if count is None or count == 0:
            continue
        price = prices.get(category)
        if category == "unclassifiedInput":
            # Known writes have already been removed. The remaining input can
            # be a cache read or a miss. Use the cheapest possible tariff when
            # every remaining category is priced, otherwise omit this term.
            possible = ["input", "cacheRead"]
            if counts["cacheWrite"] is None:
                possible.append("cacheWrite")
            if all(key in prices for key in possible):
                price = min(prices[key] for key in possible)
        if price is None:
            issues.append("unpriced_" + category)
            continue
        components[category] = decimal_text(count * price / MILLION)
    observed = sum(map(Decimal, components.values()), start=Decimal(0))
    # A local client can disconnect after the proxy has received an upstream
    # completion and its final usage. Keep both facts for auditing.
    downstream_disconnect = (200 <= status < 300 if type(status) is int else False) and (
        str(meta.get("error") or "").startswith("BrokenPipeError:")
        and response.get("stop_reason") in {"completed", "end_turn", "tool_use", "stop", "tool_calls", "max_tokens"}
        and not response.get("error")
    )
    pricing_issues = set(issues)
    if downstream_disconnect:
        pricing_issues.discard("request_failed_or_interrupted")
    return {
        "turn": turn, "http_status": status, "failed_or_interrupted": failed,
        "request_model": requested_model, "response_model": model, "protocol": protocol,
        "provider_usage_status": response.get("usage_status"), "tokens": counts,
        "priced_components_usd": components, "issues": sorted(set(issues)),
        "observed_tariff_lower_bound_usd": decimal_text(observed),
        "complete_tariff_estimate_usd": None if issues else decimal_text(observed),
        "complete_provider_usage_tariff_usd": None if pricing_issues else decimal_text(observed),
    }


def analyze_trial(directory, profiles):
    if not directory.is_dir():
        raise ValueError(f"missing explicit wiretap trial directory: {directory}")
    turns = {}
    for path in directory.iterdir():
        match = TURN.fullmatch(path.name)
        if match and path.is_file():
            turn, extension = match.groups()
            turns.setdefault(turn, set()).add(extension)
    requests = [analyze_request(directory, turn, turns[turn], profiles)
                for turn in sorted(turns, key=lambda name: int(name.split("-")[1]))]
    issues = Counter(issue for row in requests for issue in row["issues"])
    if not requests:
        issues["empty_capture"] += 1
    lower = sum((Decimal(r["observed_tariff_lower_bound_usd"]) for r in requests), start=Decimal(0))
    complete = sum(r["complete_tariff_estimate_usd"] is not None for r in requests)
    provider_complete = sum(r["complete_provider_usage_tariff_usd"] is not None for r in requests)
    return {
        "trial": directory.name, "trace_dir": str(directory.resolve()),
        "request_count": len(requests), "fully_priced_requests": complete,
        "complete_provider_usage_priced_requests": provider_complete,
        "failed_or_interrupted_requests": sum(r["failed_or_interrupted"] for r in requests),
        "issue_counts": dict(issues), "observed_tariff_lower_bound_usd": decimal_text(lower),
        "complete_tariff_estimate_usd": decimal_text(lower) if requests and complete == len(requests) else None,
        "complete_provider_usage_tariff_usd": decimal_text(lower) if requests and provider_complete == len(requests) else None,
        "actual_billed_usd": None, "requests": requests,
    }


def build_report(directories, tariff):
    if len({d.resolve() for d in directories}) != len(directories):
        raise ValueError("duplicate trial directory")
    tariff_bytes = tariff.read_bytes()
    profiles = json.loads(tariff_bytes, parse_int=Decimal, parse_float=Decimal)
    for model, profile in profiles.items():
        rates = profile.get("tariffUsdPerMillion", {})
        if not all(isinstance(v, Decimal) and v.is_finite() and v >= 0 for v in rates.values()):
            raise ValueError(f"invalid tariff rates for {model}")
    trials = [analyze_trial(d, profiles) for d in directories]
    return {
        "schema": 1, "currency": "USD", "tariff_basis": "per million tokens",
        "tariff_file": str(tariff.resolve()), "tariff_sha256": hashlib.sha256(tariff_bytes).hexdigest(),
        "scope": "Observed requests in explicit trace directories, priced against the supplied tariff.",
        "actual_billed_usd": None, "trials": trials,
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("trial_dirs", type=Path, nargs="+")
    parser.add_argument("--tariff", type=Path, default=DEFAULT_TARIFF)
    parser.add_argument("--output", type=Path, help="Create a new report. Defaults to stdout.")
    args = parser.parse_args()
    try:
        report = build_report(args.trial_dirs, args.tariff)
        payload = json.dumps(report, indent=2, ensure_ascii=False, allow_nan=False) + "\n"
        if args.output:
            with args.output.open("x", encoding="utf-8") as f:
                f.write(payload)
        else:
            sys.stdout.write(payload)
    except (OSError, ValueError) as exc:
        parser.exit(2, f"{parser.prog}: {exc}\n")


if __name__ == "__main__":
    main()
