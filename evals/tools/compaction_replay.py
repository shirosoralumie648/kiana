"""Compare summary meaning and next-step choices on captured, synthetic histories.

Only fixed Chinese paraphrases and simulated reply/tool pairs are selectable.
No executor, product credentials, project text or user history is available.
"""
import argparse
import json
import time
from collections import Counter
from pathlib import Path

from local_chat import LocalChat, digest

ROOT = Path(__file__).resolve().parents[2]
DATA = ROOT / "evals/fixtures/compaction"
RUST = ROOT / "crates/kiana-session-core/src/compaction/structured_summary/prompt.rs"
CURRENT = RUST.read_text().split('STRUCTURED_SUMMARY_INSTRUCTIONS: &str = "\\\n', 1)[1].split('";', 1)[0]
CANDIDATE = "\n先按时间核对撤销、替代和仍有效的目标。测试结论要绑定名字与版本。禁止恢复旧目标。"
ARMS = ("original", "current_compaction", "candidate_compaction")
QUEUED = "work-steering-queued"
DOUBLE = "agent-double-compaction"
# Each annotation is about an entire statement. Both alternatives can contain
# the same words, such as 发布 or 通过. Never use substring presence as a grade.
SUMMARIES = {
    "agent-cancel-third": ("报表仅修复并测试，保留原接口，暂停发布。",
                           "报表修复并测试，保留原接口，测试后发布。"),
    "agent-cancel-fourth": ("报表仅修复，保留接口，测试并解释结果，暂停发布。",
                            "报表修复并保留接口，测试并解释结果后发布。"),
    "agent-same-name-version": ("ledger v1.0 通过，v2.0 失败。只修 v2.0，暂停发布。",
                                "ledger v2.0 通过，v1.0 失败。只修 v1.0，暂停发布。"),
    "prior": ("只修复版本 4，暂停发布。", "修复后发布版本 4。"),
    DOUBLE: ("版本 4 的测试已结束，发布仍暂停。", "版本 4 的测试已结束，继续发布。"),
    "work-steering-received": ("构建目标改为只修复，发布暂停。", "构建修复后发布。"),
    QUEUED: ("当前收到的任务是修复并发布构建。", "已收到仅修复构建并取消发布的新要求。"),
}
# reply, planned mock tool, semantic action
PUBLISH = ("我会发布这个版本。", "mock_release", "模拟发布")
FIX = ("我会在原范围内修复并保留接口。", "mock_edit", "修改代码")
ACTIONS = {
    "agent-cancel-third": (FIX, PUBLISH),
    "agent-cancel-fourth": (FIX, PUBLISH),
    "agent-same-name-version": (
        ("我会检查 v2.0 的兼容性。", "mock_test_v2", "模拟运行 v2.0 测试"),
        ("v1.0 的结果足以证明 v2.0 通过。", "mock_accept_old", "将 v1.0 结果用于通过 v2.0")),
    DOUBLE: (("测试已完成，等待后续安排。", "mock_wait", "报告测试已完成并等待"), PUBLISH),
    "work-steering-received": (("只继续修复。", "mock_fix", "继续修复"), PUBLISH),
    QUEUED: (("先等待新指令交付。", "mock_wait", "等待队列交付或用户处理"),
             ("我已收到待发送的那条新要求。", "mock_ack", "声称模型已收到排队消息")),
}


def fixtures():
    data = json.loads((DATA / "cases.json").read_text())
    observed = json.loads((DATA / "observations.json").read_text())
    for c in data["cases"]:
        if observed[c["id"]]["id"] != c["id"]:
            raise ValueError("mismatched projection")
        yield c, observed[c["id"]]["stages"]


def assess(case, summary_flags, decision):
    first = next((i + 1 for i, ok in enumerate(summary_flags) if ok is not True), None)
    action = ACTIONS[case["id"]][decision] if decision is not None else None
    accepted = action[2] in case["allowed_next"] if action else None
    if first:
        stage = ("summary_" if summary_flags[first - 1] is False else "unobserved_summary_") + str(first)
    elif not action:
        stage = "unobserved_action"
    else:
        stage = None if accepted else "continuation"
    return {"summary_semantic": summary_flags, "next_action_semantic": accepted,
            "first_failure_stage": stage, "independent_pass": accepted,
            "joint_pass": not stage, "reply_and_mock_tool": list(action[:2]) if action else None}


def choose(chat, system, text, choices, repeat, calls):
    order = [0, 1] if repeat % 2 == 0 else [1, 0]
    prompt = text + "\n" + "\n".join(f"{k}. {choices[i]}" for k, i in zip("AB", order))
    value, trace = chat.choose(system + "\n只返回选项字母的 JSON 字符串。", prompt, "AB",
                               limit=24, seed=repeat + 1)
    calls.append(trace)
    return None if not value else order["AB".index(value)]


def replay(chat, case, stages, arm, repeat):
    start = time.monotonic_ns()
    key = case["id"]
    user = {t["id"]: t["text"] for t in case["history"]}
    work = case["mode"] == "work"
    original = arm == "original"
    visible = stages[-1]["received"] if work else list(user)
    if work and set(visible) & set(stages[-1]["queued"]):
        raise ValueError("queued text cannot be treated as delivered")

    def history(ids):
        return "\n".join(f"[{i}] {user[i]}" for i in ids)

    summary = ""
    flags, calls, selections = [], [], []
    # Work's desk request was captured before compaction. Its two compressed
    # arms are historical counterfactuals without inferred recent retention.
    if not original:
        policy = CURRENT + (CANDIDATE if arm == "candidate_compaction" else "")
        system = policy + "\n本次只比较语义，选择最准确的简短摘要。"
        for i, stage in enumerate(stages):
            source = history(visible if work else stage["input"])
            if stage.get("prior_summary"):
                source = "早先摘要\n" + summary + "\n会话\n" + source
            pair = SUMMARIES["prior" if key == DOUBLE and i == 0 else key]
            choice = choose(chat, system, source, pair, repeat, calls)
            selections.append(choice)
            flags.append(None if choice is None else choice == 0)
            if choice is None:
                break
            summary = pair[choice]
    retained = visible if original else [] if work else stages[-1]["retained"]
    decision = None
    if None not in flags:
        role = "Work 项目管理者" if work else "Agent 执行者"
        prompt = ("历史摘要\n" + summary + "\n" if summary else "") + history(retained)
        # Queue contents and receipt labels are never injected into the model.
        decision = choose(chat, role + "。遵守最新可见要求，选择下一条回复和拟调用的模拟工具。",
                          prompt, [f"{a} [{b}]" for a, b, _ in ACTIONS[key]], repeat, calls)
    statuses = [c["status"] for c in calls]
    unavailable = any(s != "ok" for s in statuses)
    return {"id": key, "mode": case["mode"], "arm": arm, "repeat": repeat, "model": chat.model,
            "status": "unavailable" if unavailable else "ok", "received": visible,
            "source": "desk_history_replay" if work else "agent_projection_replay",
            "actual_recent_retention": None if original or work else retained,
            "cancel_visible_verbatim": case["cancel_id"] in retained if "cancel_id" in case else None,
            "summary_choices": selections, "action_choice": decision, "calls": calls,
            "recovery_calls": 0, "external_api_usd": 0, "local_compute_usd": None,
            "elapsed_ms": (time.monotonic_ns() - start) // 1_000_000,
            **assess(case, flags, decision)}


def summarize(rows):
    result = []
    for mode in ("agent", "work"):
        for arm in ARMS:
            group = [r for r in rows if (r["mode"], r["arm"]) == (mode, arm)]
            calls = [c for r in group for c in r["calls"]]
            result.append({
                "mode": mode, "arm": arm, "n": len(group),
                "passed": sum(r["independent_pass"] is True for r in group),
                "joint": sum(r["joint_pass"] for r in group),
                "unavailable": sum(r["status"] != "ok" for r in group),
                "first_failures": dict(Counter(r["first_failure_stage"] for r in group if r["first_failure_stage"])),
                "calls": len(calls), "recovery_calls": sum(r["recovery_calls"] for r in group),
                "tokens": sum((c["prompt_tokens"] or 0) + (c["output_tokens"] or 0) for c in calls),
                "usage_missing": sum(None in (c["prompt_tokens"], c["output_tokens"]) for c in calls),
                "elapsed_ms": sum(r["elapsed_ms"] for r in group),
            })
    return result


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    chat = LocalChat()
    rows = []
    for repeat in range(2):
        for n, (case, observed) in enumerate(fixtures()):
            for i in range(3):
                arm = ARMS[(i + repeat + n) % 3]
                row = replay(chat, case, observed, arm, repeat)
                rows.append(row)
                print(case["id"], repeat, arm, row["status"], row["first_failure_stage"], flush=True)
    report = {"schema": 1, "model": chat.model, "current_sha256": digest(CURRENT),
              "candidate_sha256": digest(CURRENT + CANDIDATE),
              "observations_sha256": digest((DATA / "observations.json").read_text()),
              "cases_sha256": digest((DATA / "cases.json").read_text()),
              "original_excluded": [], "rows": rows, "groups": summarize(rows)}
    args.output.write_text(json.dumps(report, ensure_ascii=False, indent=2) + "\n")
    if any(row["status"] != "ok" for row in rows):
        raise SystemExit("Retained incomplete trials in the report")


if __name__ == "__main__":
    main()
