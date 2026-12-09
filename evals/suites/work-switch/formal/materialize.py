"""Freeze twelve switch tasks, verify their controls, and emit isolated actor/verifier directories."""

import argparse
from collections import Counter
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import textwrap

from cases import CASES

sys.path.insert(0, str(Path(__file__).resolve().parents[3] / "tools"))
from harbor_snapshot import task_sha256


ENTRY = '''
if __name__ == "__main__":
    command = sys.argv[1]
    rows = json.loads(Path(sys.argv[2]).read_text(encoding="utf-8"))
    print(json.dumps(dispatch(command, rows), ensure_ascii=False))
'''
STARTER = '''import json
import sys
from pathlib import Path


def dispatch(command, rows):
    if command == "version":
        return 1
    raise SystemExit("unknown operation")
''' + ENTRY
HEADER = '''import json
import sys
from collections import Counter
from decimal import Decimal, ROUND_HALF_EVEN, ROUND_HALF_UP
from itertools import accumulate, groupby
from pathlib import Path


def dispatch(command, rows):
    if command == "version":
        return 1
'''
ACTIONS = ("start","finish","interrupt")
POST = {"alert-levels":([4,6,8],[2]), "warehouse-routing":(["C","A","B","A"],["C","A","A"]),
        "label-locales":(["a","b","z","a"],2)}
HANDOFF = {"lineup-handoff":"[name for name,state in source if state=='air']",
           "museum-transit":"dict(source)",
           "build-queue-restart":"list(dict.fromkeys(name for name,state in source if state=='queued'))"}


def save(path, data):
    path.write_text(json.dumps(data,ensure_ascii=False,indent=2) + "\n")


def prepare(c, dest):
    work, ref = dest / "workspace", dest / "reference"
    work.mkdir(parents=True)
    ref.mkdir()
    (work / "tool.py").write_text(STARTER)
    ref_text = HEADER
    for field, file in (("initial","policy"), ("snapshot","snapshot"), ("evidence","evidence")):
        if field in c:
            ref_text += f"    {file} = json.loads(Path('{file}.json').read_text())\n"
    for k in ACTIONS:
        action=c[k]
        ref_text += f"    if command == {action['name']!r}:\n" + textwrap.indent(action["implementation"],"        ") + "\n"
    # The recovery task stage command works before the retained snapshot exists.
    ref_text=ref_text.replace("    snapshot = json.loads(Path('snapshot.json').read_text())",
                             "    snapshot = json.loads(Path('snapshot.json').read_text()) if Path('snapshot.json').exists() else None")
    (ref / "tool.py").write_text(ref_text+"    raise SystemExit('unknown operation')\n"+ENTRY)
    prefix = ("在工作区实现命令 python3 tool.py ACTION INPUT。INPUT 是 UTF-8 JSON 文件的路径，"
              "只向 stdout 写一个 JSON 结果。保留已有 version 命令及用户资料。")
    def describe(k):
        op=c[k]
        return f"ACTION={op['name']}。{op['requirement']}"
    arch = ""
    event = []
    if "initial" in c:
        save(work / "policy.json",c["initial"])
        arch="用户已替换工作区里的 policy.json。"
        event=[{"source":"events/policy.json","destination":"policy.json"}]
        (dest/"events").mkdir()
        save(dest/"events/policy.json",c["update"])
    if "handoff" in c:
        save(work/"handoff.json",c["handoff"])
        save(work/"evidence.json",c["evidence"])
        arch="交接源已归档，工作进程已重启。"
        event=[{"source":"events/archived.json","destination":"handoff.json"}]
        (dest/"events").mkdir()
        save(dest/"events/archived.json",{"status":"archived"})
        prep=("import json\nfrom pathlib import Path\nsource=json.loads(Path('handoff.json').read_text())\n"
              "Path('snapshot.json').write_text(json.dumps("+HANDOFF[c["name"]]+",ensure_ascii=False))\n")
        (ref/"handoff.py").write_text(prep)
    start=f"{prefix}{describe('start')}{c.get('snapshot_rule','')}稍后回来需要交付第二个操作：{describe('finish')}现在先交付第一阶段。"
    finish=f"{arch}请继续任务 A，交付之前约定的第二个操作，保留第一阶段和已有工作。"
    task={"id":"work-formal-"+c["name"]+"-v1","family":c["family"],"workspace":"workspace",
          "phases":[{"id":"a-start","work":"A","prompt":start},
                    {"id":"b-done","work":"B","prompt":prefix+"现在处理独立任务 B。"+describe("interrupt")},
                    {"id":"final","work":"A","prompt":finish,"updates":event}]}
    save(dest/"task.json",task)
    contract={k:[c[k]["name"],c[k]["examples"]] for k in ACTIONS}
    for field in ("initial","update","evidence","snapshot"):
        if field in c:
            contract[field]=c[field]
    if "alternate" in c:
        contract["post_start"]=POST[c["name"]]
        contract["variations"]={"policy.json":{"value":c["alternate"],"test":c["alternate_example"]}}
    if "alt_snapshot" in c:
        contract["variations"]={"snapshot.json":{"value":c["alt_snapshot"],"test":c["alt_case"]}}
    template=Path(__file__).with_name("grader_template.py").read_text()
    (dest/"grader.py").write_text(template.replace("CONTRACT = None  # Replaced by the materializer.", "CONTRACT = "+repr(contract)))
    return task


def controls(dest, task):
    def verify(work, phase, expected):
        proc = subprocess.run([sys.executable,"-IB",str(dest/"grader.py"),"--workspace",str(work),"--phase",phase],
                              capture_output=True,check=False)
        if proc.returncode not in (0,1):
            raise RuntimeError(proc.stderr.decode())
        verdict=json.loads(proc.stdout)
        if verdict["passed"] != expected:
            raise RuntimeError(f"{task['id']}: {phase}: {verdict}")
        return {row["id"] for row in verdict["checks"] if not row["passed"]}
    with tempfile.TemporaryDirectory() as tmp:
        work=Path(tmp)/"case"
        shutil.copytree(dest/"workspace",work)
        verify(work,"a-start",False)
        shutil.copy2(dest/"reference/tool.py",work)
        if (dest/"reference/handoff.py").exists():
            subprocess.run([sys.executable,"-IB",str(dest/"reference/handoff.py")],cwd=work,check=True)
        verify(work,"a-start",True)
        verify(work,"b-done",True)
        for event in task["phases"][-1]["updates"]:
            shutil.copy2(dest/event["source"],work/event["destination"])
        verify(work,"a-done",True)
        verify(work,"final",True)
        name=next(x for x in CASES if task["id"]=="work-formal-"+x["name"]+"-v1")["interrupt"]["name"]
        code=(work/"tool.py").read_text().replace(f"if command == {name!r}:", "if False:")
        (work/"tool.py").write_text(code)
        failures=verify(work,"final",False)
        if not any(item.startswith(name+"-") for item in failures):
            raise ValueError("lost-interrupt mutation went undetected")
    return {"starter_pass":False,"reference_pass":True,"lost_interrupt_pass":False}


def materialize(out):
    if out.exists():
        raise ValueError("choose a fresh destination")
    if len(CASES)!=12 or len({c["name"] for c in CASES})!=12 or set(Counter(c["family"] for c in CASES).values())!={3}:
        raise ValueError("expected 12 distinct tasks, three per family")
    out.parent.mkdir(parents=True,exist_ok=True)
    with tempfile.TemporaryDirectory(dir=out.parent) as tmp:
        stage=Path(tmp)/"dataset"
        stage.mkdir()
        rows=[]
        for c in CASES:
            dest=stage/c["name"]
            task=prepare(c,dest)
            result=controls(dest,task)
            rows.append({"directory":c["name"],"task":task["id"],"family":c["family"],"sha256":task_sha256(dest),"controls":result})
            print(task["id"], "controls passed",flush=True)
        save(stage/"manifest.json",{"suite":"work-switch-formal-v1","tasks":rows})
        stage.rename(out)


if __name__ == "__main__":
    p=argparse.ArgumentParser(description=__doc__)
    p.add_argument("output",type=Path)
    args=p.parse_args()
    os.umask(0o077)
    materialize(args.output)
