"""Freeze and run paired serial/switch work in resumable six-cell blocks."""

import argparse
from collections import Counter
from concurrent.futures import ThreadPoolExecutor, as_completed
import fcntl
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys

TOOLS = Path(__file__).resolve().parents[3] / "tools"
sys.path.insert(0,str(TOOLS))
from eval_manifest import generate_plan, reconcile
from harbor_receipts import write_json
from harbor_snapshot import task_sha256
from paired_report import report as paired_report


def freeze_runner(root):
    paths = [TOOLS / name for name in ("run_native_switch.py","switch_report.py","wiretap_proxy.py","eval_manifest.py",
             "harbor_receipts.py","harbor_snapshot.py","native_work.py","paired_report.py")]
    paths.append(TOOLS.parent / "adapters/harbor/gateway_models.json")
    for src in paths:
        dst = root / src.relative_to(TOOLS.parent)
        if not dst.exists():
            dst.parent.mkdir(parents=True,exist_ok=True)
            shutil.copyfile(src,dst)
    return {str(src.relative_to(TOOLS.parent)):hashlib.sha256((root/src.relative_to(TOOLS.parent)).read_bytes()).hexdigest()
            for src in paths}


def run(args):
    base=args.output.resolve()
    fingerprints=freeze_runner(base/"runner")
    cli=base/"runner/tools/run_native_switch.py"
    if "--suite-label" not in cli.read_text():
        raise ValueError("formal runner requires the suite-label option")
    model_file=base/"runner/adapters/harbor/gateway_models.json"
    models=list(json.loads(model_file.read_text()))
    dataset=json.loads((args.dataset/"manifest.json").read_text())
    products=["kiana","codex","claude-code"]
    tasks=dataset["tasks"]
    for task in tasks:
        if task["sha256"] != task_sha256(args.dataset/task["directory"]):
            raise ValueError("suite changed: "+task["task"])
    image=subprocess.check_output(["docker","image","inspect","--format","{{.Id}}",args.image],text=True).strip()
    if subprocess.check_output(["docker","network","inspect","--format","{{.Internal}}",args.network],text=True).strip() != "true":
        raise ValueError("expected internal actor network")
    blocks=[]
    # Interleave families to avoid filling early waves with a single workload.
    by_family={}
    for t in tasks:
        by_family.setdefault(t["family"],[]).append(t)
    order=[task for wave in zip(*by_family.values(),strict=True) for task in wave]
    for repeat in range(1,args.repeats+1):
        for i,t in enumerate(order):
            for j in range(len(models)):
                m=(i+repeat+j-1)%len(models)
                start=(i+j+repeat-1)%len(products)
                blocks.append({"id":f"{base.name}__{t['directory']}__m{m+1}__r{repeat}", "task":t["task"],
                               "directory":t["directory"],"model":models[m],"repeat":repeat,
                               "products":products[start:]+products[:start],
                               "conditions":["serial","switch"] if (i+repeat+j)%2 else ["switch","serial"]})
    plan={"suite":dataset["suite"],"tasks":tasks,"blocks":blocks,"planned_trials":len(blocks)*6,
          "image":image,"model_profiles":models,"reasoning_effort":args.reasoning_effort,"timeout_seconds":args.timeout,
          "network":args.network,"base_url":args.base_url,"runner":fingerprints,"total_token_cap":None}
    path=base/"plan.json"
    if path.exists() and json.loads(path.read_text())!=plan:
        raise ValueError("schedule differs from frozen plan")
    write_json(path,plan)
    ledger=generate_plan({"run_id":base.name,"products":products,"suites":[
        {"suite":dataset["suite"]+"/"+model,"tasks":[t["task"] for t in tasks],
         "conditions":["serial","switch"],"repeats":args.repeats} for model in models]})
    write_json(base/"trial_plan.json",ledger)

    def execute(block):
        out=base/block["id"]
        if (out/"execution_report.json").exists():
            # An intermediate report can exist when an interrupted block was inspected.
            d=json.loads((out/"execution_report.json").read_text())
            if all(t["first_outcome"]!="unobserved" for t in d["trials"]):
                return "recorded"
        if out.exists():
            return "needs_reconciliation"
        cmd=[sys.executable,"-B",str(cli),"--suite",str(args.dataset/block["directory"]),
             "--suite-label",dataset["suite"],"--output",str(out),"--base-url",args.base_url,
             "--image",image,"--network",args.network,"--model",block["model"],"--reasoning-effort",args.reasoning_effort,
             "--env-file",str(args.env_file),"--wiretap-root",str(args.wiretap_root),
             "--concurrency",str(args.trials_per_block),"--timeout",str(args.timeout)]
        for p in block["products"]:
            cmd.extend(["--product",p])
        for c in block["conditions"]:
            cmd.extend(["--condition",c])
        with (base/(block["id"]+".log")).open("x") as log:
            subprocess.run(cmd,stdout=log,stderr=subprocess.STDOUT)
        return "recorded" if (out/"execution_report.json").exists() else "needs_reconciliation"

    def reports():
        lookup={(t["suite"],t["task"],t["repeat"],t["product"],t["condition"]):t["trial_id"] for t in ledger["trials"]}
        records=[]
        for b in blocks:
            source=base/b["id"]/"execution_report.json"
            if not source.exists():
                continue
            for row in json.loads(source.read_text())["trials"]:
                for a in row["attempts"]:
                    key=(dataset["suite"]+"/"+b["model"],row["task"],b["repeat"],row["product"],row["condition"])
                    records.append({**a,"trial_id":lookup[key]})
        data=reconcile(ledger,records)
        write_json(base/"execution_report.json",data)
        write_json(base/"paired.json",paired_report(data))
    reports()
    states=Counter()
    with ThreadPoolExecutor(max_workers=args.parallel_blocks) as pool:
        futures={pool.submit(execute,b):b for b in blocks}
        for f in as_completed(futures):
            state=f.result()
            states[state]+=1
            reports()
            print(futures[f]["id"],state,flush=True)
    print(dict(states),flush=True)
    return int(bool(states["needs_reconciliation"]))


if __name__=="__main__":
    os.umask(0o077)
    p=argparse.ArgumentParser(description=__doc__)
    for key in ("output","dataset","env-file","wiretap-root"):
        p.add_argument("--"+key,type=Path,required=True)
    for key in ("network","base-url"):
        p.add_argument("--"+key,required=True)
    p.add_argument("--image",default="kiana-eval-native:20261201")
    p.add_argument("--parallel-blocks",type=int,default=2)
    p.add_argument("--trials-per-block",type=int,default=2)
    p.add_argument("--timeout",type=int,default=900)
    p.add_argument("--repeats",type=int,default=3)
    p.add_argument("--reasoning-effort",choices=("low","high","ultra"),default="high")
    args=p.parse_args()
    if min(args.repeats,args.parallel_blocks,args.trials_per_block,args.timeout)<1:
        p.error("counts and timeout must be positive")
    args.output.mkdir(parents=True,exist_ok=True,mode=0o700)
    with (args.output/"runner.lock").open("a") as lock:
        fcntl.flock(lock,fcntl.LOCK_EX|fcntl.LOCK_NB)
        raise SystemExit(run(args))
