"""Per-task registration for the official public verifier on an otherwise isolated SWE run."""
import hashlib
import ast
import json
import os
from pathlib import Path
import re
import sys
import tempfile
import time

TOOLS=Path(__file__).resolve().parents[2]/"tools"
if str(TOOLS) not in sys.path:
    sys.path.insert(0,str(TOOLS))
from eval_manifest import index_plan, trial_id

PUBLIC_VERIFIER={"version":3,"shell":["/bin/bash","-c"],"network":"bridge"}
NAME="verifier-registration.json"
RAW=("reward.txt","output.json","run-script-stdout.txt","run-script-stderr.txt","runtime-paths.txt")


def check(value,message):
    if not value:
        raise ValueError(message)


def digest(path):
    h=hashlib.sha256()
    with path.open("rb") as stream:
        for buf in iter(lambda:stream.read(1024**2),b""):
            h.update(buf)
    return h.hexdigest()


def json_file(path):
    return json.loads(path.read_bytes())


def declaration(task_toml):
    try:
        import tomllib as toml
    except ImportError:  # Host Python 3.10 ships the TOML parser as a system package.
        import toml
    value=toml.loads(task_toml.read_text(encoding="utf-8"))
    check(value.get("verifier",{}).get("network_mode")=="public","upstream verifier has no public network declaration")
    return value


def identity(work,task_id,image,task_tree,manifest):
    work=work.resolve()
    root=work.parent.parent
    manifest=Path(manifest)
    short=hashlib.sha256(task_id.encode()).hexdigest()[:16]
    check(work==root/"tasks"/short,"registration outside frozen task directory")
    suite_path=root/"protocol.json"
    suite=json_file(suite_path)
    check(re.fullmatch(r"ghcr\.io/scaleapi/swe-bench_pro-v2@sha256:[0-9a-f]{64}",image)
          and suite["images"][task_id]==image.split("@")[1] and task_id not in suite["external_matrices"],
          "image/task not owned by this frozen suite")
    check(manifest.is_absolute() and manifest.name=="task.toml" and manifest.parent.name==task_id
          and not manifest.is_symlink(),"wrong upstream task declaration")
    doc=declaration(manifest)
    check(doc["task"]["name"]=="swebench-pro/"+task_id,"wrong declared task name")
    selected=json_file(Path(__file__).with_name("selection.json"))
    row=next((r for r in selected["tasks"] if r["id"]==task_id),None)
    check(row and row["task_tree"]==task_tree and suite["source"]==selected["revision"],"source tree or revision disagrees")
    # Bind the task.toml bytes to the official checksum manifest and the already-frozen upstream checksum.
    source=manifest.parent.parent.parent
    sums=source/"SHA256SUMS"
    check(digest(sums)==selected["source_checksums_sha256"],"upstream content manifest changed")
    relative=manifest.relative_to(source).as_posix()
    expected=[line.split("  ",1)[0] for line in sums.read_text().splitlines() if line.endswith("  "+relative)]
    toml_hash=digest(manifest)
    check(expected==[toml_hash],"task declaration is not the frozen upstream blob")
    matrix=work/(root.name+"-"+short)
    plan=suite["plan"]
    full=index_plan(plan)
    cells=[r for r in full.values() if r["task"]==task_id]
    check(plan["run_id"]==root.name and len(cells)==6 and len({(r["product"],r["condition"]) for r in cells})==6
          and all(r["suite"]=="swe-pro-v2-"+row["split"] and r["repeat"]==1 for r in cells),"wrong six frozen trials")
    return {"schema":1,"task":task_id,"task_tree":task_tree,"source_revision":suite["source"],"image":image,
            "matrix":str(matrix),"suite_protocol_sha256":digest(suite_path),"task_toml":str(manifest),
            "task_toml_sha256":toml_hash,"master_trial_ids":[r["trial_id"] for r in cells],
            "native_trial_ids":[trial_id(matrix.name,r) for r in cells],"verifier_protocol":PUBLIC_VERIFIER,
            "actor_network":suite["network"]},cells


def read_registration(work,task_id,image):
    path=work/NAME
    check(path.is_file() and not path.is_symlink(),"missing task-scoped public verifier registration")
    rec=json_file(path)
    expected,_=identity(work,task_id,image,rec["task_tree"],rec["task_toml"])
    check(all(rec.get(k)==v for k,v in expected.items()),"changed public verifier registration identity")
    here=Path(rec["controls"])
    check(here.parent==work.resolve()/"controls" and re.fullmatch(r"attempt-[0-9]{3}",here.name)
          and not here.is_symlink() and not here.parent.is_symlink(),"invalid registered fresh controls directory")
    witness=rec.get("prior_registration_sha256")
    if witness:
        check(digest(work/"upstream-verifier-registration.json")==witness,"upstream preregistration changed")
    if rec.get("v2_review") is not None:
        proof=rec["v2_review"]
        check(proof["task"]==task_id and proof["image"]==image and rec["v2_review_sha256"]==review_digest(proof),
              "original v2 automatic review binding changed")
    return rec,digest(path)


def review_digest(proof):
    return hashlib.sha256(json.dumps(proof,sort_keys=True,separators=(",",":"),allow_nan=False).encode()).hexdigest()


def register(work,row,image,matrix,task,trace_root,*,review=None):
    existing=work/NAME
    if existing.exists():
        rec,_=read_registration(work,row["id"],image)
        check(Path(rec["matrix"])==matrix.resolve() and Path(rec["task_toml"])==task.resolve()/"task.toml",
              "registered matrix or checkout differs")
        return
    identity_data,cells=identity(work,row["id"],image,row["task_tree"],task.resolve()/"task.toml")
    check(matrix.resolve()==Path(identity_data["matrix"]),"registration does not own matrix")
    check(not matrix.is_symlink() and (not matrix.exists() or
          (matrix.is_dir() and all(p.name==".lock" for p in matrix.iterdir()))),"matrix or candidate already started")
    check(trace_root.is_dir() and not any((trace_root/(r["product"]+"__"+n)).exists()
          for r,n in zip(cells,identity_data["native_trial_ids"])),"missing trace root or prior candidate requests")
    folder=work/"controls"
    old=sorted(folder.glob("attempt-*"))
    check(not folder.is_symlink() and all(p.name==f"attempt-{i:03d}" and p.is_dir() and not p.is_symlink()
          for i,p in enumerate(old,1)),"ambiguous control attempt history")
    new=folder/f"attempt-{len(old)+1:03d}"
    check(not new.exists() and not new.is_symlink(),"registered new controls already exist")
    evidence=work/"upstream-verifier-registration.json"
    if evidence.exists():
        before=json_file(evidence)
        for k in ("task","task_tree","image","source_revision","actor_network"):
            check(before.get(k)==identity_data[k],"diagnostic preregistration identity mismatch")
        for k in ("master_trial_ids","native_trial_ids"):
            check(sorted(before[k])==sorted(identity_data[k]),"diagnostic preregistration trial identity mismatch")
        check(before.get("existing_native_attempts")==before.get("existing_model_traces")==0
              and before["manifest"]["sha256"]==identity_data["task_toml_sha256"],"wrong preregistration witness")
    record={**identity_data,"controls":str(new.resolve()),"registered_unix":time.time(),
            "prior_registration_sha256":digest(evidence) if evidence.exists() else None}
    if review is not None:
        record.update(v2_review=review,v2_review_sha256=review_digest(review))
    # The caller holds both native dispatch and task locks. Publish complete JSON atomically.
    with tempfile.NamedTemporaryFile(dir=work,mode="w",delete=False) as stream:
        json.dump(record,stream,indent=2);stream.write("\n")
    temp=Path(stream.name)
    try:
        os.link(temp,existing)
    finally:
        temp.unlink()


def required_names(task):
    config=json_file(task/"tests/config.json")
    names=set()
    for key in ("fail_to_pass","pass_to_pass"):
        group=config[key]
        if isinstance(group,str):
            try:
                group=json.loads(group)
            except ValueError:
                group=ast.literal_eval(group)
        check(isinstance(group,list) and all(isinstance(s,str) and s for s in group),"invalid upstream test labels")
        names.update(group)
    check(names,"public verifier requires nonempty upstream checks")
    return names


def validated_pair(work,task_id,image):
    rec,sha=read_registration(work,task_id,image)
    directory=Path(rec["controls"])
    from controls import verifier_command
    task=Path(rec["task_toml"]).parent
    names=required_names(task)
    results=[]
    for kind,reward in (("oracle","1"),("nop","0")):
        location=directory/kind
        r=json_file(location/"result.json")
        inv=json_file(location/"invocation.json")
        check(not location.is_symlink() and not (location/"result.json").is_symlink()
              and not (location/"invocation.json").is_symlink(),"unexpected public control symlink")
        check(r["control"]==kind and r["task"]==task_id and r["image"]==image and r["verifier_protocol"]==PUBLIC_VERIFIER
              and r["verifier_registration_sha256"]==sha and r["reward"]==reward and r["verified"] is True
              and r["consistent"] is True and type(r["required"]) is int and r["required"]>0
              and type(r["passed"]) is int and 0<=r["passed"]<=r["required"]
              and type(r["exit_code"]) is int and (r["passed"]==r["required"])==(r["exit_code"]==0)==(reward=="1"),
              "unqualified registered official control")
        check(inv["task"]==task_id and inv["image"]==image and inv["kind"]==kind
              and inv["verifier_registration_sha256"]==sha and inv["verifier_protocol"]==PUBLIC_VERIFIER
              and inv["argv"]==verifier_command(task,image,kind,None,PUBLIC_VERIFIER),
              "different public verifier invocation")
        check(set(r["artifacts_sha256"])==set(RAW) and all((location/n).is_file() and not (location/n).is_symlink()
              and digest(location/n)==r["artifacts_sha256"][n] for n in RAW),"registered public verifier artifacts changed")
        check((location/"reward.txt").read_text().strip()==reward,"public verifier reward changed")
        tests=json_file(location/"output.json")["tests"]
        check(isinstance(tests,list),"invalid official output")
        passed={t.get("name") for t in tests if t.get("status")=="PASSED"}
        check(r["required"]==len(names) and r["passed"]==len(names & passed),
              "registered control failed independent required-label replay")
        results.append(r)
    check(results[0]["required"]==results[1]["required"],"public controls used different required sets")
    return directory,results,sha
