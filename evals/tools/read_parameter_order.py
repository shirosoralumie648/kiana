"""Offline replay and optional loopback paired trial for read property order (#375).

The offline part fixes the `read` declaration, reverses only the `properties`
key order, and checks that validation and line output stay pairwise identical.
The optional model trial sends the same tool declaration in different property
orders to a local loopback model and records whether it picks the right range.
No real model is called unless `--model` is passed.
"""
import argparse
import copy
import json
from pathlib import Path

GOLDEN = Path(__file__).resolve().parents[2] / "crates/kiana-tools/tests/fixtures/tool-definitions.golden.json"
LINE_COUNT = 56
PROPERTY_ORDER = ["path", "offset", "limit", "previewVersion", "byteStart", "byteEnd", "pages", "pdfImage"]
RANGES = (
    ("lines-1-1", 1, 1),
    ("lines-1-20", 1, 20),
    ("lines-11-30", 11, 20),
    ("lines-21-40", 21, 20),
    ("lines-37-56", 37, 20),
    ("lines-41-56", 41, 16),
)
ARG_ORDERS = ("path-offset-limit", "path-limit-offset")
ARMS = ("original", "reversed", "original_repeat")
PASSES = 2
SYSTEM = ("Use the supplied read tool declaration to return only its arguments object "
          "for the requested line range. offset is 1-indexed and limit is the line count.")
LIMIT = 64
SEED = 375


def load_read_tool():
    return json.loads(GOLDEN.read_text())["read"]


def read_parameters():
    return copy.deepcopy(load_read_tool()["parameters"])


def reverse_properties(schema):
    reordered = copy.deepcopy(schema)
    reordered["properties"] = dict(reversed(list(schema["properties"].items())))
    return reordered


def canonical_json(value):
    if isinstance(value, dict):
        return {key: canonical_json(value[key]) for key in sorted(value)}
    if isinstance(value, list):
        return [canonical_json(item) for item in value]
    return value


def only_properties_order_differs(left, right):
    if canonical_json(left) != canonical_json(right):
        return False
    left_keys = list(left.get("properties", {}))
    right_keys = list(right.get("properties", {}))
    return bool(left_keys) and left_keys != right_keys and left_keys[::-1] == right_keys


def declaration_pair():
    base = read_parameters()
    reversed_schema = reverse_properties(base)
    if list(base["properties"]) != PROPERTY_ORDER:
        raise ValueError("golden read declaration property order changed")
    if not only_properties_order_differs(base, reversed_schema):
        raise ValueError("reversed declaration must differ only in property order")
    # 负例：说明串错或增加必填时，不再是“只差键序”的合法对照。
    bad_description = copy.deepcopy(reversed_schema)
    bad_description["properties"]["path"]["description"] = (
        "Line number to start reading from (1-indexed)")
    bad_required = copy.deepcopy(reversed_schema)
    bad_required["required"] = ["path", "offset"]
    if (only_properties_order_differs(base, bad_description)
            or only_properties_order_differs(base, bad_required)):
        raise ValueError("invalid declaration variant was accepted")
    return base, reversed_schema


def validate_arguments(schema, args):
    if not isinstance(args, dict):
        return False, "arguments must be an object"
    properties = schema.get("properties", {})
    for key in schema.get("required", []):
        if key not in args:
            return False, f"missing required property: {key}"
    for key, value in args.items():
        if key not in properties:
            return False, f"unknown property: {key}"
        expected = properties[key].get("type")
        if expected == "string" and not isinstance(value, str):
            return False, f"{key} must be a string"
        if expected == "boolean" and not isinstance(value, bool):
            return False, f"{key} must be a boolean"
        if expected == "number" and (
                isinstance(value, bool) or not isinstance(value, (int, float))):
            return False, f"{key} must be a number"
    return True, None


def source_lines():
    return [f"line {line:02}" for line in range(1, LINE_COUNT + 1)]


def expected_output(offset, limit):
    return [f"{line}\t{source_lines()[line - 1]}"
            for line in range(offset, offset + limit)]


def read_output(schema, args, lines=None):
    ok, error = validate_arguments(schema, args)
    if not ok:
        return {"valid": False, "error": error, "lines": []}
    lines = source_lines() if lines is None else lines
    offset = args.get("offset", 1)
    limit = args.get("limit", len(lines))
    if not isinstance(offset, int) or isinstance(offset, bool) or offset < 1:
        return {"valid": False, "error": "offset must be a positive integer", "lines": []}
    if not isinstance(limit, int) or isinstance(limit, bool) or limit < 1:
        return {"valid": False, "error": "limit must be a positive integer", "lines": []}
    if offset > len(lines):
        return {"valid": False,
                "error": f"Offset {offset} is beyond end of file ({len(lines)} lines total)",
                "lines": []}
    end = min(len(lines), offset + limit - 1)
    selected = [f"{line}\t{lines[line - 1]}" for line in range(offset, end + 1)]
    return {"valid": True, "error": None, "lines": selected}


def argument_variants(offset, limit):
    path = ("path", "range.txt")
    first = dict((path, ("offset", offset), ("limit", limit)))
    second = dict((path, ("limit", limit), ("offset", offset)))
    return [(ARG_ORDERS[0], first), (ARG_ORDERS[1], second)]


def run_offline():
    base, reversed_schema = declaration_pair()
    schemas = {"original": base, "reversed": reversed_schema}
    rows = []
    for name, offset, limit in RANGES:
        for order_name, args in argument_variants(offset, limit):
            base_result = read_output(base, args)
            reversed_result = read_output(reversed_schema, args)
            expected = expected_output(offset, limit)
            identical = (base_result["valid"] == reversed_result["valid"]
                         and base_result["error"] == reversed_result["error"]
                         and base_result["lines"] == reversed_result["lines"])
            if not identical or not base_result["valid"] or base_result["lines"] != expected:
                raise AssertionError(f"pair mismatch: {name} {order_name}")
            rows.append({"range": name, "offset": offset, "limit": limit,
                         "arg_order": order_name, "lines": len(base_result["lines"]),
                         "identical": identical})

    missing_rows = []
    for order_name, args in (("offset-limit", {"offset": 21, "limit": 20}),
                             ("limit-offset", {"limit": 20, "offset": 21})):
        outcomes = {arm: read_output(schema, args) for arm, schema in schemas.items()}
        if any(outcome["valid"] for outcome in outcomes.values()):
            raise AssertionError("missing path must be rejected by both declarations")
        if len({outcome["error"] for outcome in outcomes.values()}) != 1:
            raise AssertionError("missing path errors differ")
        missing_rows.append({"arg_order": order_name,
                             "error": outcomes["original"]["error"]})

    target_args = {"path": "range.txt", "offset": 21, "limit": 20}
    swapped_args = {"path": "range.txt", "offset": 20, "limit": 21}
    target = {arm: read_output(schema, target_args) for arm, schema in schemas.items()}
    swapped = {arm: read_output(schema, swapped_args) for arm, schema in schemas.items()}
    if not all(result["valid"] for result in (*target.values(), *swapped.values())):
        raise AssertionError("target and swapped ranges must both read")
    if target["original"]["lines"] != expected_output(21, 20):
        raise AssertionError("target range must be lines 21-40")
    if swapped["original"]["lines"] != expected_output(20, 21):
        raise AssertionError("swapped range must be lines 20-40")
    if len(swapped["original"]["lines"]) != len(target["original"]["lines"]) + 1:
        raise AssertionError("swapped offset/limit must read one extra line")
    if target["original"] != target["reversed"] or swapped["original"] != swapped["reversed"]:
        raise AssertionError("swapped declarations must still agree pairwise")
    return {
        "property_orders": {
            "original": list(base["properties"]),
            "reversed": list(reversed_schema["properties"]),
        },
        "pairs": len(rows),
        "all_pairs_identical": all(row["identical"] for row in rows),
        "missing_path_rejected": True,
        "swap_reads_one_extra_line": True,
        "target_lines": len(target["original"]["lines"]),
        "swapped_lines": len(swapped["original"]["lines"]),
        "rows": rows,
        "missing_path_rows": missing_rows,
    }


def declaration_for(arm):
    tool = load_read_tool()
    parameters = copy.deepcopy(tool["parameters"])
    if arm == "reversed":
        parameters = reverse_properties(parameters)
    return {"name": tool["name"], "description": tool["description"], "parameters": parameters}


def trial_tasks():
    for pass_index in range(PASSES):
        arms = ARMS if pass_index % 2 == 0 else tuple(reversed(ARMS))
        for name, offset, limit in RANGES:
            for arm in arms:
                yield pass_index, name, offset, limit, arm


def trial_prompt(declaration, name, offset, limit):
    end = offset + limit - 1
    wire = json.dumps(declaration, ensure_ascii=False, separators=(",", ":"))
    return (f"Tool declaration:\n{wire}\n"
            f"Read lines {offset}-{end} of range.txt ({name}). "
            "Return only the arguments object.")


def evaluate_output(schema, value, offset, limit):
    expected = expected_output(offset, limit)
    if not isinstance(value, dict):
        return {"outcome": "invalid_output", "valid": False, "correct": False,
                "semantic_wrong": False, "lines": [], "error": "no arguments object"}
    result = read_output(schema, value)
    if not result["valid"]:
        return {"outcome": "rejected", "valid": False, "correct": False,
                "semantic_wrong": False, "lines": [], "error": result["error"]}
    correct = value.get("path") == "range.txt" and result["lines"] == expected
    return {"outcome": "correct" if correct else "semantic_wrong",
            "valid": True, "correct": correct, "semantic_wrong": not correct,
            "lines": result["lines"], "error": None}


def summarize(rows):
    expected = {(name, arm, pass_index)
                for pass_index, name, _, _, arm in trial_tasks()}
    seen = set()
    summary = {}
    for row in rows:
        key = (row["range"], row["arm"], row["pass"])
        if key in seen:
            raise ValueError(f"Duplicate pairing: {key}")
        seen.add(key)
        bucket = summary.setdefault(row["arm"], {
            "n": 0, "correct": 0, "semantic_wrong": 0, "rejected": 0,
            "invalid_output": 0, "failed_requests": 0, "prompt_tokens": 0,
            "missing_prompt_tokens": 0, "output_tokens": 0, "missing_output_tokens": 0,
        })
        bucket["n"] += 1
        bucket[row["outcome"]] += 1
        trace = row.get("trace") or {}
        if trace.get("status") != "ok":
            bucket["failed_requests"] += 1
        for field, missing, total in (
                ("prompt_tokens", "missing_prompt_tokens", "prompt_tokens"),
                ("output_tokens", "missing_output_tokens", "output_tokens")):
            tokens = trace.get(field)
            if tokens is None:
                bucket[missing] += 1
            else:
                bucket[total] += tokens
    if seen != expected:
        missing = sorted(expected - seen)
        raise ValueError(f"Incomplete paired trial; missing {len(missing)} pairs")
    return summary


def run_trial(chat):
    rows = []
    for pass_index, name, offset, limit, arm in trial_tasks():
        declaration = declaration_for(arm)
        schema = declaration["parameters"]
        prompt = trial_prompt(declaration, name, offset, limit)
        value, trace = chat.call(SYSTEM, prompt, schema, limit=LIMIT, seed=SEED)
        outcome = evaluate_output(schema, value, offset, limit)
        rows.append({
            "pass": pass_index, "range": name, "arm": arm, "offset": offset, "limit": limit,
            "model": chat.model, "value": value, "trace": trace, **outcome,
        })
    return {"summary": summarize(rows), "rows": rows}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("output", type=Path)
    parser.add_argument("--model", action="store_true",
                        help="run the paired trial against the loopback model service")
    args = parser.parse_args()
    report = {"offline": run_offline()}
    if args.model:
        from local_chat import LocalChat
        report["model_trial"] = run_trial(LocalChat())
    args.output.write_text(json.dumps(report, ensure_ascii=False, indent=2))
    print(json.dumps({
        "pairs": report["offline"]["pairs"],
        "all_pairs_identical": report["offline"]["all_pairs_identical"],
        "swap_reads_one_extra_line": report["offline"]["swap_reads_one_extra_line"],
        "model_trial": report.get("model_trial", {}).get("summary"),
    }, ensure_ascii=False, indent=2))


if __name__ == "__main__":
    main()
