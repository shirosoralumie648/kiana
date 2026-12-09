"""Run the missing paired Work calibration blocks, preserving previously scheduled identities."""

import argparse
from concurrent.futures import ThreadPoolExecutor
import json
import os
from pathlib import Path
import subprocess
import sys

from harbor_receipts import write_json
from harbor_snapshot import task_sha256


def main(args):
    tools=Path(__file__).resolve().parent
    suites=tools.parent/"suites"
    models={"deepseek":"workbuddy/deepseek-v4.1-flash","glm":"workbuddy/glm-5.3-flash"}
    jobs=[]
    for task,short in (("incident-research","incident"),("schema-update","schema"),("export-import","export-import"),
                       ("recover-import","recover-import")):
        for route,model in models.items():
            tag=f"switch-{short}-{route}-high-a"
            jobs.append(dict(id=tag,track="switch",task=task,model=model,level="high",cells=6))
    for level in ("high","ultra","low"):
        for route,model in models.items():
            jobs.append(dict(id=f"queue-{route}-{level}-cal-a",track="engineering",task="durable-queue",
                             model=model,level=level,cells=3))
    args.output.mkdir(parents=True,exist_ok=False)
    specs={j["task"]:task_sha256(suites/("work-switch" if j["track"]=="switch" else "engineering")/j["task"]) for j in jobs}
    write_json(args.output/"plan.json",{"jobs":jobs,"suite_hashes":specs,"preexisting_runs":[j["id"] for j in jobs
               if (args.run_root/j["id"]).exists()],"new_switch_timeout":480,"new_queue_timeout":900})
    def run(job):
        output=args.run_root/job["id"]
        if output.exists():
            return "already_scheduled"
        shared=["--output",str(output),"--model",job["model"],"--reasoning-effort",job["level"],
                "--base-url",args.base_url,"--network",args.network,"--wiretap-root",str(args.wiretap_root),
                "--env-file",str(args.env_file)]
        if job["track"]=="switch":
            cmd=[sys.executable,"-B",str(tools/"run_native_switch.py"),"--suite",str(suites/"work-switch"/job["task"]),
                 "--timeout","480","--concurrency","2",*shared]
            receipt=output/"execution_report.json"
        else:
            cmd=[sys.executable,"-B",str(tools/"run_engineering_calibration.py"),"--timeout","900",*shared]
            receipt=output/"report.json"
        with (args.output/(job["id"]+".log")).open("x") as fp: subprocess.run(cmd,stdout=fp,stderr=subprocess.STDOUT)
        if not receipt.exists():
            return "infrastructure_review"
        summary=json.loads(receipt.read_text())["first"]
        return "recorded" if summary["started_trials"]==job["cells"] else "incomplete"
    with ThreadPoolExecutor(max_workers=args.workers) as pool:
        result=dict(zip([j["id"] for j in jobs],pool.map(run,jobs)))
    write_json(args.output/"dispatch.json",result)
    return int(any(s in ("incomplete","infrastructure_review") for s in result.values()))


if __name__=="__main__":
    p=argparse.ArgumentParser(description=__doc__)
    for k in ("output","run-root","wiretap-root","env-file"):p.add_argument("--"+k,type=Path,required=True)
    for k in ("network","base-url"):p.add_argument("--"+k,required=True)
    p.add_argument("--workers",type=int,default=2)
    os.umask(0o077)
    raise SystemExit(main(p.parse_args()))
