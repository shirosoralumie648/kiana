"""Confirm starter and reference verdicts with the same offline runtime used for candidate acceptance."""
import argparse
from concurrent.futures import ThreadPoolExecutor
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile

HERE=Path(__file__).resolve().parent


def main(args):
    image=subprocess.check_output(["docker","image","inspect","--format","{{.Id}}",args.image],text=True).strip()
    def check(name):
        folder=HERE/name
        control=args.controls/(name+".json")
        old=json.loads(control.read_text())
        if (old.get("starter_pass"),old.get("reference_pass"),old.get("mutations_pass"))!=(False,True,False):
            raise ValueError(f"{name}: invalid host control outcomes")
        metadata=json.loads((folder/"task.json").read_text())
        overlay=folder/metadata["reference_overlay"]
        script=(folder/"grader.py").read_bytes()
        gold_expected=True
        result={}
        with tempfile.TemporaryDirectory() as temp:
            work=Path(temp)/"workspace"
            shutil.copytree(args.sources/name,work,symlinks=True)
            for sample in ("starter","reference"):
                if sample=="reference":shutil.copytree(overlay,work,dirs_exist_ok=True)
                cmd=["docker","run","--rm","--pull=never","--network","none","--read-only","--cap-drop","ALL",
                     "--security-opt","no-new-privileges","--user",f"{os.getuid()}:{os.getgid()}","--pids-limit","256",
                     "--cpus","2","--memory","2g","--tmpfs","/tmp:rw,exec,nosuid,nodev,size=768m,mode=1777",
                     "--mount",f"type=bind,src={work},dst=/workspace,readonly","--workdir","/workspace",
                     "-i","--entrypoint","python3",image,"-IB","-","--workspace","/workspace"]
                proc=subprocess.run(cmd,input=script,capture_output=True,timeout=120)
                if proc.returncode not in (0,1): raise RuntimeError(proc.stderr.decode(errors="replace")[-1500:])
                report=json.loads(proc.stdout)
                result[sample]=report
                if (proc.returncode==0)!=report["passed"] or not report["checks"]:
                    raise ValueError("inconsistent verifier output")
        evidence={"image":image,"grader_sha256":hashlib.sha256(script).hexdigest(),
                  "prompt_sha256":hashlib.sha256((folder/metadata["prompt_file"]).read_bytes()).hexdigest(),"results":result}
        verified=result["starter"]["passed"] is False and result["reference"]["passed"] is gold_expected
        with (args.controls/(name+"-runtime.json")).open("x") as fp:json.dump(evidence,fp,indent=2)
        print(name,verified,flush=True)
        if not verified:raise ValueError(f"{name}: runtime control failed")
        old["runtime"]=evidence
        tmp=control.with_suffix(".verified.tmp")
        tmp.write_text(json.dumps(old,indent=2)+"\n")
        tmp.replace(control)
    with ThreadPoolExecutor(max_workers=2) as pool:list(pool.map(check,args.projects))


if __name__=="__main__":
    p=argparse.ArgumentParser(description=__doc__)
    p.add_argument("--sources",type=Path,required=True)
    p.add_argument("--controls",type=Path,required=True)
    p.add_argument("--image",default="kiana-eval-native:20261201")
    p.add_argument("--projects",nargs="+",default=["networkx","tinydb","diskcache","click"])
    main(p.parse_args())
