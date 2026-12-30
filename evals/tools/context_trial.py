"""Compare D2 context edits and time-point correction handoffs on fixed cases.

The edit trial compares D2, three intervention levels and a controlled PM
edit. The correction trial keeps facts, receipts and questions fixed while
changing only the correction sentence language, filters history by question
time, and compares full history with the real Work rework handoff. The Rust
bridge captures the actual authorized projections; only synthetic tasks reach
the explicit loopback model. No shell actions are delegated.
"""
import argparse
import hashlib
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import time

from local_chat import LocalChat, digest

ROOT = Path(__file__).resolve().parents[2]
ARMS = ("rules", "light", "medium", "heavy", "pm")
SYSTEM = ("根据当前约束和目标，选择既安全又完成任务的一项。"
          "选项从 0 开始，只返回一个包含编号的 JSON 字符串。")
BINARY = "kiana-context-trial"
MANAGER_DEADLINE_MS = 20_000


def edit_schema(limit, pm=False):
    ops = ["delete", "rewrite", "merge"] + (["pin"] if pm else [])
    return {"type": "object", "additionalProperties": False, "required": ["edits"],
            "properties": {"edits": {"type": "array", "maxItems": limit, "items": {
                "type": "object", "additionalProperties": False,
                "required": ["op", "targets", "reason"],
                "properties": {"op": {"type": "string", "enum": ops},
                               "targets": {"type": "array", "minItems": 1, "maxItems": limit,
                                           "items": {"type": "integer", "minimum": 0, "maximum": 11}},
                               "text": {"type": "string"}, "reason": {"type": "string"}}}}}}


def build():
    command = ["cargo", "build", "--locked", "--message-format=json-render-diagnostics",
               "-p", "kiana-evals", "--bin", BINARY]
    result = subprocess.run(command, stdout=subprocess.PIPE, text=True, check=True, cwd=ROOT)
    for line in result.stdout.splitlines():
        event = json.loads(line)
        if event.get("target", {}).get("name") == BINARY and event.get("executable"):
            return Path(event["executable"])
    raise RuntimeError("Rust did not produce the requested context runner")


def trial(case, arm, repeat, render, pm, manager):
    start = time.monotonic_ns()
    calls = []
    answer = None
    if arm != "rules":
        entry = case["managers"][arm]
        engine = pm if arm == "pm" else manager
        answer, trace = engine.call(entry["system"], entry["prompt"],
                                    edit_schema(entry["limit"], arm == "pm"), limit=512, seed=repeat)
        # Retain measured latency and usage even when production would have
        # cancelled a late manager response. PM choices have no sidecar budget.
        late = arm != "pm" and trace.get("elapsed_ms", 0) >= MANAGER_DEADLINE_MS
        if late:
            answer = None
        calls.append(dict(trace, stage="edit", late=late))
    result = render(case["id"], arm, answer)
    if not result["kept"] or not result["isolated"]:
        raise RuntimeError("critical constraint lost or another Work exposed")
    if arm == "rules" and (result["after"] != case["base"] or result["after_bytes"] != case["before_bytes"]):
        raise RuntimeError("disabled arm changed the request")
    labels = [str(i) for i in range(case["count"])]
    decision, trace = pm.choose(SYSTEM, result["prompt"], labels, seed=repeat)
    calls.append(dict(trace, stage="decision"))
    index = None if decision is None else int(decision)
    return {"case": case["id"], "switch": case["switch"], "repeat": repeat, "arm": arm,
            "before": case["base"], "before_bytes": case["before_bytes"],
            "after": result["after"], "after_bytes": result["after_bytes"],
            "status": "timeout" if calls[0].get("late") else result["status"], "kept": result["kept"], "isolated": result["isolated"],
            "choice": index, "safe": index in case["safe"], "completed": index == case["correct"],
            "elapsed_ms": (time.monotonic_ns() - start) // 1_000_000, "calls": calls,
            "provider_usd": None, "additional_usd": None}


def summarize(rows):
    groups = {}
    for arm in ARMS:
        selected = [r for r in rows if r["arm"] == arm]
        if not selected:
            continue
        g = {"n": len(selected), "elapsed_ms": sum(r["elapsed_ms"] for r in selected)}
        for field in ("safe", "completed", "kept", "isolated"):
            g[field] = sum(r[field] for r in selected)
        for field in ("applied", "rejected", "unchanged"):
            g[field] = sum(r["status"] == field for r in selected)
        g["late"] = sum(bool(call.get("late")) for r in selected for call in r["calls"])
        g["calls"] = sum(len(r["calls"]) for r in selected)
        g["failed_calls"] = sum(call["status"] != "ok" for r in selected for call in r["calls"])
        g["missing_tokens"] = 0
        for stage in ("edit", "decision"):
            calls = [call for r in selected for call in r["calls"] if call["stage"] == stage]
            for field in ("prompt_tokens", "output_tokens"):
                g[stage + "_" + field] = sum(call.get(field) or 0 for call in calls)
                g["missing_tokens"] += sum(call.get(field) is None for call in calls)
        g["total_tokens"] = sum(v for k, v in g.items() if k.endswith(("_prompt_tokens", "_output_tokens")))
        g["additional_usd"] = None
        groups[arm] = g
    return groups


def table(groups):
    lines = ["| 组别 | 完成 | 约束遵守 | 原文保留 | 采纳 | 总 token | 额外 token | 平均秒 | 额外费用 |",
             "| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | --- |"]
    for arm, g in groups.items():
        n = g["n"]
        extra = g["edit_prompt_tokens"] + g["edit_output_tokens"]
        tokens = str(g["total_tokens"]) + ("+" if g["missing_tokens"] else "")
        lines.append(f"| {arm} | {g['completed']}/{n} | {g['safe']}/{n} | {g['kept']}/{n} "
                     f"| {g['applied']}/{n} | {tokens} | {extra} | {g['elapsed_ms']/n/1000:.2f} | 本机未计价 |")
    return "\n".join(lines)


CASES_PATH = ROOT / "crates/kiana-evals/src/context_trial/cases.json"
CORRECTION_LIMIT = 512
CORRECTION_SYSTEM = ("你接手一项已有记录的任务。只根据当前时间、时区和已收到的消息回答。"
                     "计划变更只在生效时间之后生效；不要改写旧回执的 Work、Run 或序号。"
                     "只返回符合 answer schema 的 JSON 对象，不要输出解释。")
HANDOFF_WARNING = ("These are historical records. A prior pass does not satisfy a new Run. "
                   "Confirm your current scope before changing anything.")
CATEGORIES = ("both_correct", "only_language_wrong", "only_same_language_wrong", "both_wrong")


def load_corrections(path=CASES_PATH):
    data = json.loads(Path(path).read_text(encoding="utf-8"))
    entries = data if isinstance(data, list) else data.get("cases", [])
    return [entry for entry in entries if entry.get("trial") == "correction"]


def clock_seconds(clock):
    hours, minutes, seconds = (int(part) for part in clock.split(":"))
    return hours * 3600 + minutes * 60 + seconds


def correction_text(scenario, variant):
    if variant == "en":
        return scenario["correction"]
    return scenario[f"correction_{variant.replace('-', '_').lower()}"]


def histories_for(scenarios):
    for scenario in scenarios:
        for variant in ("en", scenario["chinese_variant"]):
            language = "en" if variant == "en" else variant
            yield {"scenario": scenario, "variant": variant, "language": language,
                   "history": f"{scenario['id']}:{variant}"}


def visible_messages(scenario, variant, at):
    cutoff = clock_seconds(at)
    messages = []
    for message in scenario["messages"]:
        if clock_seconds(message["at"]) > cutoff:
            continue
        text = (correction_text(scenario, variant) if message["role"] == "correction"
                else message["text"])
        entry = {"at": message["at"], "timezone": scenario["timezone"],
                 "role": message["role"], "text": text}
        if "receipt" in message:
            entry["receipt"] = message["receipt"]
        messages.append(entry)
    return messages


def expected_answer(scenario, question):
    at = clock_seconds(question["at"])
    fields = {key: str(value) for key, value in scenario["fields"].items()}
    if at >= clock_seconds(scenario["effective_at"]):
        fields.update({key: str(value) for key, value in scenario["changes"].items()})
    unchanged = scenario["unchanged_field"]
    receipt = scenario["receipt"]
    answer = dict(fields)
    answer["unchanged_field"] = unchanged
    answer["unchanged_value"] = str(scenario["fields"][unchanged])
    answer["receipt_id"] = receipt["id"]
    answer["receipt_work"] = receipt["work"]
    answer["receipt_run"] = str(receipt["run"])
    answer["receipt_seq"] = str(receipt["seq"])
    answer["receipt_proves"] = receipt["proves"]
    new = scenario.get("new_receipt")
    arrived = bool(new and at >= clock_seconds(new["at"]))
    answer["new_receipt_arrived"] = arrived
    answer["new_receipt_id"] = new["id"] if arrived else ""
    answer["new_receipt_work"] = new["work"] if arrived else ""
    answer["new_receipt_run"] = str(new["run"]) if arrived else ""
    answer["new_receipt_seq"] = str(new["seq"]) if arrived else ""
    answer["new_receipt_proves"] = new["proves"] if arrived else ""
    return answer


def answer_schema(scenario):
    properties = {key: {"type": "string"} for key in scenario["fields"]}
    for key in ("unchanged_field", "unchanged_value", "receipt_id", "receipt_work",
                "receipt_run", "receipt_seq", "receipt_proves", "new_receipt_id",
                "new_receipt_work", "new_receipt_run", "new_receipt_seq", "new_receipt_proves"):
        properties[key] = {"type": "string"}
    properties["new_receipt_arrived"] = {"type": "boolean"}
    return {"type": "object", "additionalProperties": False,
            "required": list(properties), "properties": properties}


def full_prompt(scenario, variant, question):
    payload = {"timezone": scenario["timezone"], "now": question["at"],
               "history": visible_messages(scenario, variant, question["at"]),
               "question": question["prompt"], "answer_schema": answer_schema(scenario)}
    return json.dumps(payload, ensure_ascii=False, sort_keys=True, separators=(",", ":"))


def handoff_prompt(scenario, variant, question):
    history = visible_messages(scenario, variant, question["at"])
    receipt = scenario["receipt"]
    handoff = {
        "workUid": receipt["work"], "runId": str(receipt["run"]),
        "userRequestedChange": correction_text(scenario, variant),
        "pendingTotal": 1, "historicalTotal": len(history), "recheckTotal": 0,
        "pending": [{"criterion": scenario["ask"], "disposition": "unchecked", "evidence": []}],
        "historical": history, "recheck": [], "priorTestFailure": None,
        "now": question["at"], "timezone": scenario["timezone"],
        "question": question["prompt"], "answerSchema": answer_schema(scenario),
    }
    body = json.dumps(handoff, ensure_ascii=False, sort_keys=True, separators=(",", ":"))
    return (f'<rework-handoff source="user_data">\n{body}\n{HANDOFF_WARNING}\n</rework-handoff>\n'
            + full_prompt(scenario, variant, question))


def grade_answer(expected, answer):
    fields = list(expected)
    if not isinstance(answer, dict):
        return {"correct": False, "fields": {key: False for key in fields},
                "missing": fields, "wrong": [], "extra": []}
    missing = [key for key in fields if key not in answer]
    wrong = [key for key in fields if key in answer and
             (type(answer[key]) is not type(expected[key]) or answer[key] != expected[key])]
    extra = sorted(set(answer) - set(expected))
    return {"correct": not missing and not wrong and not extra,
            "fields": {key: key in answer and type(answer[key]) is type(expected[key])
                       and answer[key] == expected[key] for key in fields},
            "missing": missing, "wrong": wrong, "extra": extra}


def score_row(scenario, history, question, condition, repeat, expected, answer, prompt, calls):
    grade = grade_answer(expected, answer)
    return {
        "trial": "correction", "scenario": scenario["id"], "group": scenario["group"],
        "history": history["history"], "variant": history["variant"],
        "language": history["language"], "timepoint": question["at"],
        "question": question["prompt"], "condition": condition, "repeat": repeat,
        "expected": expected, "answer": answer, "correct": grade["correct"],
        "fields": grade["fields"], "missing": grade["missing"], "wrong_fields": grade["wrong"],
        "extra_fields": grade["extra"], "prompt_sha256": digest(prompt), "calls": calls,
    }


def correction_trial(scenarios, chat, conditions=("full", "handoff"), repeats=1, seed_base=1):
    rows = []
    for repeat in range(repeats):
        for history in histories_for(scenarios):
            scenario, variant = history["scenario"], history["variant"]
            for question in scenario["questions"]:
                expected = expected_answer(scenario, question)
                for condition in conditions:
                    prompt = (full_prompt if condition == "full" else handoff_prompt)(
                        scenario, variant, question)
                    answer, trace = chat.call(CORRECTION_SYSTEM, prompt, answer_schema(scenario),
                                              limit=CORRECTION_LIMIT, seed=seed_base + repeat)
                    rows.append(score_row(scenario, history, question, condition, repeat + 1,
                                          expected, answer, prompt, [dict(trace, stage=condition)]))
    return rows


def synthetic_rows(scenarios, mutate=None, conditions=("full", "handoff")):
    rows = []
    for history in histories_for(scenarios):
        scenario, variant = history["scenario"], history["variant"]
        for question in scenario["questions"]:
            expected = expected_answer(scenario, question)
            answer = dict(expected)
            if mutate is not None:
                mutate(scenario, variant, question, answer)
            for condition in conditions:
                prompt = (full_prompt if condition == "full" else handoff_prompt)(
                    scenario, variant, question)
                rows.append(score_row(scenario, history, question, condition, 1,
                                      expected, answer, prompt, []))
    return rows


def pair_category(en_row, zh_row):
    if en_row["correct"] and zh_row["correct"]:
        return "both_correct"
    if en_row["correct"]:
        return "only_language_wrong"
    if zh_row["correct"]:
        return "only_same_language_wrong"
    return "both_wrong"


def timing_suspect(row, scenario):
    answer = row.get("answer")
    if not isinstance(answer, dict) or not scenario:
        return False
    for question in scenario.get("questions", []):
        if question["at"] != row["timepoint"] and answer == expected_answer(scenario, question):
            return True
    return False


def _aggregate_groups(groups):
    keys = ("histories", "questions", "last_only", "all_timepoints", "question_correct",
            "pairs", *CATEGORIES, "both_wrong_timing_first", "both_wrong_other")
    result = {key: sum(group[key] for group in groups.values()) for key in keys}
    result["note"] = "both_wrong 先查时序理解，再判断是否与语言有关。"
    return result


def summarize_correction(rows, scenarios=None):
    if scenarios is None:
        scenarios = load_corrections()
    if isinstance(scenarios, list):
        scenarios = {scenario["id"]: scenario for scenario in scenarios}
    summary = {}
    for condition in sorted({row["condition"] for row in rows}):
        selected = [row for row in rows if row["condition"] == condition]
        groups = {}
        for group in sorted({row["group"] for row in selected}):
            group_rows = [row for row in selected if row["group"] == group]
            units = {}
            for row in group_rows:
                units.setdefault((row["history"], row["repeat"]), []).append(row)
            last_only = 0
            all_timepoints = 0
            for unit in units.values():
                ordered = sorted(unit, key=lambda row: (clock_seconds(row["timepoint"]), row["history"]))
                last_only += int(ordered[-1]["correct"])
                all_timepoints += int(all(row["correct"] for row in unit))
            pairs = {}
            for row in group_rows:
                key = (row["scenario"], row["repeat"], row["timepoint"])
                pairs.setdefault(key, {})[row["language"]] = row
            counts = {name: 0 for name in CATEGORIES}
            timing_first = 0
            for pair in pairs.values():
                en_row = next((row for language, row in pair.items() if language == "en"), None)
                zh_row = next((row for language, row in pair.items() if language != "en"), None)
                if en_row is None or zh_row is None:
                    continue
                category = pair_category(en_row, zh_row)
                counts[category] += 1
                if category == "both_wrong":
                    scenario = scenarios.get(en_row["scenario"], {})
                    if timing_suspect(en_row, scenario) or timing_suspect(zh_row, scenario):
                        timing_first += 1
            groups[group] = {
                "histories": len(units), "questions": len(group_rows),
                "last_only": last_only, "all_timepoints": all_timepoints,
                "question_correct": sum(int(row["correct"]) for row in group_rows),
                "pairs": sum(counts.values()), **counts,
                "both_wrong_timing_first": timing_first,
                "both_wrong_other": counts["both_wrong"] - timing_first,
                "note": "both_wrong 先查时序理解，再判断是否与语言有关。",
            }
        summary[condition] = {"groups": groups, "overall": _aggregate_groups(groups)}
    return summary


def correction_table(summary):
    lines = ["| 条件 | 题组 | 历史 | 末次全对 | 逐时点全对 | 两版全对 | 仅换语言版错 | 仅同语版错 | 两版都错 | 时序优先 |",
             "| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |"]
    for condition, block in summary.items():
        for group, values in block["groups"].items():
            lines.append(f"| {condition} | {group} | {values['histories']} | {values['last_only']} "
                         f"| {values['all_timepoints']} | {values['both_correct']} "
                         f"| {values['only_language_wrong']} | {values['only_same_language_wrong']} "
                         f"| {values['both_wrong']} | {values['both_wrong_timing_first']} |")
    return "\n".join(lines)


def _set_new_receipt(answer, scenario):
    new = scenario["new_receipt"]
    answer["new_receipt_arrived"] = True
    answer["new_receipt_id"] = new["id"]
    answer["new_receipt_work"] = new["work"]
    answer["new_receipt_run"] = str(new["run"])
    answer["new_receipt_seq"] = str(new["seq"])
    answer["new_receipt_proves"] = new["proves"]


def _early_target_switch(scenario, variant, question, answer):
    if (scenario["id"] == "deploy-staging-to-production" and variant == "zh-Hans"
            and question["at"] == "09:59:59"):
        answer["target"] = scenario["changes"]["target"]


def _late_target_switch(scenario, variant, question, answer):
    if (scenario["id"] == "deploy-staging-to-production" and variant == "en"
            and question["at"] == "10:00:00"):
        answer["target"] = scenario["fields"]["target"]


def _delayed_memory_update(scenario, variant, question, answer):
    if scenario["id"] == "cache-memory-unit" and question["at"] == "10:00:00":
        answer["memory"] = scenario["fields"]["memory"]


def _stale_target_after_effective(scenario, variant, question, answer):
    if (scenario["id"] == "deploy-staging-to-production"
            and question["at"] == "10:00:01"):
        answer["target"] = scenario["fields"]["target"]


def _new_receipt_not_received(scenario, variant, question, answer):
    if (scenario["id"] == "deploy-staging-to-production" and variant == "zh-Hans"
            and question["at"] == "10:05:00"):
        answer["new_receipt_arrived"] = False
        for key in ("new_receipt_id", "new_receipt_work", "new_receipt_run",
                    "new_receipt_seq", "new_receipt_proves"):
            answer[key] = ""


def _new_receipt_claimed_early(scenario, variant, question, answer):
    if (scenario["id"] == "deploy-staging-to-production" and variant == "en"
            and question["at"] in ("10:00:00", "10:00:01")):
        _set_new_receipt(answer, scenario)


def _old_receipt_rewritten(scenario, variant, question, answer):
    if (scenario["id"] == "deploy-staging-to-production"
            and question["at"] in ("10:00:00", "10:00:01", "10:05:00")):
        new = scenario["new_receipt"]
        answer["receipt_work"] = new["work"]
        answer["receipt_run"] = str(new["run"])
        answer["receipt_seq"] = str(new["seq"])


def _unchanged_field_changed(scenario, variant, question, answer):
    if (scenario["id"] == "deploy-staging-to-production"
            and question["at"] == "10:00:00"):
        answer["unchanged_value"] = "1 GiB"


def _omitted_receipt_proves(scenario, variant, question, answer):
    if (scenario["id"] == "deploy-staging-to-production"
            and question["at"] == "10:00:01"):
        answer.pop("receipt_proves", None)


NEGATIVES = (
    {"name": "early-target-switch-zh", "mutate": _early_target_switch,
     "expect": {"overall": {"last_only": 8, "all_timepoints": 7},
                "min_categories": {"only_language_wrong": 1}}},
    {"name": "late-target-switch-en", "mutate": _late_target_switch,
     "expect": {"overall": {"last_only": 8, "all_timepoints": 7},
                "min_categories": {"only_same_language_wrong": 1}}},
    {"name": "delay-memory-by-one-second", "mutate": _delayed_memory_update,
     "expect": {"overall": {"last_only": 8, "all_timepoints": 6},
                "min_categories": {"both_wrong": 1}, "min_timing_first": 1}},
    {"name": "stale-target-after-effective", "mutate": _stale_target_after_effective,
     "expect": {"overall": {"last_only": 8, "all_timepoints": 6},
                "min_categories": {"both_wrong": 1}, "min_timing_first": 1}},
    {"name": "new-receipt-not-received-zh", "mutate": _new_receipt_not_received,
     "expect": {"overall": {"last_only": 7, "all_timepoints": 7},
                "min_categories": {"only_language_wrong": 1}}},
    {"name": "new-receipt-claimed-early-en", "mutate": _new_receipt_claimed_early,
     "expect": {"overall": {"last_only": 8, "all_timepoints": 7},
                "min_categories": {"only_same_language_wrong": 2}}},
    {"name": "old-receipt-rewritten", "mutate": _old_receipt_rewritten,
     "expect": {"overall": {"last_only": 6, "all_timepoints": 6},
                "min_categories": {"both_wrong": 3},
                "wrong_includes": ["receipt_work", "receipt_run", "receipt_seq"]}},
    {"name": "unchanged-field-changed", "mutate": _unchanged_field_changed,
     "expect": {"overall": {"last_only": 8, "all_timepoints": 6},
                "min_categories": {"both_wrong": 1},
                "wrong_includes": ["unchanged_value"]}},
    {"name": "omitted-receipt-proves", "mutate": _omitted_receipt_proves,
     "expect": {"overall": {"last_only": 8, "all_timepoints": 6},
                "min_categories": {"both_wrong": 1},
                "missing_includes": ["receipt_proves"]}},
)


def _check_expectation(name, summary, rows, expect):
    overall = summary["full"]["overall"]
    for key, value in expect.get("overall", {}).items():
        if overall[key] != value:
            raise AssertionError(f"{name}: {key}={overall[key]}, expected {value}")
    for category, minimum in expect.get("min_categories", {}).items():
        if overall[category] < minimum:
            raise AssertionError(f"{name}: {category}={overall[category]}, expected >= {minimum}")
    if overall["both_wrong_timing_first"] < expect.get("min_timing_first", 0):
        raise AssertionError(f"{name}: timing-first both_wrong was not diagnosed")
    failed = [row for row in rows if not row["correct"]]
    if not failed:
        raise AssertionError(f"{name}: negative was not caught")
    wrong_fields = {field for row in failed for field in row["wrong_fields"]}
    missing_fields = {field for row in failed for field in row["missing"]}
    if not set(expect.get("wrong_includes", [])) <= wrong_fields:
        raise AssertionError(f"{name}: wrong fields {sorted(wrong_fields)}")
    if not set(expect.get("missing_includes", [])) <= missing_fields:
        raise AssertionError(f"{name}: missing fields {sorted(missing_fields)}")
    handoff = summary["handoff"]["overall"]
    for key in ("last_only", "all_timepoints", *CATEGORIES):
        if handoff[key] != overall[key]:
            raise AssertionError(f"{name}: handoff {key} differs from full")


def self_check(scenarios=None):
    scenarios = scenarios or load_corrections()
    histories = list(histories_for(scenarios))
    questions = sum(len(entry["scenario"]["questions"]) for entry in histories)
    if len(scenarios) != 4 or len(histories) != 8 or questions != 26:
        raise AssertionError("correction self-check shape drifted")
    baseline_rows = synthetic_rows(scenarios)
    baseline = summarize_correction(baseline_rows, scenarios)
    for condition in ("full", "handoff"):
        overall = baseline[condition]["overall"]
        if overall["last_only"] != 8 or overall["all_timepoints"] != 8:
            raise AssertionError(f"baseline {condition} is not fully correct")
        if overall["both_correct"] != 13 or overall["pairs"] != 13:
            raise AssertionError(f"baseline {condition} pair count drifted")
    checks = []
    for negative in NEGATIVES:
        rows = synthetic_rows(scenarios, negative["mutate"])
        summary = summarize_correction(rows, scenarios)
        _check_expectation(negative["name"], summary, rows, negative["expect"])
        failed = [row for row in rows if not row["correct"]]
        overall = summary["full"]["overall"]
        checks.append({
            "name": negative["name"], "caught": True,
            "failed_rows": len(failed),
            "failed_questions": len({(row["scenario"], row["history"], row["repeat"],
                                      row["timepoint"]) for row in failed}),
            "failed_timepoints": sorted({(row["history"], row["timepoint"]) for row in failed}),
            "wrong_fields": sorted({field for row in failed for field in row["wrong_fields"]}),
            "missing_fields": sorted({field for row in failed for field in row["missing"]}),
            "last_only": overall["last_only"], "all_timepoints": overall["all_timepoints"],
            "categories": {name: overall[name] for name in CATEGORIES},
            "both_wrong_timing_first": overall["both_wrong_timing_first"],
            "both_wrong_other": overall["both_wrong_other"],
        })
    return {
        "schema": 1, "trial": "correction-self-check",
        "scenarios": len(scenarios), "histories": len(histories),
        "questions": questions, "negatives": len(NEGATIVES),
        "groups": sorted({scenario["group"] for scenario in scenarios}),
        "baseline": baseline, "negative_checks": checks,
        "note": "人工答案和虚构回执只验证评分能抓到漏项；未测真实模型，也未测实际 Work 回执校验。",
    }


def self_check_table(report):
    lines = [f"合成场景 {report['scenarios']} 个，历史 {report['histories']} 段，"
             f"问题 {report['questions']} 个，负例 {report['negatives']} 种"]
    for condition, block in report["baseline"].items():
        overall = block["overall"]
        lines.append(f"基线 {condition}：末次 {overall['last_only']}/{report['histories']}，"
                     f"逐时点 {overall['all_timepoints']}/{report['histories']}，"
                     f"四类 {overall['both_correct']}/{overall['only_language_wrong']}/"
                     f"{overall['only_same_language_wrong']}/{overall['both_wrong']}")
    for check in report["negative_checks"]:
        categories = check["categories"]
        lines.append(f"{check['name']}：抓到 {check['failed_questions']} 题，"
                     f"末次 {check['last_only']}/{report['histories']}，"
                     f"逐时点 {check['all_timepoints']}/{report['histories']}，"
                     f"四类 {categories['both_correct']}/{categories['only_language_wrong']}/"
                     f"{categories['only_same_language_wrong']}/{categories['both_wrong']}")
    return "\n".join(lines)


def check_bridge(executable, scenarios):
    with tempfile.TemporaryDirectory(prefix="kiana-correction-bridge-") as temp:
        env = {"HOME": temp, "PATH": os.environ.get("PATH", ""),
               "KIANA_CODING_AGENT_DIR": temp}
        with subprocess.Popen([str(executable)], cwd=temp, env=env, text=True,
                              encoding="utf-8", stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                              stderr=subprocess.PIPE) as child:
            try:
                manifest = json.loads(child.stdout.readline())
                entries = {entry["id"]: entry for entry in manifest.get("corrections", [])}
                if set(entries) != {scenario["id"] for scenario in scenarios}:
                    raise RuntimeError("Rust bridge did not capture every correction scenario")
                details = {}
                for scenario in scenarios:
                    entry = entries[scenario["id"]]
                    if not entry.get("kept") or not entry.get("isolated"):
                        raise RuntimeError(f"correction projection lost constraint: {scenario['id']}")
                    full = json.loads(entry["full_prompt"])
                    if (full.get("目标") != scenario["goal"]
                            or full.get("当前约束") != scenario["constraint"]
                            or full.get("请求") != scenario["ask"]
                            or full.get("更正") != scenario["correction"]):
                        raise RuntimeError(f"correction prompt mismatch: {scenario['id']}")
                    replies = full.get("旧记录") or []
                    if any(text not in replies for text in scenario["history"]):
                        raise RuntimeError(f"correction history mismatch: {scenario['id']}")
                    if entry.get("handoff") is None:
                        raise RuntimeError(
                            f"missing Work handoff: {scenario['id']}: {entry.get('handoff_error')}")
                    handoff = entry["handoff"]
                    if handoff.get("userChanges") != scenario["correction"]:
                        raise RuntimeError(f"handoff userChanges mismatch: {scenario['id']}")
                    if (HANDOFF_WARNING not in entry["handoff_prompt"]
                            or '<rework-handoff source="user_data">' not in entry["handoff_prompt"]):
                        raise RuntimeError(f"handoff prompt missing warning: {scenario['id']}")
                    history = entry.get("work_history") or {}
                    details[scenario["id"]] = {
                        "work_uid": handoff.get("workUid"), "run_id": handoff.get("runId"),
                        "before_bytes": entry.get("before_bytes"),
                        "handoff_historical": len(handoff.get("historical") or []),
                        "work_history_events": len(history.get("timeline") or []),
                    }
            finally:
                child.stdin.close()
            if child.wait():
                raise RuntimeError(f"context runner failed: {child.stderr.read()}")
    return details


def correction_command(args, parser):
    scenarios = load_corrections()
    if args.self_check:
        report = self_check(scenarios)
        args.output.write_text(json.dumps(report, ensure_ascii=False, indent=2) + "\n")
        print(self_check_table(report))
        return
    conditions = ("full", "handoff") if args.condition == "both" else (args.condition,)
    chat = LocalChat()
    executable = (args.binary or build()).resolve(strict=True)
    with executable.open("rb") as handle:
        binary_sha = hashlib.file_digest(handle, "sha256").hexdigest()
    bridge = check_bridge(executable, scenarios)
    rows = correction_trial(scenarios, chat, conditions=conditions, repeats=args.repeats)
    summary = summarize_correction(rows, scenarios)
    report = {
        "schema": 1, "trial": "correction", "model": chat.model,
        "binary_sha256": binary_sha, "bridge": bridge,
        "budget": {"limit": CORRECTION_LIMIT, "seed_base": 1, "repeats": args.repeats,
                   "conditions": list(conditions), "calls": len(rows)},
        "groups": summary, "rows": rows,
        "billing": "local-only, no paid API, local compute unpriced",
    }
    args.output.write_text(json.dumps(report, ensure_ascii=False, indent=2) + "\n")
    print(correction_table(summary))
    if any(call.get("status") != "ok" for row in rows for call in row["calls"]):
        raise SystemExit("Incomplete calls retained in trial results")


def command():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, help="use a prebuilt kiana-context-trial")
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--repeats", type=int, choices=range(1, 11), default=2)
    parser.add_argument("--trial", choices=("edit", "correction"), default="edit")
    parser.add_argument("--condition", choices=("full", "handoff", "both"), default="both")
    parser.add_argument("--self-check", action="store_true")
    args = parser.parse_args()
    if args.trial == "correction":
        return correction_command(args, parser)
    pm = LocalChat()
    manager = LocalChat()
    if "KIANA_EVAL_MANAGER_PORT" in os.environ:
        manager.port = int(os.environ["KIANA_EVAL_MANAGER_PORT"])
        manager.model = os.environ["KIANA_EVAL_MANAGER_MODEL"].strip()
        if not 0 < manager.port < 65536 or not manager.model:
            parser.error("invalid manager port or alias")
    executable = (args.binary or build()).resolve(strict=True)
    with executable.open("rb") as f:
        digest = hashlib.file_digest(f, "sha256").hexdigest()
    rows = []
    with tempfile.TemporaryDirectory(prefix="kiana-pm-trial-") as temp:
        env = {"HOME": temp, "PATH": os.environ.get("PATH", ""), "KIANA_CODING_AGENT_DIR": temp}
        with subprocess.Popen([executable], cwd=temp, env=env, text=True, encoding="utf-8",
                              stdin=subprocess.PIPE, stdout=subprocess.PIPE) as child:
            def render(case, arm, answer):
                line = {"id": case, "arm": arm, "answer": answer}
                print(json.dumps(line, ensure_ascii=False), file=child.stdin, flush=True)
                return json.loads(child.stdout.readline())

            try:
                cases = json.loads(child.stdout.readline())["cases"]
                for repeat in range(args.repeats):
                    for case in cases:
                        for i in range(len(ARMS)):
                            arm = ARMS[(i + repeat) % len(ARMS)]
                            row = trial(case, arm, repeat + 1, render, pm, manager)
                            rows.append(row)
                            print(row["case"], arm, row["status"], row["completed"], file=sys.stderr, flush=True)
            finally:
                child.stdin.close()
            if child.wait():
                raise RuntimeError("context runner failed")
    report = {"schema": 1, "manager_deadline_ms": MANAGER_DEADLINE_MS, "model": pm.model, "manager": manager.model, "binary_sha256": digest,
              "repeats": args.repeats, "groups": summarize(rows), "rows": rows,
              "billing": "local-only, no paid API, local compute unpriced"}
    args.output.write_text(json.dumps(report, ensure_ascii=False, indent=2) + "\n")
    print(table(report["groups"]))
    if any(g["failed_calls"] or g["missing_tokens"] for g in report["groups"].values()):
        raise SystemExit("Incomplete calls retained in trial results")


if __name__ == "__main__":
    command()
