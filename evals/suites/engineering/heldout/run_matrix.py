"""Run 72 preregistered engineering trials, admitting each project after grader calibration."""

import argparse
from concurrent.futures import ThreadPoolExecutor, as_completed
from contextlib import contextmanager
import fcntl
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tarfile
import tempfile
import time


ROOT = Path(__file__).resolve().parent
EVALS = ROOT.parents[2]
PROJECTS = ("networkx", "tinydb", "diskcache", "click")
PRODUCTS = ("kiana", "claude-code", "codex")
MODELS = ("workbuddy/glm-5.3-flash", "workbuddy/deepseek-v4.1-flash")
TIMEOUT = 5400
HELPERS = ("native_work.py", "eval_manifest.py", "harbor_receipts.py", "harbor_snapshot.py",
           "probe_efforts.py", "wiretap_proxy.py", "paired_report.py")


def read(path):
    return json.loads(path.read_text(encoding="utf-8"))


def digest(path):
    with path.open("rb") as stream:
        h = hashlib.sha256()
        for block in iter(lambda: stream.read(1 << 20), b""):
            h.update(block)
    return h.hexdigest()


def save(path, value):
    # Concurrent report writers take a lock. Receipts have one writer per trial.
    temp = path.with_suffix(".tmp")
    temp.write_text(json.dumps(value, indent=2, ensure_ascii=False, allow_nan=False)+"\n", encoding="utf-8")
    temp.replace(path)


@contextmanager
def locked(path, *, blocking=True):
    with path.open("a") as lock:
        try:
            fcntl.flock(lock, fcntl.LOCK_EX | (0 if blocking else fcntl.LOCK_NB))
        except BlockingIOError:
            yield False
            return
        yield True


def freeze_tools(out):
    dest = out / "frozen"
    files = [Path("tools", name) for name in HELPERS] + [Path("adapters/harbor/gateway_models.json")]
    for relative in files:
        path = dest / relative
        if not path.exists():
            path.parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(EVALS / relative, path)
    sys.path.insert(0, str(dest / "tools"))
    return {str(relative):digest(dest / relative) for relative in files}


def prepare_plan(args):
    from eval_manifest import generate_plan
    catalog = read(args.output / "frozen/adapters/harbor/gateway_models.json")
    if any("high" not in catalog[model]["reasoningLevels"] for model in MODELS):
        raise ValueError("configured models must support high reasoning")
    if subprocess.check_output(["docker","network","inspect","--format","{{.Internal}}",args.network],
                               text=True).strip() != "true":
        raise ValueError("engineering trials require an internal Docker network")
    image = subprocess.check_output(["docker","image","inspect","--format","{{.Id}}",args.image],text=True).strip()
    locked_sources = read(ROOT / "sources.json")
    exported = {s["id"]:s for s in read(args.sources / "manifest.json")}
    sources = {}
    for project in PROJECTS:
        record = exported[project]
        if any(record[k] != value for k,value in locked_sources[project].items()):
            raise ValueError(f"{project}: source archive metadata disagrees with registry")
        sources[project] = {**locked_sources[project], "archive_sha256":record["archive_sha256"]}
    plan = generate_plan({"run_id":args.output.name, "products":list(PRODUCTS), "suites":[
        {"suite":"engineering-heldout", "tasks":list(PROJECTS), "conditions":list(MODELS), "repeats":3}
    ]})
    return {"ledger":plan, "planned_trials":len(plan["trials"]), "image":image,"models":list(MODELS),
            "reasoning_effort":"high","actor_wall_seconds":TIMEOUT,"token_cap":None,"network":args.network,
            "base_url":args.base_url,"wiretap_root":str(args.wiretap_root.resolve()),"sources":sources,
            "runner_sha256":digest(Path(__file__))}


def freeze_project(args, plan, name):
    from harbor_snapshot import task_sha256
    location = ROOT / name
    destination = args.output / "projects" / name
    if destination.is_dir():
        record = read(destination / "identity.json")
        if (digest(destination/"grader.py") != record["grader_sha256"]
                or digest(destination/"prompt.txt") != record["prompt_sha256"]
                or digest(destination/"control.json") != record["control_sha256"]
                or task_sha256(destination / "source") != record["tree_sha256"]):
            raise ValueError(f"{name}: frozen task inputs changed")
        return destination
    control_path = args.controls / (name + ".json")
    if not control_path.is_file():
        print(f"{name}: awaiting control record", flush=True)
        return None
    control = read(control_path)
    if not (control.get("starter_pass") is False and control.get("reference_pass") is True
            and control.get("mutations_pass") is False):
        print(f"{name}: controls do not yet establish no-op rejection, gold acceptance and mutant rejection",
              flush=True)
        return None
    prompts = [p for p in (location / "prompt.md",location / "instruction.md") if p.is_file()]
    if len(prompts) != 1 or not (location / "grader.py").is_file():
        raise ValueError(f"{name}: expected one prompt and a standalone grader")
    expected = plan["sources"][name]
    archive = args.sources / (name + ".tar")
    if digest(archive) != expected["archive_sha256"]:
        raise ValueError(f"{name}: source archive SHA mismatch")
    destination.parent.mkdir(exist_ok=True)
    with tempfile.TemporaryDirectory(dir=destination.parent) as stage:
        stage = Path(stage)
        data = stage / "task"
        seed = data / "source"
        seed.mkdir(parents=True)
        with tarfile.open(archive) as source:
            source.extractall(seed, filter="data")
        shutil.copyfile(prompts[0], data / "prompt.txt")
        shutil.copyfile(location / "grader.py", data / "grader.py")
        shutil.copyfile(control_path, data / "control.json")
        save(data / "identity.json", {"project":name, "source":expected,"tree_sha256":task_sha256(seed),
             "grader_sha256":digest(data/"grader.py"),"prompt_sha256":digest(data/"prompt.txt"),
             "control_sha256":digest(data/"control.json")})
        data.rename(destination)
    return destination


def refresh(out, ledger, *, paired=True):
    from eval_manifest import reconcile
    from paired_report import report
    with locked(out / "report.lock"):
        records = [read(path) for path in sorted((out / "trials").glob("*/receipt.json"))]
        result = reconcile(ledger, records)
        save(out / "execution_report.json", result)
        if paired:
            save(out / "paired.json",report(result))
    return result


def run_trial(args, plan, item, task):
    from native_work import DockerTrial, NativeProtocolError
    from probe_efforts import get_requests
    from wiretap_proxy import analyze_trial_dir

    key = item["trial_id"]
    path = args.output / "trials" / key
    path.mkdir(exist_ok=True)
    with locked(path / "dispatch.lock", blocking=False) as acquired:
        receipt = path / "receipt.json"
        if not acquired or receipt.exists():
            return
        marker = path / "dispatch.json"
        if marker.exists():
            print(f"{key}: interrupted dispatch, preserved for reconciliation",flush=True)
            return
        product, model = item["product"], item["condition"]
        tag = f"{product}__{key}"
        trace = args.wiretap_root / tag
        if trace.exists():
            raise ValueError(f"wiretap tag was already in use: {tag}")
        start = time.monotonic()
        row = {**item,"model":model,"attempt":1,"requested_effort":"high","wiretap_tag":tag,
               "status":"unclassified_error","cost_usd":None,"reward":None,
               "project_identity":str(task / "identity.json")}
        save(marker, {**row, "started_at":time.time()})
        try:
            trial = DockerTrial(task/"source",path/"actor",product,model,plan["image"],
                                args.base_url.rstrip("/")+"/trial/"+tag,TIMEOUT,args.network,"high")
            trial.deadline = time.monotonic()+TIMEOUT
            try:
                row["turn"] = trial.client.turn((task/"prompt.txt").read_text(),
                                                work="A" if product=="kiana" else None)
                row["status"] = "completed"
            except subprocess.TimeoutExpired:
                row["status"] = "agent_timeout"
            except NativeProtocolError as error:
                row["status"] = "product_error"
                row["client_diagnostic"] = str(error)
            row["actor_seconds"] = time.monotonic()-start
            trial.deadline = None
            grade = trial.grade(task)
            if not grade.get("checks") or type(grade.get("passed")) is not bool:
                raise ValueError("independent grader returned no usable acceptance evidence")
            save(path/"external_grade.json",grade)
            row.update(reward=int(grade["passed"]),evidence=str(path/"external_grade.json"))
        except (OSError,ValueError,RuntimeError,subprocess.SubprocessError) as error:
            row.update(status="unclassified_error",error_type=type(error).__name__,error=str(error))
        row["elapsed_seconds"] = time.monotonic()-start
        if trace.is_dir():
            try:
                requests = get_requests(trace)
                save(path/"requests.json", requests)
                usage = analyze_trial_dir(trace)
                save(path/"usage.json", usage)
                row["usage"] = usage["totals"]
                row["usage_coverage"] = usage["usage_coverage"]
                row["wire_requests_match"] = bool(requests) and all(
                    r["model"]==model and r["effort"]=="high" for r in requests)
            except (OSError,ValueError,KeyError,TypeError) as error:
                row["trace_diagnostic"] = str(error)
        save(receipt,row)
        print(item["task"],product,model,item["repeat"],row["status"],row["reward"],flush=True)
        refresh(args.output, plan["ledger"], paired=False)


def main():
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output",type=Path,required=True)
    parser.add_argument("--projects",nargs="+",choices=PROJECTS,default=list(PROJECTS))
    parser.add_argument("--sources",type=Path,default=Path("/data/kiana-evals/datasets/engineering-heldout-sources"))
    parser.add_argument("--controls",type=Path,default=Path("/data/kiana-evals/runs/heldout-controls-dec01"))
    parser.add_argument("--env-file",type=Path,default=Path("/data/kiana-evals/eval.env"))
    parser.add_argument("--wiretap-root",type=Path,default=Path("/data/kiana-evals/wiretap/isolated-actors-dec01"))
    parser.add_argument("--network",default="kiana-eval-actors")
    parser.add_argument("--base-url",default="http://172.23.0.1:3437")
    parser.add_argument("--image",default="kiana-eval-native:20261201")
    parser.add_argument("--workers",type=int,default=3)
    parser.add_argument("--prepare-only",action="store_true")
    parser.add_argument("--report-only",action="store_true")
    args=parser.parse_args()
    if args.workers < 1 or len(set(args.projects)) != len(args.projects):
        parser.error("expected positive worker count and unique projects")
    args.output=args.output.resolve()
    args.output.mkdir(parents=True,exist_ok=True,mode=0o700)
    with locked(args.output/"plan.lock"):
        helpers=freeze_tools(args.output)
        manifest=args.output/"plan.json"
        if args.report_only:
            plan=read(manifest)
        else:
            plan={**prepare_plan(args), "frozen_helpers":helpers}
            if manifest.exists() and read(manifest)!=plan:
                parser.error("run identity changed; use a new run directory")
            save(manifest,plan)
        (args.output/"trials").mkdir(exist_ok=True)
        projects={} if args.report_only else {
            name:task for name in args.projects if (task:=freeze_project(args,plan,name)) is not None}
    if not args.report_only and not args.prepare_only and projects:
        for line in args.env_file.read_text().splitlines():
            key,sep,value=line.partition("=")
            if sep and key.strip() in ("ANTHROPIC_AUTH_TOKEN","OPENAI_API_KEY"):
                os.environ.setdefault(key.strip(),value.strip())
        trials=[t for t in plan["ledger"]["trials"] if t["task"] in projects]
        # Give both models and multiple repositories early coverage before filling repeats.
        trials.sort(key=lambda t:(t["repeat"],PRODUCTS.index(t["product"]),PROJECTS.index(t["task"]),t["condition"]))
        with ThreadPoolExecutor(max_workers=args.workers) as pool:
            futures=[pool.submit(run_trial,args,plan,t,projects[t["task"]]) for t in trials]
            for f in as_completed(futures):
                f.result()
    result=refresh(args.output,plan["ledger"])
    print(json.dumps(result["first"],indent=2))
    return 0


if __name__=="__main__":
    os.umask(0o077)
    raise SystemExit(main())
