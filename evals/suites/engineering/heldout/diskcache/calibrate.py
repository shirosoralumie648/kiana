"""Exercise the empty, reference, and non-resuming implementations through the black-box grader."""
import argparse
import json
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile


def verdict(suite, work):
    result=subprocess.run([sys.executable,"-IB","-","--workspace",str(work)],input=(suite/"grader.py").read_bytes(),capture_output=True)
    if result.returncode not in (0,1):
        raise RuntimeError(result.stderr.decode())
    data=json.loads(result.stdout)
    if bool(result.returncode==0)!=data["passed"]:
        raise ValueError("inconsistent verifier exit")
    return data


def main():
    p=argparse.ArgumentParser(description=__doc__)
    p.add_argument("base",type=Path)
    p.add_argument("output",type=Path)
    args=p.parse_args()
    suite=Path(__file__).resolve().parent
    with tempfile.TemporaryDirectory() as tmp:
        work=Path(tmp)/"work"
        shutil.copytree(args.base,work)
        starter=verdict(suite,work)
        shutil.copytree(suite/"reference",work,dirs_exist_ok=True)
        gold=verdict(suite,work)
        path=work/"diskcache/transfer.py"
        ref=path.read_text()
        mutants={}
        for label,before,after in [
            ("replays-first-page","start = row[0] if row else 0","start = 0"),
            ("loses-tags","cache.set(k, value, expire=ttl, tag=tag)","cache.set(k, value, expire=ttl)"),
            ("skips-integrity","or _digest(records) != envelope.get(\"sha256\")","or False")]:
            if ref.count(before)!=1:
                raise ValueError("mutation site missing")
            path.write_text(ref.replace(before,after))
            mutants[label]=verdict(suite,work)
        verified=not starter["passed"] and gold["passed"] and not any(x["passed"] for x in mutants.values())
        result={"task":"diskcache","starter_pass":starter["passed"],"reference_pass":gold["passed"],
                "mutations_pass":any(x["passed"] for x in mutants.values()),"verified":verified,
                "starter":starter,"reference":gold,"mutations":mutants}
        args.output.parent.mkdir(parents=True,exist_ok=True)
        with args.output.open("x") as out: json.dump(result,out,indent=2)
        print(json.dumps({k:v for k,v in result.items() if k not in ("starter","reference","mutations")}))
        return int(not verified)


if __name__=="__main__":
    raise SystemExit(main())
