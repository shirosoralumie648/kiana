"""Export and grade a single synthetic correction question without a model."""
import argparse
import json
import sys

import context_trial as trial


def select(scenario_id, at, variant):
    scenarios = [s for s in trial.load_corrections() if s["id"] == scenario_id]
    if len(scenarios) != 1:
        raise ValueError("unknown or ambiguous scenario")
    scenario = scenarios[0]
    if variant not in ("en", scenario["chinese_variant"]):
        raise ValueError("variant must be en or the scenario's Chinese variant")
    questions = [q for q in scenario["questions"] if q["at"] == at]
    if len(questions) != 1:
        raise ValueError("unknown or ambiguous question time")
    return scenario, questions[0]


def request(scenario_id, at, variant):
    scenario, question = select(scenario_id, at, variant)
    return {"scenario": scenario_id, "timepoint": at, "variant": variant,
            "condition": "full", "system": trial.CORRECTION_SYSTEM,
            "prompt": trial.full_prompt(scenario, variant, question),
            "answer_schema": trial.answer_schema(scenario),
            "max_tokens": trial.CORRECTION_LIMIT, "temperature": 0, "seed": 1}


def grade(scenario_id, at, variant, answer):
    scenario, question = select(scenario_id, at, variant)
    return trial.grade_answer(trial.expected_answer(scenario, question), answer)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("action", choices=("request", "grade"))
    parser.add_argument("--scenario", required=True)
    parser.add_argument("--at", required=True)
    parser.add_argument("--variant", required=True)
    args = parser.parse_args()
    try:
        if args.action == "request":
            result = request(args.scenario, args.at, args.variant)
        else:
            result = grade(args.scenario, args.at, args.variant, json.load(sys.stdin))
    except (ValueError, json.JSONDecodeError) as exc:
        parser.error(str(exc))
    print(json.dumps(result, ensure_ascii=False))


if __name__ == "__main__":
    main()
