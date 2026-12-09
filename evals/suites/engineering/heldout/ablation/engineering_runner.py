"""Run one registered held-out engineering arm with the original protected black-box grader."""
import json
import os
from pathlib import Path
import subprocess
import time

from arms import configure, settings
from harbor_snapshot import file_sha256, task_sha256


def attach_journal(trial,stream,prompt,prompt_sha256):
    invoke=trial.client.invoke
    def event(state,**fields):
        stream.write(json.dumps({"kind":"cli","state":state,"unix":time.time(),**fields},allow_nan=False)+"\n")
        stream.flush()

    def call(argv,stdin):
        # The private project already archives the exact prompt. Keep flags and Work commands, identify that prompt by hash.
        event("started",argv=["<registered prompt>" if arg==prompt else arg for arg in argv],prompt_sha256=prompt_sha256)
        try:
            result=invoke(argv,stdin)
        except BaseException as error:
            event("interrupted",error_type=type(error).__name__)
            raise
        event("returned",exit_code=result.returncode)
        return result
    trial.client.invoke=call


def run_cell(cell, fixture, context, trial_dir):
    if cell["track"]!="engineering" or cell["condition"]!="delivery" or cell["product"]!="kiana":
        raise ValueError("wrong engineering cell")
    reg=context.registration
    if (cell not in reg["ledger"]["trials"] or fixture!=reg["fixtures"]["engineering"][cell["task"]]
            or (context.image,context.network,context.base_url)!=(reg["image_id"],reg["network"],reg["gateway"])
            or context.binary_sha256!=reg["actor_cli"]["expected_sha256"] or reg["actor_effort"]!="high"
            or reg["arms"].get(cell["arm"])!=settings(cell["arm"])
            or file_sha256(Path(context.native.__file__))!=reg["helpers"]["common_native_work_sha256"]
            or os.path.lexists(context.trace_root/("kiana__"+cell["trial_id"]))):
        raise ValueError("unbound engineering cell, runtime, or trace")
    if (not (trial_dir/"dispatch.json").is_file() or trial_dir.name!=cell["trial_id"]
            or trial_dir.resolve()!=(context.data_root/reg["result_root"]/cell["result_dir"]).resolve()):
        raise ValueError("unclaimed engineering identity")
    if any(os.path.lexists(trial_dir/name) for name in ("actor","engineering-events.jsonl","receipt.json",
             "actor-outcome.json","external_grade.json","engineering-start.json")):
        raise FileExistsError("engineering trial has prior evidence")
    task=context.data_root/fixture["path"]
    for name,key in (("prompt.txt","prompt_sha256"),("grader.py","grader_sha256"),("control.json","control_sha256"),
                     ("identity.json","identity_sha256")):
        if file_sha256(task/name)!=fixture[key]:
            raise ValueError("registered engineering input changed: "+name)
    if task_sha256(task/"source")!=fixture["tree_sha256"]:
        raise ValueError("registered engineering starter tree changed")
    limit=context.registration["wall_clock"]["engineering"]["seconds"]
    if limit!=5400:
        raise ValueError("unexpected engineering budget")
    with (trial_dir/"engineering-start.json").open("x") as f:
        json.dump({"trial_id":cell["trial_id"],"started_unix":time.time()},f)
    start=time.monotonic()
    tag="kiana__"+cell["trial_id"]
    factory=getattr(context,"trial_factory",None) or context.native.DockerTrial
    trial=factory(task/"source",trial_dir/"actor","kiana",cell["model"],context.image,
                  context.base_url.rstrip("/")+"/trial/"+tag,limit,context.network,"high")
    row={"turn":None,"status":"unclassified_error","reward":None,"on_time_full":None,
         "project_identity":{"path":str(task/"identity.json"),"sha256":fixture["identity_sha256"]}}
    prompt=(task/"prompt.txt").read_text(encoding="utf-8")
    with (trial_dir/"engineering-events.jsonl").open("x",encoding="utf-8") as journal:
        attach_journal(trial,journal,prompt,fixture["prompt_sha256"])
        configure(trial,"engineering",cell["arm"])
        trial.deadline=time.monotonic()+limit
        try:
            row["turn"]=trial.client.turn(prompt,work="A")
            if time.monotonic()<=trial.deadline:
                row["status"]="completed"
            else:
                row.update(status="agent_timeout",on_time_full=False)
        except subprocess.TimeoutExpired:
            row["status"]="agent_timeout"
            row["on_time_full"]=False
        except context.native.NativeProtocolError as error:
            row["error_type"]=type(error).__name__
        except (ValueError,OSError,subprocess.SubprocessError) as error:
            row["error_type"]=type(error).__name__
    row["actor_seconds"]=time.monotonic()-start
    row["actor_finished_unix"]=time.time()
    row["actor_status"]=row["status"]
    with (trial_dir/"actor-outcome.json").open("x",encoding="utf-8") as stream:
        json.dump(row,stream,indent=2,allow_nan=False)
        stream.write("\n")
    trial.deadline=None
    grade_start=time.monotonic()
    try:
        grade=trial.grade(task)
    except (ValueError,RuntimeError,OSError,subprocess.SubprocessError) as error:
        row.update(status="unclassified_error",grade_error=type(error).__name__,grade_seconds=time.monotonic()-grade_start,
                   evidence=str(trial_dir/"actor-outcome.json"))
        return row
    checks=grade.get("checks") if isinstance(grade,dict) else None
    grade_file=trial_dir/"external_grade.json"
    with grade_file.open("x",encoding="utf-8") as stream:
        json.dump(grade,stream,indent=2,allow_nan=False)
        stream.write("\n")
    row.update(grade_seconds=time.monotonic()-grade_start,evidence=str(grade_file),grade_sha256=file_sha256(grade_file))
    if (not isinstance(grade,dict) or type(grade.get("passed")) is not bool or not isinstance(checks,list) or not checks
            or not all(isinstance(c,dict) and isinstance(c.get("id"),str) and type(c.get("passed")) is bool for c in checks)
            or len(set(c["id"] for c in checks))!=len(checks) or grade["passed"]!=all(c["passed"] for c in checks)):
        row.update(status="unclassified_error",grade_error="invalid_independent_grade")
        return row
    row.update(reward=int(grade["passed"]),checks_passed=sum(c["passed"] for c in checks),checks_total=len(checks))
    if row["status"]=="completed":
        row["on_time_full"]=grade["passed"]
    return row
