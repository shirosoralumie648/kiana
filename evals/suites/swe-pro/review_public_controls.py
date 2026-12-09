"""Read-only review of frozen SWE tasks for one explicitly authorized public-verifier retry."""
import argparse
from collections import Counter
from contextlib import contextmanager
import fcntl
import hashlib
import json
from pathlib import Path
import sys

import public_verifier as public
from controls import CURRENT_VERIFIER, LEGACY_VERIFIER, controls_verifier, verifier_command
from prepare import IMAGE_LOCK, REGISTRY, SELECTION, SOURCE, read_lock, verify_inputs
from recover_queue import recent_state

ROOT=Path("/data/kiana-evals/runs/swe-pro-six-high-suite-dec01")
TRACE=Path("/data/kiana-evals/wiretap/isolated-actors-dec01")
ERRORS=(OSError,ValueError,TypeError,KeyError,IndexError,AttributeError)


proof_sha=public.review_digest


@contextmanager
def observed_task(work):
    """Inspect under a shared task lock when one already exists; never create an experiment file."""
    path=work/".task.lock"
    if path.is_symlink():
        raise ValueError("unexpected task lock symlink")
    if not path.exists():
        yield
        return
    with path.open("rb") as lock:
        try:
            fcntl.flock(lock,fcntl.LOCK_SH|fcntl.LOCK_NB)
        except BlockingIOError:
            raise ValueError("task currently has an owner") from None
        yield


def check_pair(path,row,image,task):
    from swe_results import required_groups, verifier
    groups=required_groups(public.json_file(task/"tests/config.json"))
    refs={}
    for kind in ("oracle","nop"):
        location=path/kind
        check_files=("result.json","invocation.json","verifier.log",*public.RAW)
        public.check(not location.is_symlink() and all((location/n).is_file() and not (location/n).is_symlink()
                     for n in check_files),"incomplete v2 control evidence")
        inv=public.json_file(location/"invocation.json")
        expected=verifier_command(task,image,kind,None,CURRENT_VERIFIER)
        public.check(inv["argv"]==expected and type(inv.get("timeout_seconds")) is int and inv["timeout_seconds"]>0,
                     "different v2 verifier invocation")
        record,verified,_=verifier(location,row["id"],image,kind,groups)
        public.check(record.get("verifier_protocol")==CURRENT_VERIFIER and record["reward"]=="0"
                     and record["verified"] is (kind=="nop") and not verified["full"], "expected consistent gold=0 and nop=0")
        refs[kind]={"passed":verified["passed"],"required":verified["required"],"evidence":verified["evidence"]}
    return refs


def eligibility(work,row,image,matrix,task,trace_root):
    """Compute the same proof during a dry scan or under both locks immediately before registration."""
    for name in (public.NAME,"upstream-verifier-registration.json"):
        p=work/name
        public.check(not p.exists() and not p.is_symlink(),"task already registered or previously reserved")
    controls=work/"controls"
    public.check(not controls.is_symlink(),"unexpected controls directory")
    attempts=sorted(controls.glob("attempt-*"))
    public.check(attempts,"no local controls yet")
    public.check(all(p.is_dir() and not p.is_symlink() and p.name==f"attempt-{i:03d}"
                     for i,p in enumerate(attempts,1)), "incomplete control attempt sequence")
    # Earlier v1 failures may already have received their normal v2 retry. An unresolved/extra
    # attempt or past successful candidate admission needs human review.
    for i,path in enumerate(attempts):
        pair=[]
        for kind in ("oracle","nop"):
            file=path/kind/"result.json"
            public.check(file.is_file() and not file.is_symlink(),"missing or partial control attempt")
            r=public.json_file(file)
            public.check((r.get("task"),r.get("image"),r.get("control"))==(row["id"],image,kind)
                         and type(r.get("verified")) is bool,"unbound control attempt")
            pair.append(r)
        profile=controls_verifier(pair)
        if i+1<len(attempts):
            public.check(profile==LEGACY_VERIFIER and not all(r["verified"] for r in pair),
                         "previous nonlegacy, successful, or public controls")
        else:
            public.check(profile==CURRENT_VERIFIER,"await normal v1-to-v2 review or investigate existing public attempts")
    root=work.parent.parent
    recpath=root/"recovery.json"
    public.check(recpath.is_file(),"missing previously bound trace root")
    recovery=public.json_file(recpath)
    public.check(trace_root.is_dir() and recovery.get("wiretap_root")==str(trace_root.resolve())
                 and recovery.get("protocol_sha256")==public.digest(root/"protocol.json"),"unbound trace directory or recovery ledger")
    target=dict(row=row,image=image,work=work,matrix=matrix)
    queue=public.json_file(root/"queue.json") if (root/"queue.json").is_file() else {}
    state=recent_state(target,queue,recovery.get("tasks",{}).get(row["id"],{}))
    public.check(state.get("status") in ("control_review","control_mismatch","awaiting_disk","awaiting_actor_disk")
                 and state.get("matrix")==str(matrix), "scheduler state requires separate review")
    if state.get("evidence"):
        public.check(Path(state["evidence"]).resolve()==attempts[-1].resolve(),"scheduler points to a different control attempt")
    identity,cells=public.identity(work,row["id"],image,row["task_tree"],task.resolve()/"task.toml")
    public.check(matrix.resolve()==Path(identity["matrix"]) and not matrix.is_symlink()
                 and (not matrix.exists() or matrix.is_dir() and all(p.name==".lock" for p in matrix.iterdir()))
                 and not (work/"matrix.log").exists(), "matrix, actor work or prior dispatch already present")
    for i,r in enumerate(cells):
        for key in (identity["master_trial_ids"][i],identity["native_trial_ids"][i]):
            trace=trace_root/(r["product"]+"__"+key)
            public.check(not trace.exists() and not trace.is_symlink(),"a registered candidate already has wire evidence")
    refs=check_pair(attempts[-1],row,image,task)
    return {"schema":1,"stage":"v2_gold_and_noop_both_zero_before_first_actor","task":row["id"],"image":image,
            "suite_protocol_sha256":identity["suite_protocol_sha256"],"task_toml_sha256":identity["task_toml_sha256"],
            "task_tree":row["task_tree"],"controls":str(attempts[-1]),"evidence":refs,
            "master_trial_ids":identity["master_trial_ids"],"native_trial_ids":identity["native_trial_ids"],
            "wiretap_root":str(trace_root.resolve()),"native_candidate_evidence":False,"wire_requests_observed":False}


def scan(root,checkout=SOURCE,trace_root=TRACE,image_lock=IMAGE_LOCK):
    root=root.resolve(); checkout=checkout.resolve()
    source=public.json_file(SELECTION)
    verify_inputs(checkout,source)
    images=read_lock(source,image_lock)
    frozen=public.json_file(root/"protocol.json")
    public.check(frozen["source"]==source["revision"] and len(source["tasks"])==66 and
                 {r["id"]:images[r["id"]]["image_digest"] for r in source["tasks"]}==frozen["images"],
                 "scan requires the original 66-task suite")
    queue=[]; rest=[]
    for row in source["tasks"]:
        key=row["id"]; image=REGISTRY+"@"+frozen["images"][key]
        short=hashlib.sha256(key.encode()).hexdigest()[:16]
        work=root/"tasks"/short; matrix=work/(root.name+"-"+short)
        try:
            with observed_task(work):
                proof=eligibility(work,row,image,matrix,checkout/"v2/tasks"/key,trace_root)
            sha=proof_sha(proof)
            argv=[sys.executable,"-B",str(Path(__file__).with_name("run_suite.py").resolve()),"--output",str(root),
                  "--checkout",str(checkout),"--image-lock",str(image_lock.resolve()),"--wiretap-root",str(trace_root.resolve()),
                  "--tools-image",frozen["tools_image"],"--network",frozen["network"],"--base-url",frozen["gateway"],
                  "--timeout",str(frozen["timeout"]),"--only-task",key,"--retry-controls",
                  "--verifier-profile","upstream-public","--public-review-sha256",sha]
            queue.append({"task":key,"split":row["split"],"proof_sha256":sha,"proof":proof,"argv":argv})
        except ERRORS as e:
            rest.append({"task":key,"split":row["split"],"reason":str(e)})
    return {"schema":1,"mode":"review_only","planned_tasks":66,"eligible":queue,"excluded":rest,
            "excluded_by_reason":dict(Counter(x["reason"] for x in rest))}


def main():
    p=argparse.ArgumentParser(description=__doc__)
    p.add_argument("--scan",action="store_true",help="inspect the original 66 tasks; emits JSON only, without dispatch")
    p.add_argument("--output",type=Path,default=ROOT,help="frozen suite directory to inspect read-only")
    p.add_argument("--checkout",type=Path,default=SOURCE)
    p.add_argument("--wiretap-root",type=Path,default=TRACE)
    p.add_argument("--image-lock",type=Path,default=IMAGE_LOCK)
    a=p.parse_args()
    result=scan(a.output,a.checkout,a.wiretap_root,a.image_lock) if a.scan else {"mode":"disabled","eligible":[]}
    print(json.dumps(result,indent=2,ensure_ascii=False))


if __name__=="__main__":
    main()
