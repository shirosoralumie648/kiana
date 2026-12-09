"""Read-only audit of frozen engineering inputs, runtime controls and current dispatch coverage."""

import argparse
import json
from pathlib import Path
import sys

TOOLS = Path(__file__).resolve().parents[3] / "tools"
sys.path.insert(0,str(TOOLS))
from eval_manifest import index_plan
from harbor_snapshot import file_sha256, task_sha256


def load(path):
    return json.loads(path.read_text(encoding="utf-8"))


def audit(run, controls=None):
    plan=load(run/"plan.json")
    ledger=index_plan(plan["ledger"])
    errors=[]
    expected_image=plan["image"]
    def check(value, label):
        if not value:
            errors.append(label)

    check(len(ledger)==plan["planned_trials"]==72,"plan must contain 72 unique trials")
    check(plan["reasoning_effort"]=="high" and plan["actor_wall_seconds"]==5400,"budget or effort drift")
    for name,digest in plan["frozen_helpers"].items():
        file=run/"frozen"/name
        check(file.is_file() and file_sha256(file)==digest,f"frozen helper mismatch: {name}")
    seen_projects={}
    for name,source in plan["sources"].items():
        directory=run/"projects"/name
        subset=[t for t in ledger.values() if t["task"]==name]
        products=["kiana","claude-code","codex"]
        cells={(t["condition"],t["product"],t["repeat"]) for t in subset}
        expected={(m,p,r) for m in plan["models"] for p in products for r in (1,2,3)}
        check(cells==expected and len(subset)==18,f"{name}: trial balance changed")
        by_model_product={}
        for model in plan["models"]:
            by_model_product[model]={p:{"planned":3,"dispatched":0,"model_trace_seen":0,
                                        "receipts":0,"outcomes":{}} for p in products}
        project={"planned":len(subset),"frozen":directory.is_dir(),"allocation":by_model_product,
                 "dispatched":0,"model_trace_seen":0,"receipts":0}
        seen_projects[name]=project
        if directory.is_dir():
            identity=load(directory/"identity.json")
            frozen=load(directory/"control.json")
            runtime=frozen.get("runtime") or {}
            start_count=len(errors)
            check(identity["project"]==name and identity["source"]==source,f"{name}: source identity differs")
            check(task_sha256(directory/"source")==identity["tree_sha256"],f"{name}: frozen source tree changed")
            for file,key in (("control.json","control_sha256"),("grader.py","grader_sha256"),("prompt.txt","prompt_sha256")):
                check(file_sha256(directory/file)==identity[key],f"{name}: {file} content differs")
            check(frozen.get("starter_pass") is False and frozen.get("reference_pass") is True
                  and frozen.get("mutations_pass") is False,f"{name}: invalid host controls")
            check(runtime.get("image")==expected_image,f"{name}: runtime control image mismatch")
            for key in ("grader_sha256","prompt_sha256"):
                check(runtime.get(key)==identity[key],f"{name}: runtime certificate {key} mismatch")
            for key,passed in (("starter",False),("reference",True)):
                cert=(runtime.get("results") or {}).get(key,{})
                checks=cert.get("checks")
                check(cert.get("passed") is passed and isinstance(checks,list) and bool(checks)
                      and all(type(c.get("passed")) is bool for c in checks)
                      and all(c["passed"] for c in checks)==passed,f"{name}: invalid runtime {key} evidence")
            if controls is not None:
                source_control=controls/(name+".json")
                check(source_control.is_file() and file_sha256(source_control)==identity["control_sha256"],
                      f"{name}: external certificate differs from frozen record")
            project["controls_verified"]=len(errors)==start_count
        for trial in subset:
            key=trial["trial_id"]
            row=by_model_product[trial["condition"]][trial["product"]]
            trial_dir=run/"trials"/key
            marker=trial_dir/"dispatch.json"
            receipt=trial_dir/"receipt.json"
            tag=f"{trial['product']}__{key}"
            trace=Path(plan["wiretap_root"])/tag
            has_trace=trace.is_dir() and next(trace.glob("turn-*.req.json"),None) is not None
            if has_trace:
                row["model_trace_seen"]+=1
                project["model_trace_seen"]+=1
            if marker.is_file():
                row["dispatched"]+=1
                project["dispatched"]+=1
                data=load(marker)
                check(all(data.get(k)==v for k,v in trial.items()) and data.get("wiretap_tag")==tag
                      and data.get("model")==trial["condition"] and data.get("requested_effort")=="high",
                      f"{key}: dispatch dimensions differ from plan")
                check(directory.is_dir(),f"{key}: dispatched without frozen task inputs")
            else:
                check(not has_trace and not receipt.exists(),f"{key}: trace or receipt without dispatch")
            if receipt.is_file():
                data=load(receipt)
                check(all(data.get(k)==v for k,v in trial.items()) and data.get("wiretap_tag")==tag,
                      f"{key}: receipt dimensions differ from plan")
                row["receipts"]+=1
                project["receipts"]+=1
                outcome=data.get("status","missing")
                row["outcomes"][outcome]=row["outcomes"].get(outcome,0)+1
    for path in (run/"trials").iterdir():
        check(path.name in ledger,f"unexpected trial directory: {path.name}")
    return {"run":run.name,"identity_checks_passed":not errors,"errors":errors,
            "planned":len(ledger),"dispatched":sum(p["dispatched"] for p in seen_projects.values()),
            "model_trace_seen":sum(p["model_trace_seen"] for p in seen_projects.values()),
            "receipts":sum(p["receipts"] for p in seen_projects.values()),"projects":seen_projects}


if __name__=="__main__":
    p=argparse.ArgumentParser(description=__doc__)
    p.add_argument("--run",type=Path,required=True)
    p.add_argument("--controls",type=Path,help="also require the external controls to match the frozen copies")
    args=p.parse_args()
    result=audit(args.run,args.controls)
    print(json.dumps(result,ensure_ascii=False,indent=2))
    raise SystemExit(0 if result["identity_checks_passed"] else 1)
