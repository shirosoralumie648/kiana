"""Regenerate and verify the Kiana-only preregistration using immutable primary inputs. No actors."""
import argparse
from collections import Counter
import datetime
import json
from pathlib import Path
import re
import sys

HERE = Path(__file__).resolve().parent
TOOLS = HERE.parents[3] / "tools"
sys.path.insert(0, str(TOOLS))
from eval_manifest import generate_plan, index_plan
from harbor_snapshot import file_sha256, task_sha256
from arms import ARMS, CONFIG, settings

RUN_ID = "kiana-work-ablation-v1"
SWITCH = "runs/work-switch-formal-high-dec01-a"
ENGINEERING = "runs/heldout-engineering-high-a"
DATASET = "datasets/work-switch-formal-20261201"
RESULTS = "counterfactuals/" + RUN_ID
MODELS = ("workbuddy/deepseek-v4.1-flash", "workbuddy/glm-5.3-flash")
PROJECTS = ("networkx", "tinydb", "diskcache", "click")
ORDERS = {"serial": ["a-start", "final", "b-done"], "switch": ["a-start", "b-done", "final"]}
BINARY = "5831252c38bbb261a8b1a7160a6157f8ba3914d3a0a59da0ec51403754402290"
PRODUCTS = {"kiana", "codex", "claude-code"}


def read(path):
    return json.loads(path.read_bytes())


def require(ok, message):
    if not ok:
        raise ValueError(message)


def verify_files(root, hashes):
    for name, digest in hashes.items():
        require(file_sha256(root / name) == digest, f"frozen input changed: {root / name}")


def source_map(ledger, track, tasks):
    indexed = index_plan(ledger)
    expected = generate_plan({"run_id": ledger["run_id"], "products": sorted(PRODUCTS), "suites": [
        {"suite": "work-switch-formal-v1/" + model, "tasks": tasks, "conditions": list(ORDERS), "repeats": 3}
        for model in MODELS] if track == "switch" else [
        {"suite": "engineering-heldout", "tasks": tasks, "conditions": list(MODELS), "repeats": 3}]})
    require(set(indexed) == set(index_plan(expected)), f"incomplete, duplicate or unexpected {track} primary plan")
    primary = {}
    for row in indexed.values():
        if row["product"] != "kiana":
            continue
        if track == "switch":
            model = row["suite"].removeprefix("work-switch-formal-v1/")
            condition = row["condition"]
        else:
            model, condition = row["condition"], "delivery"
        primary[(row["task"], model, condition, row["repeat"])] = row["trial_id"]
    return primary


def expand(track, tasks, primaries, blocks):
    arms = ARMS[track]
    conditions = list(ORDERS) if track == "switch" else ["delivery"]
    suites = []
    lookup = {}
    for model in MODELS:
        for arm in arms:
            suite = f"{RUN_ID}/{track}/{model}/{arm}"
            suites.append(dict(suite=suite, tasks=tasks, conditions=conditions, repeats=3))
            lookup[suite] = (model, arm)
    generated = generate_plan(dict(run_id=RUN_ID, products=["kiana"], suites=suites))
    cells = {}
    for trial in generated["trials"]:
        model, arm = lookup[trial["suite"]]
        key = (trial["task"], model, trial["condition"], trial["repeat"])
        cells[key, arm] = {**trial, "track": track, "model": model, "arm": arm,
                           "primary_trial_id": primaries[key],
                           "result_dir": f"{track}/{trial['trial_id']}"}
    ordered = []
    require(set(blocks) == set(primaries) and len(blocks) == len(primaries), f"{track} block schedule mismatch")
    for task, model, condition, repeat in blocks:
        start = (tasks.index(task) + MODELS.index(model) + conditions.index(condition) + repeat - 1) % len(arms)
        rotated = arms[start:] + arms[:start]
        for position, arm in enumerate(rotated, 1):
            cell = cells[(task, model, condition, repeat), arm]
            ordered.append({**cell, "arm_position": position})
    return ordered


def build(data, binary, registered_at):
    sroot, eroot, ds = data / SWITCH, data / ENGINEERING, data / DATASET
    sp, ep = read(sroot / "plan.json"), read(eroot / "plan.json")
    sl = read(sroot / "trial_plan.json")
    require(sl["run_id"] == sroot.name and ep["ledger"]["run_id"] == eroot.name, "source run ID differs")
    require(sp["planned_trials"] == 432 and ep["planned_trials"] == 72, "source denominator differs")
    require(sp["suite"] == "work-switch-formal-v1" and read(ds / "manifest.json") == {
        "suite": sp["suite"], "tasks": sp["tasks"]}, "dataset differs from primary switch plan")
    require(sp["image"] == ep["image"] and re.fullmatch("sha256:[0-9a-f]{64}", ep["image"]), "image differs")
    require(sp["reasoning_effort"] == ep["reasoning_effort"] == "high" and
            sp["total_token_cap"] is None and ep["token_cap"] is None, "source effort or cap differs")
    require(sp["timeout_seconds"] == 900 and ep["actor_wall_seconds"] == 5400, "source wall clock differs")
    require(sp["base_url"] == ep["base_url"] and sp["network"] == ep["network"], "gateway or network differs")
    require(set(sp["model_profiles"]) == set(ep["models"]) == set(MODELS), "model mismatch")
    require(set(ep["sources"]) == set(PROJECTS), "held-out source registry differs")
    require(file_sha256(binary) == BINARY, "local Kiana differs from registered executable")
    verify_files(sroot / "runner", sp["runner"])
    verify_files(eroot / "frozen", ep["frozen_helpers"])
    require(file_sha256(HERE.parent / "run_matrix.py") == ep["runner_sha256"], "engineering runner changed")
    helpers = ep["frozen_helpers"]
    catalog = "adapters/harbor/gateway_models.json"
    for name in (catalog, "tools/eval_manifest.py", "tools/harbor_snapshot.py"):
        require(helpers[name] == sp["runner"][name], f"source protocols disagree: {name}")
    verify_files(TOOLS.parent, {name: helpers[name] for name in (
        catalog, "tools/eval_manifest.py", "tools/harbor_snapshot.py", "tools/native_work.py")})
    profiles = read(eroot / "frozen" / catalog)
    require(all(profiles[m]["model"]["contextWindow"] == 1000000 and "high" in profiles[m]["reasoningLevels"]
                and profiles[m]["model"]["maxTokens"] == out for m, out in zip(MODELS, (128000,131072))),
            "provider configuration differs")
    switch_inputs = {}
    for t in sp["tasks"]:
        root = ds / t["directory"]
        task = read(root / "task.json")
        require(t["task"] == task["id"] and task_sha256(root) == t["sha256"], "switch fixture changed")
        require(t["controls"] == {"starter_pass": False, "reference_pass": True, "lost_interrupt_pass": False},
                "switch control evidence differs")
        require({p["id"]: p["work"] for p in task["phases"]} == {"a-start":"A", "b-done":"B", "final":"A"},
                "switch event shape differs")
        seed = root / task["workspace"]
        require(not any(p.is_symlink() for p in seed.rglob("*")), "shared native copy policy changes switch seed")
        switch_inputs[t["task"]] = {**t, "path": str(root.relative_to(data)), "workspace_sha256": task_sha256(seed),
                                    "grader_sha256":file_sha256(root / "grader.py"), "events_sha256":file_sha256(root / "task.json")}
    require(len(switch_inputs) == len(sp["tasks"]) == 12, "expected twelve distinct frozen switch fixtures")
    eng_inputs = {}
    for name in PROJECTS:
        root = eroot / "projects" / name
        ident = read(root / "identity.json")
        require(ident["project"] == name and ident["source"] == ep["sources"][name], "engineering source differs")
        archive = data / "datasets/engineering-heldout-sources" / (name+".tar")
        require(file_sha256(archive) == ident["source"]["archive_sha256"], "engineering base archive changed")
        verify_files(root, {"prompt.txt":ident["prompt_sha256"], "grader.py":ident["grader_sha256"],
                            "control.json":ident["control_sha256"]})
        control = read(root / "control.json")
        require(control.get("starter_pass") is False and control.get("reference_pass") is True
                and control.get("mutations_pass") is False, "engineering controls differ")
        require(task_sha256(root / "source") == ident["tree_sha256"], "engineering seed differs")
        eng_inputs[name] = {**ident, "identity_sha256":file_sha256(root / "identity.json"),
                            "path":str(root.relative_to(data))}
    s_tasks = list(switch_inputs)
    e_tasks = list(PROJECTS)
    switch_blocks = [(b["task"], b["model"], cond, b["repeat"]) for b in sp["blocks"] for cond in b["conditions"]]
    eng_blocks = [(t, m, "delivery", r) for r in (1,2,3) for t in e_tasks for m in MODELS]
    rows = expand("switch", s_tasks, source_map(sl, "switch", s_tasks), switch_blocks)
    rows += expand("engineering", e_tasks, source_map(ep["ledger"], "engineering", e_tasks), eng_blocks)
    ledger = {"schema_version":1, "run_id":RUN_ID, "trials":rows}
    require(len(index_plan(ledger)) == 360 and Counter(r["track"] for r in rows) == {"switch":288, "engineering":72},
            "ablation denominator mismatch")
    require(not set(index_plan(sl)).intersection(index_plan(ledger))
            and not set(index_plan(ep["ledger"])).intersection(index_plan(ledger)), "ID overlaps primary")
    return {"schema_version":1, "registered_at":registered_at, "primary_partial_results_known":True,
            "ablation_attempts_before_registration":0, "start_after":"primary_900_reconciled_and_sealed",
            "result_root":RESULTS, "wiretap_tag_template":"kiana__{trial_id}",
            "plan_inputs":{str(p.relative_to(data)):file_sha256(p) for p in
                           (sroot/"trial_plan.json",sroot/"plan.json",ds/"manifest.json",eroot/"plan.json")},
            "input_base":"relative to --data-root", "fixtures":{"switch":switch_inputs, "engineering":eng_inputs},
            "image_id":ep["image"], "actor_cli":{"product":"kiana","expected_version":"0.1.0",
            "expected_sha256":BINARY,"local_binary_sha256_verified":True,"image_binary_recheck_before_dispatch":True},
            "network":ep["network"], "gateway":ep["base_url"], "actor_effort":"high",
            "providers":{m:profiles[m]["model"] for m in MODELS}, "config":CONFIG,
            "arms":{arm:settings(arm) for arm in ARMS["engineering"]},
            "track_arms":{track:list(arms) for track,arms in ARMS.items()},
            "dispatch":"list order within each track; run one arm at a time within each matched block",
            "wall_clock":{"switch":{"seconds":900,"orders":ORDERS,"checkpoint_policy":"strict",
                                    "clock":"before first event to last checkpoint/final grade, as in source"},
                          "engineering":{"seconds":5400,"clock":"deadline before prompt; independent grading after deadline cleared"}},
            "total_token_cap":None, "bootstrap":{"sampling_unit":"task","complete_repeats":3,
            "min_tasks":2,"draws":5000,"seed":20261201,"percentiles":[2.5,97.5]},
            "outcomes":{"switch":"all original strict checkpoints and final independent grade pass within clock",
                        "engineering":"on-time successful actor completion and full independent grader pass",
                        "secondary":["A resume identity and stage checks","serial minus switch per arm",
                                     "engineering checks passed, including changes available at timeout"]},
            "observations":{"per_trial":["offered and called tools","main session and Work IDs","child session and parent run IDs",
                            "worker starts and ends","compaction events","per-request model, effort, usage and timing",
                            "raw independent acceptance evidence"], "worker_peak_without_complete_intervals":None,
                            "paid_total_if_unavailable":None,"zero_delegations_is_valid":True,
                            "unknown_or_deviant_observations":"retain planned cell, report separately"},
            "helpers":{"switch_primary":sp["runner"],"engineering_primary":helpers,
                       "engineering_primary_runner_sha256":ep["runner_sha256"],
                       "common_native_work_sha256":helpers["tools/native_work.py"],
                       "registration":{p.name:file_sha256(p) for p in (Path(__file__), HERE/"arms.py",
                                       HERE/"test_registration.py", HERE.parent/"ablation-design.md")}},
            "ledger":ledger}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--data-root", type=Path, default=Path("/data/kiana-evals"))
    parser.add_argument("--binary", type=Path, default=Path("/data/cargo-target/release/kiana"))
    parser.add_argument("--registration", type=Path, default=HERE / "registration.json")
    parser.add_argument("--freeze", action="store_true", help="create a new record; existing registrations are never replaced")
    args = parser.parse_args()
    if args.freeze:
        require(not args.registration.exists(), "registration already exists; use the default check")
        require(not (args.data_root / RESULTS).exists(), "ablation result root is already in use")
        registered_at = datetime.datetime.now(datetime.timezone.utc).isoformat()
    else:
        registered_at = read(args.registration)["registered_at"]
    actual = build(args.data_root, args.binary, registered_at)
    if args.freeze:
        trace_root = Path(read(args.data_root/ENGINEERING/"plan.json")["wiretap_root"])
        require(trace_root.is_dir(), "cannot check prior ablation requests: original wiretap directory missing")
        require(not any((trace_root/("kiana__"+r["trial_id"])).exists() for r in actual["ledger"]["trials"]),
                "ablation identity already has wiretap evidence")
        # Claim the path exclusively, including concurrent preparation by another process.
        with args.registration.open("x", encoding="utf-8") as stream:
            json.dump(actual, stream, ensure_ascii=False, indent=2, allow_nan=False)
            stream.write("\n")
    else:
        require(actual == read(args.registration), "registration changed; compare fixture, protocol and source hashes")
    print(f"{RUN_ID}: switch=288 engineering=72 unique=360; results={RESULTS}")


if __name__ == "__main__":
    main()
