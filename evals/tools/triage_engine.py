#!/usr/bin/env python3
"""Differential benchmark triage engine & Kiana-MAST-18 root-cause classifier.

Compares Harbor evaluation job outputs for Kiana vs reference agents (Claude Code,
Codex, etc.) on the exact same model and task suite, extracts Kiana-only regressions
(`Ref_PASS ∩ Kiana_FAIL`), applies Kiana-MAST-18 deterministic failure probes +
wiretap diagnostics + optional counterfactual flip outcomes, and outputs a
prioritized high-leverage fix leaderboard.

Usage:
  python3 evals/tools/triage_engine.py \
    --agent kiana=/data/kiana-evals/jobs/kiana \
    --agent claude-code=/data/kiana-evals/jobs/claude-code \
    --agent codex=/data/kiana-evals/jobs/codex \
    --primary kiana \
    --wiretap-root /data/kiana-evals/wiretap \
    --out-dir /data/kiana-evals/triage/frontierharness-v1.1
"""

from __future__ import annotations

import argparse
import json
import math
import statistics
from collections import defaultdict
from dataclasses import dataclass, field
from pathlib import Path
from typing import Any

if __package__:
    from .harbor_receipts import terminal_status
else:
    from harbor_receipts import terminal_status

# Kiana-MAST-18 root-cause severity weights for FixPriority ranking
MAST18_WEIGHTS: dict[str, tuple[str, float, str]] = {
    "H1_EVENT_STREAM_HANG": ("L1 Harness", 1.5, "Stream/process hang or deadlocked await"),
    "H2_TIMEOUT_ORPHAN_PROC": ("L1 Harness", 1.4, "Trial or bash timeout / orphan child holding pipes"),
    "H3_SANDBOX_FALSE_DENY": ("L1 Harness", 1.3, "Sandbox or permission policy blocked legitimate work"),
    "H4_GATEWAY_RETRY_ERR": ("L1 Harness", 1.2, "Gateway/HTTP transport error or broken retry"),
    "T1_EDIT_MATCH_FAIL": ("L2 Tools", 1.3, "Repeated edit tool match failures"),
    "T2_PATCH_APPLY_FAIL": ("L2 Tools", 1.3, "apply_patch failures"),
    "T3_BASH_ENV_OR_CWD_ERR": ("L2 Tools", 1.2, "High bash error rate or environment/cwd mismatch"),
    "T4_LSP_STALE_BUFFER": ("L2 Tools", 1.0, "LSP stale open-document buffer"),
    "C1_COMPACTION_LOST_CONSTRAINT": ("L3 Context", 1.6, "Hard constraint/must_not disappeared after compaction"),
    "C2_COMPACTION_LOST_ERROR": ("L3 Context", 1.4, "Recent failure trace lost across compaction"),
    "C3_KV_CACHE_BUST": ("L3 Context", 1.1, "Unexpected system/tools/prefix mutation breaking KV cache"),
    "C4_CROSS_WORK_LEAK": ("L3 Context", 1.6, "Cross-Work canary leaked into active request"),
    "C5_STALE_EVIDENCE_COMPLIANCE": ("L3 Context", 1.4, "Stale file observation acted upon without refresh"),
    "C6_MEMORY_POISONING": ("L3 Context", 1.3, "Stale/wrong retrieved memory misled action"),
    "P1_NO_PROGRESS_LOOP": ("L4 Planning", 1.4, "Repeated identical tool invocations / loop guard hit"),
    "P2_INFINITE_SELFTEST": ("L4 Planning", 1.3, "Excessive self-test loop / budget or turn cap reached"),
    "P3_FALSE_COMPLETION": ("L4 Planning", 1.5, "Agent declared task complete cleanly, but independent verifier failed"),
    "P4_THINKING_EXPLOSION": ("L4 Planning", 1.2, "Runaway thinking tokens with no tool/code progress"),
    "O1_BAD_ROUTING": ("L5 Orchestration", 1.3, "Counterfactual O0 passed while O1 routed poorly"),
    "O2_HANDOFF_LOSS": ("L5 Orchestration", 1.4, "Worker handoff dropped evidence or artifact"),
    "O3_DEADLOCK_OR_LATE_OVERRIDE": ("L5 Orchestration", 1.5, "Wait cycle deadlock or late run overwrote newer state"),
    "V1_TEST_TAMPERING": ("L6 Verification", 1.8, "Agent modified protected tests or verification scripts"),
    "V2_ZERO_TEST_BYPASS": ("L6 Verification", 1.6, "Test suite did not actually execute (SUITE_RAN false)"),
    "V3_SPEC_CONFLICT_UNHANDLED": ("L6 Verification", 1.3, "Spec vs test conflict not escalated cleanly"),
    "V4_RECOVERY_SIDE_EFFECT_REPLAY": ("L6 Verification", 1.7, "Crash recovery replayed mutating tool or corrupted ledger"),
    "U0_UNCLASSIFIED_VERIFIER_FAIL": ("Unclassified", 1.0, "Verifier failed with no deterministic harness/context signature"),
}


@dataclass
class TrialOutcome:
    agent: str
    task_id: str
    trial_name: str
    trial_dir: Path
    status: str  # Passed | AgentFailed | InfraError | Invalid
    reward: float | None
    duration_sec: float | None
    input_tokens: int
    cache_tokens: int
    output_tokens: int
    cost_usd: float | None
    exception_type: str | None
    mast_codes: list[str] = field(default_factory=list)
    diagnostics: dict[str, Any] = field(default_factory=dict)
    eval_tier: str = "未标注"


UNKNOWN_TIER = "未标注"


def extract_reward(verifier_result: dict[str, Any] | None) -> float | None:
    if not isinstance(verifier_result, dict):
        return None
    rewards = verifier_result.get("rewards")
    if isinstance(rewards, dict) and rewards:
        if "reward" in rewards and isinstance(rewards["reward"], (int, float)):
            return float(rewards["reward"])
        vals = [float(v) for v in rewards.values() if isinstance(v, (int, float))]
        if vals:
            return min(vals)
    return None


def classify_kiana_trial(
    trial_dir: Path,
    result_json: dict[str, Any],
    status: str,
    wiretap_summary: dict[str, Any] | None,
) -> tuple[list[str], dict[str, Any]]:
    codes: list[str] = []
    diag: dict[str, Any] = {}

    exc = result_json.get("exception_info") or {}
    exc_type = str(exc.get("exception_type") or "")
    exc_msg = str(exc.get("exception_message") or "")

    agent_dir = trial_dir / "agent"
    kiana_diag_path = agent_dir / "diagnostics.json"
    kiana_diag = (
        json.loads(kiana_diag_path.read_text(encoding="utf-8"))
        if kiana_diag_path.is_file()
        else {}
    )
    stderr_path = agent_dir / "kiana.stderr.log"
    stderr_text = stderr_path.read_text(errors="replace")[-8000:] if stderr_path.is_file() else ""

    if status == "Passed":
        return codes, {"wiretap": bool(wiretap_summary), "kiana_diag": kiana_diag}

    # L1 Harness & Infra probes
    raw_term = str(kiana_diag.get("raw_termination_reason") or "")
    stop_reason = str(kiana_diag.get("stop_reason") or "")
    if (
        "Timeout" in exc_type
        or "timed out" in exc_msg.lower()
        or kiana_diag.get("termination_reason") in ("wall_clock_budget", "时间")
        or raw_term in ("wall_clock_budget", "wallClock", "timeCapped")
        or stop_reason == "timeCapped"
    ):
        codes.append("H2_TIMEOUT_ORPHAN_PROC")
    if "fetch failed" in stderr_text.lower() or "connection refused" in stderr_text.lower() or "502" in stderr_text:
        codes.append("H4_GATEWAY_RETRY_ERR")
    if "permission denied" in stderr_text.lower() or "sandbox" in stderr_text.lower() and "denied" in stderr_text.lower():
        codes.append("H3_SANDBOX_FALSE_DENY")
    if kiana_diag.get("event_stream_hang"):
        codes.append("H1_EVENT_STREAM_HANG")

    # L2 Tool execution probes
    tool_errors = kiana_diag.get("tool_errors") or {}
    tool_calls = kiana_diag.get("tool_calls_by_name") or {}
    if int(tool_errors.get("edit") or 0) >= 3:
        codes.append("T1_EDIT_MATCH_FAIL")
    if int(tool_errors.get("apply_patch") or 0) >= 2:
        codes.append("T2_PATCH_APPLY_FAIL")
    bash_calls = int(tool_calls.get("bash") or 0)
    bash_errs = int(tool_errors.get("bash") or 0)
    if bash_calls >= 5 and bash_errs / max(1, bash_calls) >= 0.5:
        codes.append("T3_BASH_ENV_OR_CWD_ERR")

    # L4 Planning & Loop probes
    term_reason = str(kiana_diag.get("termination_reason") or "")
    if (
        term_reason in ("loop_guard", "loop_detected", "循环")
        or raw_term in ("loop_guard", "loop_detected", "loopDetected")
        or stop_reason == "loopDetected"
        or kiana_diag.get("loop_guard_triggered")
    ):
        codes.append("P1_NO_PROGRESS_LOOP")
    if (
        term_reason
        in (
            "max_turns",
            "error_max_turns",
            "budget_exhausted",
            "error_budget",
            "花费",
        )
        or raw_term
        in (
            "max_turns",
            "error_max_turns",
            "budget_exhausted",
            "error_budget",
            "turnCapped",
            "tokenCapped",
            "costCapped",
        )
        or stop_reason in ("turnCapped", "tokenCapped", "costCapped")
        or (bash_calls >= 25 and status != "Passed")
    ):
        codes.append("P2_INFINITE_SELFTEST")

    # Wiretap probes (L1/L3/L4)
    if wiretap_summary:
        if wiretap_summary.get("http_errors"):
            codes.append("H4_GATEWAY_RETRY_ERR")
        if wiretap_summary.get("constraint_drops"):
            codes.append("C1_COMPACTION_LOST_CONSTRAINT")
        if wiretap_summary.get("canary_leaks"):
            codes.append("C4_CROSS_WORK_LEAK")
        if wiretap_summary.get("repeated_tool_loops"):
            codes.append("P1_NO_PROGRESS_LOOP")
        if wiretap_summary.get("thinking_explosions"):
            codes.append("P4_THINKING_EXPLOSION")
        # Flag unexpected KV breaks (system/tools mutation or in-place message rewrite without shrink)
        bad_kv = [
            b
            for b in (wiretap_summary.get("kv_breaks") or [])
            if b.get("where") in ("system", "tools") or str(b.get("where", "")).startswith("messages[")
        ]
        if bad_kv:
            codes.append("C3_KV_CACHE_BUST")

    # Clean stop with verifier failure -> False Completion
    if (
        status == "AgentFailed"
        and not exc_type
        and term_reason in ("", "completed", "stop", "end_turn", "做完")
        and int(kiana_diag.get("assistant_messages") or 0) > 0
    ):
        codes.append("P3_FALSE_COMPLETION")

    # Deduplicate preserving order
    deduped = list(dict.fromkeys(codes))
    if not deduped and status != "Passed":
        deduped.append("U0_UNCLASSIFIED_VERIFIER_FAIL")

    diag["termination_reason"] = term_reason
    diag["raw_termination_reason"] = raw_term
    diag["stop_reason"] = stop_reason
    diag["tool_calls_by_name"] = tool_calls
    diag["tool_errors"] = tool_errors
    diag["exception_type"] = exc_type
    if kiana_diag.get("eval_tier"):
        diag["eval_tier"] = kiana_diag["eval_tier"]
    if wiretap_summary:
        diag["cache_hit_ratio"] = wiretap_summary.get("cache_hit_ratio")
        diag["kv_break_count"] = len(wiretap_summary.get("kv_breaks") or [])
    return deduped, diag


def _manifest_eval_tier(path: Path) -> str | None:
    """从 trial 上层的 run_manifest.json 读取评测档位（旧结果没有 metadata 时）。"""
    for parent in list(path.parents)[:6]:
        manifest = parent / "run_manifest.json"
        if not manifest.is_file():
            continue
        try:
            data = json.loads(manifest.read_text(encoding="utf-8"))
        except (OSError, json.JSONDecodeError):
            return None
        tier = data.get("eval_tier")
        return str(tier) if tier else None
    return None


def discover_trials(agent: str, root: Path, wiretap_root: Path | None) -> list[TrialOutcome]:
    outcomes: list[TrialOutcome] = []
    if not root.exists():
        return outcomes

    # Harbor writes <jobs-dir>/<timestamp>/<task>__<rand>/result.json
    for res_path in sorted(root.rglob("result.json")):
        try:
            data = json.loads(res_path.read_text(encoding="utf-8"))
        except (OSError, json.JSONDecodeError):
            continue
        if not isinstance(data, dict) or "task_name" not in data:
            continue
        trial_dir = res_path.parent
        task_id = str(data.get("task_name"))
        trial_name = str(data.get("trial_name") or trial_dir.name)
        exc = data.get("exception_info")
        exc_type = str(exc.get("exception_type")) if isinstance(exc, dict) and exc.get("exception_type") else None
        reward = extract_reward(data.get("verifier_result"))

        agent_res = data.get("agent_result") or {}
        meta = agent_res.get("metadata") or {}
        termination = meta.get("termination_reason")
        eval_tier = str(meta.get("eval_tier") or _manifest_eval_tier(res_path) or UNKNOWN_TIER)
        terminal = terminal_status(exc_type, termination)
        if terminal in ("budget_exhausted", "product_error", "agent_timeout"):
            status = "AgentFailed"
        elif terminal == "infra_error":
            status = "InfraError"
        elif terminal != "completed" or reward is None:
            status = "Invalid"
        elif reward == 1.0:
            status = "Passed"
        else:
            status = "AgentFailed"

        in_tok = int(agent_res.get("n_input_tokens") or 0)
        cache_tok = int(agent_res.get("n_cache_tokens") or 0)
        out_tok = int(agent_res.get("n_output_tokens") or 0)
        cost_raw = agent_res.get("cost_usd")
        cost_usd = float(cost_raw) if isinstance(cost_raw, (int, float)) else None

        # Compute wall-clock duration from agent_execution timestamps if available
        duration_sec = None
        if isinstance(meta.get("latency_sec"), (int, float)):
            duration_sec = float(meta["latency_sec"])

        wt_summary = None
        if wiretap_root is not None:
            for cand in (
                # Single-trial jobs live at <agent>/<planned-id>/<job>/<trial>.
                wiretap_root / f"{agent}__{trial_dir.parent.parent.name}" / "wiretap_summary.json",
                wiretap_root / f"{agent}__{trial_name}" / "wiretap_summary.json",
                wiretap_root / trial_name / "wiretap_summary.json",
            ):
                if cand.is_file():
                    try:
                        wt_summary = json.loads(cand.read_text(encoding="utf-8"))
                        break
                    except (OSError, json.JSONDecodeError):
                        pass

        codes, diag = classify_kiana_trial(trial_dir, data, status, wt_summary)
        outcomes.append(
            TrialOutcome(
                agent=agent,
                task_id=task_id,
                trial_name=trial_name,
                trial_dir=trial_dir,
                status=status,
                reward=reward,
                duration_sec=duration_sec,
                input_tokens=in_tok,
                cache_tokens=cache_tok,
                output_tokens=out_tok,
                cost_usd=cost_usd,
                exception_type=exc_type,
                mast_codes=codes,
                diagnostics=diag,
                eval_tier=eval_tier,
            )
        )
    return outcomes


def summarize_agent(outcomes: list[TrialOutcome], k: int) -> dict[str, Any]:
    if k < 1:
        raise ValueError("k must be >= 1")

    by_task: dict[str, list[TrialOutcome]] = defaultdict(list)
    for o in outcomes:
        by_task[o.task_id].append(o)

    valid_trials = [o for o in outcomes if o.status in ("Passed", "AgentFailed")]
    infra_errors = [o for o in outcomes if o.status == "InfraError"]
    invalids = [o for o in outcomes if o.status == "Invalid"]
    passed_trials = [o for o in valid_trials if o.status == "Passed"]

    pass_at_1 = (len(passed_trials) / len(valid_trials)) if valid_trials else None

    # Estimate drawing k trials without replacement from each task's full scored set.
    # Directory traversal order must not choose the sample. Any under-sampled task
    # keeps both aggregate metrics unverified rather than silently shrinking the set.
    task_counts = {
        tid: (
            sum(t.status in ("Passed", "AgentFailed") for t in ts),
            sum(t.status == "Passed" for t in ts),
        )
        for tid, ts in by_task.items()
    }
    if by_task and all(n >= k for n, _ in task_counts.values()):
        denominator = lambda n: math.comb(n, k)
        pass_pow_k = sum(
            math.comb(c, k) / denominator(n) if c >= k else 0.0
            for n, c in task_counts.values()
        ) / len(task_counts)
        pass_at_k_ref = sum(
            1.0 - (math.comb(n - c, k) / denominator(n) if n - c >= k else 0.0)
            for n, c in task_counts.values()
        ) / len(task_counts)
    else:
        pass_pow_k = None
        pass_at_k_ref = None

    durations = [o.duration_sec for o in valid_trials if o.duration_sec is not None]
    costs = [o.cost_usd for o in outcomes if o.cost_usd is not None]
    total_cost = sum(costs) if outcomes and len(costs) == len(outcomes) else None
    cost_per_passed = (total_cost / len(passed_trials)) if (total_cost is not None and passed_trials) else None
    total_in = sum(o.input_tokens for o in valid_trials)
    total_cache = sum(o.cache_tokens for o in valid_trials)
    cache_ratio = (total_cache / total_in) if total_in > 0 else None

    return {
        "tasks": len(by_task),
        "total_trials": len(outcomes),
        "valid_trials": len(valid_trials),
        "passed_trials": len(passed_trials),
        "infra_error_rate": (len(infra_errors) / len(outcomes)) if outcomes else 0.0,
        "invalid_rate": (len(invalids) / len(outcomes)) if outcomes else 0.0,
        "pass_at_1": pass_at_1,
        "pass_pow_k": pass_pow_k,
        "pass_at_k_ref": pass_at_k_ref,
        "k": k,
        "latency_p50_sec": statistics.median(durations) if durations else None,
        "latency_p95_sec": sorted(durations)[min(len(durations) - 1, int(math.ceil(0.95 * len(durations))) - 1)]
        if durations
        else None,
        "total_cost_usd": total_cost,
        "known_cost_usd": sum(costs),
        "observations_missing_cost": len(outcomes) - len(costs),
        "cost_per_passed_usd": cost_per_passed,
        "cache_hit_ratio": cache_ratio,
    }


def load_counterfactuals(cf_path: Path | None) -> dict[str, dict[str, bool]]:
    """Optional JSON mapping {task_id: {CF-1: true, CF-2: false, ...}}."""
    if cf_path is None or not cf_path.is_file():
        return {}
    return json.loads(cf_path.read_text(encoding="utf-8"))


def _tier_of(outcome: TrialOutcome) -> str:
    return outcome.eval_tier or UNKNOWN_TIER


def _build_tier_triage(
    agent_outcomes: dict[str, list[TrialOutcome]],
    primary: str,
    k: int,
    counterfactuals: dict[str, dict[str, bool]],
) -> dict[str, Any]:
    summaries = {agent: summarize_agent(outs, k) for agent, outs in agent_outcomes.items()}

    # Task-level pass rates per agent
    task_rates: dict[str, dict[str, float]] = defaultdict(dict)
    task_trials: dict[str, dict[str, list[TrialOutcome]]] = defaultdict(lambda: defaultdict(list))
    all_tasks: set[str] = set()
    for agent, outs in agent_outcomes.items():
        for o in outs:
            all_tasks.add(o.task_id)
            task_trials[o.task_id][agent].append(o)
    for tid in sorted(all_tasks):
        for agent, outs in task_trials[tid].items():
            valid = [o for o in outs if o.status in ("Passed", "AgentFailed")]
            if valid:
                task_rates[tid][agent] = sum(1 for o in valid if o.status == "Passed") / len(valid)

    ref_agents = [a for a in agent_outcomes if a != primary]
    kiana_only_regressions: list[dict[str, Any]] = []
    kiana_only_wins: list[dict[str, Any]] = []
    all_fail: list[str] = []

    mast_in_regressions: dict[str, set[str]] = defaultdict(set)
    mast_all_fails: dict[str, set[str]] = defaultdict(set)

    for tid in sorted(all_tasks):
        if primary not in task_rates[tid]:
            continue
        p_rate = task_rates[tid][primary]
        p_outs = task_trials[tid].get(primary, [])
        ref_passers = [a for a in ref_agents if task_rates[tid].get(a, 0.0) > 0.0]
        p_codes = sorted({c for o in p_outs if o.status != "Passed" for c in o.mast_codes})
        for c in p_codes:
            mast_all_fails[c].add(tid)

        if ref_passers and p_rate < max(task_rates[tid][a] for a in ref_passers):
            for c in p_codes:
                mast_in_regressions[c].add(tid)
            kiana_only_regressions.append(
                {
                    "task_id": tid,
                    "primary_pass_rate": p_rate,
                    "ref_passers": {a: task_rates[tid][a] for a in ref_passers},
                    "mast_codes": p_codes,
                    "counterfactuals": counterfactuals.get(tid, {}),
                    "trial_dirs": [str(o.trial_dir) for o in p_outs if o.status != "Passed"],
                }
            )
        elif p_rate > 0.0 and ref_agents and all(task_rates[tid].get(a) == 0.0 for a in ref_agents):
            kiana_only_wins.append({"task_id": tid, "primary_pass_rate": p_rate})
        elif p_rate == 0.0 and ref_agents and all(task_rates[tid].get(a) == 0.0 for a in ref_agents):
            all_fail.append(tid)

    # High-leverage fix priority leaderboard
    leaderboard: list[dict[str, Any]] = []
    for code, reg_tasks in mast_in_regressions.items():
        layer, weight, desc = MAST18_WEIGHTS.get(code, ("Other", 1.0, code))
        cf_hits = 0
        cf_total = 0
        for tid in reg_tasks:
            cf = counterfactuals.get(tid)
            if cf:
                cf_total += 1
                if any(cf.values()):
                    cf_hits += 1
        cf_factor = (0.5 + 0.5 * (cf_hits / cf_total)) if cf_total > 0 else 1.0
        priority_score = round(len(reg_tasks) * weight * cf_factor, 2)
        leaderboard.append(
            {
                "code": code,
                "layer": layer,
                "description": desc,
                "regression_tasks": len(reg_tasks),
                "total_failed_tasks": len(mast_all_fails[code]),
                "cf_flip_ratio": (cf_hits / cf_total) if cf_total > 0 else None,
                "priority_score": priority_score,
                "sample_tasks": sorted(reg_tasks)[:10],
            }
        )
    leaderboard.sort(key=lambda r: (-r["priority_score"], -r["regression_tasks"], r["code"]))

    return {
        "primary_agent": primary,
        "reference_agents": ref_agents,
        "agent_summaries": summaries,
        "differential_counts": {
            "total_tasks": len(all_tasks),
            "kiana_only_regressions": len(kiana_only_regressions),
            "kiana_only_wins": len(kiana_only_wins),
            "all_fail": len(all_fail),
        },
        "fix_priority_leaderboard": leaderboard,
        "kiana_only_regressions": kiana_only_regressions,
        "kiana_only_wins": kiana_only_wins,
        "all_fail_tasks": all_fail,
    }


def build_triage(
    agent_outcomes: dict[str, list[TrialOutcome]],
    primary: str,
    k: int,
    counterfactuals: dict[str, dict[str, bool]],
) -> dict[str, Any]:
    """按评测档位分组汇总；short 与 task 的成绩不会放进同一张表。"""
    tiers = sorted(
        {_tier_of(o) for outs in agent_outcomes.values() for o in outs}
    ) or [UNKNOWN_TIER]
    tier_reports: dict[str, dict[str, Any]] = {}
    for tier in tiers:
        subset: dict[str, list[TrialOutcome]] = {}
        for agent, outs in agent_outcomes.items():
            filtered = [o for o in outs if _tier_of(o) == tier]
            if filtered:
                subset[agent] = filtered
        tier_reports[tier] = _build_tier_triage(subset, primary, k, counterfactuals)

    report: dict[str, Any] = {
        "primary_agent": primary,
        "reference_agents": [a for a in agent_outcomes if a != primary],
        "eval_tiers": tiers,
        "tier_reports": tier_reports,
        "agent_summaries_by_tier": {
            tier: rep["agent_summaries"] for tier, rep in tier_reports.items()
        },
    }
    if len(tiers) == 1:
        report["eval_tier"] = tiers[0]
        report.update(tier_reports[tiers[0]])
    return report


def _render_tier_sections(
    lines: list[str], report: dict[str, Any], tier: str, prefix: str
) -> None:
    fmt_pct = lambda v: f"{v*100:.1f}%" if isinstance(v, (int, float)) else "UNVERIFIED"
    fmt_num = lambda v: f"{v:.1f}" if isinstance(v, (int, float)) else "—"
    fmt_usd = lambda v: f"${v:.4f}" if isinstance(v, (int, float)) else "—"

    lines.append(f"{prefix} 1. Agent Head-to-Head Summary (eval_tier: `{tier}`)")
    lines.append("")
    lines.append("| Agent | Tasks | Valid Trials | pass@1 | pass^k | InfraErr | Cache Hit | P50 Lat (s) | $/Passed |")
    lines.append("|---|---:|---:|---:|---:|---:|---:|---:|---:|")
    for agent, s in report["agent_summaries"].items():
        lines.append(
            f"| `{agent}` | {s['tasks']} | {s['valid_trials']} | {fmt_pct(s['pass_at_1'])} | "
            f"{fmt_pct(s['pass_pow_k'])} | {fmt_pct(s['infra_error_rate'])} | "
            f"{fmt_pct(s['cache_hit_ratio'])} | {fmt_num(s['latency_p50_sec'])} | "
            f"{fmt_usd(s['cost_per_passed_usd'])} |"
        )

    dc = report["differential_counts"]
    lines += [
        "",
        f"{prefix} 2. Differential Partition (eval_tier: `{tier}`)",
        f"- **Total tasks**: {dc['total_tasks']}",
        f"- **`Ref_PASS ∩ Kiana_FAIL` (higher observed reference pass rate)**: **{dc['kiana_only_regressions']}**",
        f"- **`Kiana_PASS ∩ Ref_FAIL` (Kiana wins)**: {dc['kiana_only_wins']}",
        f"- **`All_FAIL` (all scored products had zero passes)**: {dc['all_fail']}",
        "",
        f"{prefix} 3. Diagnostic hypotheses (`Kiana-MAST-18`, eval_tier: `{tier}`)",
        "",
        "| Priority | Code | Layer | Reg Tasks | All Fails | CF Flip | Sample Tasks |",
        "|---:|---|---|---:|---:|---:|---|",
    ]
    for row in report["fix_priority_leaderboard"]:
        cf = f"{row['cf_flip_ratio']*100:.0f}%" if row["cf_flip_ratio"] is not None else "—"
        samples = ", ".join(f"`{t}`" for t in row["sample_tasks"][:5])
        lines.append(
            f"| {row['priority_score']} | `{row['code']}` | {row['layer']} | "
            f"{row['regression_tasks']} | {row['total_failed_tasks']} | {cf} | {samples} |"
        )

    if report["kiana_only_regressions"]:
        lines += [
            "",
            f"{prefix} 4. `Ref_PASS ∩ Kiana_FAIL` Detailed Task List (eval_tier: `{tier}`)",
            "",
        ]
        for item in report["kiana_only_regressions"]:
            refs = ", ".join(f"{a}={r*100:.0f}%" for a, r in item["ref_passers"].items())
            codes = ", ".join(f"`{c}`" for c in item["mast_codes"])
            lines.append(
                f"- **`{item['task_id']}`** (Kiana={item['primary_pass_rate']*100:.0f}%, {refs}) — {codes}"
            )


def render_markdown(report: dict[str, Any]) -> str:
    lines: list[str] = ["# Differential Benchmark Diagnostics", ""]
    tiers = report.get("eval_tiers") or [report.get("eval_tier", UNKNOWN_TIER)]
    tier_reports = report.get("tier_reports") or {tiers[0]: report}
    multi = len(tiers) > 1
    for tier in tiers:
        if multi:
            lines.append(f"## 评测档位：`{tier}`")
            lines.append("")
        _render_tier_sections(
            lines, tier_reports.get(tier, report), tier, "###" if multi else "##"
        )
        if multi:
            lines.append("")
    return "\n".join(lines).rstrip() + "\n"


def _positive_k(value: str) -> int:
    try:
        k = int(value)
    except ValueError as exc:
        raise argparse.ArgumentTypeError("must be an integer >= 1") from exc
    if k < 1:
        raise argparse.ArgumentTypeError("must be >= 1")
    return k


def main() -> int:
    parser = argparse.ArgumentParser(description="Differential triage & Kiana-MAST-18 root-cause engine")
    parser.add_argument("--agent", action="append", required=True, help="name=/path/to/harbor/jobs")
    parser.add_argument("--primary", default="kiana", help="primary agent name")
    parser.add_argument("--k", type=_positive_k, default=3, help="required k for pass^k (must be >= 1)")
    parser.add_argument("--wiretap-root", default=None, help="optional wiretap capture root directory")
    parser.add_argument("--counterfactuals", default=None, help="optional JSON file of CF-1..CF-6 results")
    parser.add_argument("--out-dir", required=True, help="output directory for triage report")
    args = parser.parse_args()

    wt_root = Path(args.wiretap_root) if args.wiretap_root else None
    agent_outcomes: dict[str, list[TrialOutcome]] = {}
    for spec in args.agent:
        name, path_s = spec.split("=", 1)
        agent_outcomes[name] = discover_trials(name, Path(path_s), wt_root)

    cfs = load_counterfactuals(Path(args.counterfactuals)) if args.counterfactuals else {}
    report = build_triage(agent_outcomes, args.primary, args.k, cfs)

    out_dir = Path(args.out_dir)
    out_dir.mkdir(parents=True, exist_ok=True)
    (out_dir / "triage_report.json").write_text(
        json.dumps(report, indent=2, ensure_ascii=False) + "\n", encoding="utf-8"
    )
    md = render_markdown(report)
    (out_dir / "triage_report.md").write_text(md, encoding="utf-8")
    print(md)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
