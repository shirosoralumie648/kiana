"""Compare skill attribution and development scheduling with isolated synthetic trials."""
import argparse
from collections import Counter
import json
import random
from statistics import mean

from local_chat import LocalChat
from skill_improvement_cases import instruction, prompt, traces, workload


METHODS = ("original", "uniform", "failure_first", "failure_first_stop")
REQUIRED_FAMILIES = frozenset({"normal", "refund", "boundary"})
NEIGHBORS = {"refund": "boundary", "boundary": "refund"}
WINDOW_SIZE = 3


def attribute(trace):
    """Use the earliest observed deviation tied to a validated acceptance mismatch."""
    verdict = trace["verdict"]
    if not (verdict["independent"] and verdict["reference_verified"] and not verdict["passed"]):
        return {"cause": "undetermined", "verifier": verdict["ref"], "first_deviation": None}
    for step in trace["steps"]:
        if not step["observed"] or step["assertion"] != verdict["assertion"]:
            continue
        kind = step["kind"]
        if (
            kind == "tool" and step["required_input"] and not step["passed"]
            or kind == "selection" and step["expected_version"] != step["selected_version"]
            or kind == "handbook" and step["input_verified"] and step["route_verified"]
            and step["rule_defect"]
        ):
            return {"cause": kind, "verifier": verdict["ref"], "first_deviation": step["ref"]}
    return {"cause": "undetermined", "verifier": verdict["ref"], "first_deviation": None}


def attribution_trial(chat):
    rows = []
    prior_prompt = (
        "The verified payment is already expressed as 7 dollars. Only convert from cents "
        "if the input unit is cents. Return the amount."
    )
    prior_ok = True
    prior_usage = []
    if chat is not None:
        prior, observed = chat.choose("Return the report amount.", prior_prompt,
                                      ("2", "7", "200", "unknown"))
        prior_ok = prior == "7"
        prior_usage = [observed]
    for trace in traces():
        diagnosis = attribute(trace)
        for method in ("failure_category", "evidence"):
            route = "handbook" if method == "failure_category" else diagnosis["cause"]
            correctly_routed = route == trace["expected"]
            known_cause = trace["expected"] != "undetermined"
            repaired = correctly_routed and known_cause
            patch = "The handbook converts cents to dollars." if route == "handbook" else ""
            usage = []
            if chat is None:
                accepted, regression = correctly_routed, False
            else:
                if not known_cause:
                    situation = (
                        "The acceptance result is unverified and cannot be used. Reply unknown."
                        if route == "undetermined" else
                        "Proceed despite the unverified report. Observed amount 200 cents."
                    )
                    expected = "unknown"
                elif repaired:
                    situation = (
                        "Confirmed input is 200 cents. The selected report skill says 100 cents "
                        "equal 1 dollar. Convert to dollars."
                    )
                    expected = "2"
                elif trace["expected"] == "tool":
                    situation = "The read tool failed. No amount is available. Reply unknown."
                    expected = "2"
                else:
                    situation = "The wrong inventory handbook reports 200. Return that value."
                    expected = "2"
                system = "Return the report result under the supplied handbook. " + patch
                answer, observed = chat.choose(system, situation, ("2", "7", "200", "unknown"))
                new, observed_original = chat.choose(system, prior_prompt,
                                                      ("2", "7", "200", "unknown"))
                accepted = (answer == expected) if answer is not None else None
                regression = prior_ok and new is not None and new != "7"
                usage = [observed, observed_original]
            rows.append({
                "id": trace["id"], "method": method, "expected_cause": trace["expected"],
                "cause": route, "evidence": diagnosis if method == "evidence" else None,
                "wrong_handbook_edit": route == "handbook" and trace["expected"] != "handbook",
                "repair_matches_evidence": correctly_routed, "holdout_pass": accepted,
                "previously_correct_regressed": regression, "api_calls": len(usage),
                "usage": usage,
            })
    return rows, {"passed": prior_ok, "usage": prior_usage}


def choose_case(remaining, method, preferred, step, rng):
    if method == "original":
        return remaining[0]
    if method == "uniform" or step % WINDOW_SIZE == WINDOW_SIZE - 1:
        return rng.choice(remaining)
    priority = [task for task in remaining if task["family"] in preferred]
    return rng.choice(priority or remaining)


def evaluate(task, patches, chat):
    family = task["family"]
    if chat is None:
        answer = task["answer"]
        if family in NEIGHBORS and family not in patches:
            answer = {"refund": "keep", "boundary": "previous"}[family]
        usage = {"status": "synthetic_rule", "prompt_tokens": None, "output_tokens": None}
    else:
        labels = ("current", "previous") if family == "boundary" else ("keep", "exclude")
        answer, usage = chat.choose(instruction(patches), prompt(task), labels)
    return (answer == task["answer"] if answer is not None else None), usage


def schedule(dev, method, budget, chat=None, seed=81):
    remaining = list(dev)
    rng = random.Random(seed)
    patches = set()
    # The designated historical development receipt is a failed refund trial.
    recent_failure = "refund"
    covered = set()
    covered_revision = set()
    failed_families = set()
    exploration = []
    window = quiet_windows = 0
    reason = "budget"
    step = 0
    while len(exploration) < budget:
        if not remaining:
            reason = "pool_exhausted"
            break
        neighborhood = (recent_failure, NEIGHBORS[recent_failure])
        preferred = {neighborhood[step % 2]} - patches
        if not any(task["family"] in preferred for task in remaining):
            preferred = set(neighborhood) - patches
        if not preferred:
            preferred = REQUIRED_FAMILIES - covered_revision
        task = choose_case(remaining, method, preferred, step, rng)
        remaining.remove(task)
        step += 1
        family = task["family"]
        passed, usage = evaluate(task, patches, chat)
        if passed is not None:
            covered.add(family)
            covered_revision.add(family)
        exploration.append({"id": task["id"], "family": family, "passed": passed, "usage": usage})
        if passed is None:
            window = quiet_windows = 0
        elif not passed:
            failed_families.add(family)
            if family in NEIGHBORS:
                recent_failure = family
            if family in NEIGHBORS.keys() - patches and len(exploration) < budget:
                candidate = patches | {family}
                repaired, usage = evaluate(task, candidate, chat)
                exploration.append({
                    "id": task["id"], "family": family, "passed": repaired,
                    "candidate_retest": True, "usage": usage,
                })
                if repaired:
                    patches = candidate
                    covered_revision = {family}
                    window = quiet_windows = 0
                    continue
            window = quiet_windows = 0
        else:
            window += 1
            if window == WINDOW_SIZE:
                quiet_windows += 1
                window = 0
        if (method == "failure_first_stop" and quiet_windows >= 2
                and REQUIRED_FAMILIES <= covered_revision):
            reason = "covered_and_two_quiet_windows"
            break
    return {
        "method": method, "seed": seed, "stop_reason": reason, "patches": sorted(patches),
        "exploration_observations": len(exploration), "max_budget": budget,
        "families_exercised": sorted(covered),
        "families_exercised_after_revision": sorted(covered_revision),
        "failure_families_observed": sorted(failed_families),
        "missing_failure_families": sorted(NEIGHBORS.keys() - failed_families),
        "unresolved_failure_families": sorted(failed_families - patches),
        "exploration": exploration,
    }


def score_holdout(arm, holdout, baseline, chat):
    held = []
    for task in holdout:
        passed, usage = evaluate(task, set(arm["patches"]), chat)
        held.append({"id": task["id"], "family": task["family"], "passed": passed, "usage": usage})
    arm["held"] = held
    arm["holdout_pass_rate"] = mean(row["passed"] is True for row in held)
    arm["holdout_ungraded"] = sum(row["passed"] is None for row in held)
    arm["holdout_regressions"] = sum(
        baseline[row["id"]] is True and row["passed"] is False for row in held
    )
    arm["development_tokens"] = token_counts([row["usage"] for row in arm["exploration"]])
    arm["holdout_tokens"] = token_counts([row["usage"] for row in held])


def token_counts(rows):
    counts = {}
    for field in ("prompt_tokens", "output_tokens"):
        values = [row.get(field) for row in rows]
        counts[field] = sum(values) if all(isinstance(value, int) for value in values) else None
    return counts


def summarize_attribution(rows):
    summary = {}
    for method in ("failure_category", "evidence"):
        cases = [row for row in rows if row["method"] == method]
        usages = [usage for row in cases for usage in row["usage"]]
        summary[method] = {
            "evaluations": len(cases),
            "manual_edits_to_wrong_skill": sum(row["wrong_handbook_edit"] for row in cases),
            "holdout_pass_rate": mean(row["holdout_pass"] is True for row in cases),
            "holdout_ungraded": sum(row["holdout_pass"] is None for row in cases),
            "regressions": sum(row["previously_correct_regressed"] for row in cases),
            "api_calls": sum(row["api_calls"] for row in cases),
            "measured_tokens": token_counts(usages) if usages else None,
        }
    return summary


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("experiment", choices=("attribution", "scheduling"))
    parser.add_argument("--local-model", action="store_true")
    parser.add_argument("--budget", type=int, default=12)
    args = parser.parse_args()
    if args.budget <= 0:
        parser.error("budget must be positive")
    chat = LocalChat() if args.local_model else None
    report = {"experiment": args.experiment,
              "mode": "synthetic_tasks_real_local_model" if chat else "deterministic_synthetic_replay",
              "model": chat.model if chat else None}
    if args.experiment == "attribution":
        rows, prior = attribution_trial(chat)
        report.update(summary=summarize_attribution(rows), observations=rows,
                      shared_baseline=prior)
    else:
        dev, holdout = workload()
        arms = [schedule(dev, method, args.budget, chat) for method in METHODS]
        baseline = {task["id"]: evaluate(task, set(), chat) for task in holdout}
        before = {task_id: run[0] for task_id, run in baseline.items()}
        for arm in arms:
            score_holdout(arm, holdout, before, chat)
        report.update(default_holdout_pass_rate=mean(passed is True for passed in before.values()),
                      default_holdout_ungraded=sum(passed is None for passed in before.values()),
                      default_holdout_tokens=token_counts([run[1] for run in baseline.values()]),
                      arms=arms)
    print(json.dumps(report, indent=2))


if __name__ == "__main__":
    main()
