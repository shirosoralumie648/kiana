"""Independently read a single preregistered SWE-EVO replay of the original candidate patch."""
import hashlib
import json
import math
import os
from pathlib import Path
import re
import subprocess
from datetime import datetime
from urllib.parse import quote

import dask_orphan
from engineering_overlap import GROUPS, bind_grader, outcomes, project_files


IMAGES={
    "iterative__dvc_3.12.0_3.13.0":"sha256:72c0971fc7d377ba46e3c0324c3e97ef4a01f789df368feb9c6674becfe46742",
    "dask__dask_2023.6.0_2023.6.1":"sha256:a7c81ea80b9be15f560d7f6e6ee93df7baa7d8dd7b9b3fa3921affe8cff7e50b",
}
APPROVED={
    "iterative__dvc_3.12.0_3.13.0":{
        ("deepseek-v4.1-flash","kiana",2):"registry_500",("deepseek-v4.1-flash","kiana",3):"registry_500",
        ("glm-5.3-flash","codex",2):"patch_apply_failed"},
    "dask__dask_2023.6.0_2023.6.1":{
        ("glm-5.3-flash","codex",1):"patch_apply_failed",("glm-5.3-flash","claude-code",1):"patch_apply_failed"}}


def require(ok,message):
    if not ok:
        raise ValueError(message)


def read(path):
    return json.loads(path.read_bytes())


def ref(path,expected=None):
    require(path.is_file() and not path.is_symlink(),"missing regular grading artifact: "+path.name)
    actual={"path":str(path),"sha256":hashlib.sha256(path.read_bytes()).hexdigest()}
    if expected is not None:
        require(expected==actual,"grading evidence binding differs: "+path.name)
    return actual


def grading_paths(directory,task):
    scaffold="candidate-"+hashlib.sha256(os.fsencode(directory.resolve())).hexdigest()[:16]
    logs=directory/"logs"/"run_evaluation"/scaffold/scaffold/task
    return {"preds":directory/scaffold/"preds.json","task":directory/"output_final"/(task+".json"),
            "merged_patch":logs/"patch.diff","run_log":logs/"run_instance.log","upstream_log":directory/"upstream.log",
            "report":logs/"report.json","script":logs/"eval.sh"}


def unchanged_inputs(files,spec,patch,require_merge):
    task=spec["instance_id"]
    require(read(files["task"])==spec and read(files["preds"])=={task:{"model_patch":patch}},
            "official staged verifier task or submitted prediction differs")
    if require_merge or files["merged_patch"].exists():
        require(files["merged_patch"].read_bytes()==(spec["test_patch"]+patch).encode(),"official merged patch differs")


DASK_ENV_TLS = "environment_setup_tls_eof"
ORIGINAL_FAILURES = ("registry_500", "patch_apply_failed", DASK_ENV_TLS)
TERMINAL_UNSCORED = ("same_patch_conflict_reproduced", "same_patch_setup_tls_reproduced",
                     "same_patch_replay_patch_conflict")
DASK_ENV_TID = dask_orphan.RUN + "__glm-5.3-flash__codex__r3"
DASK_ENV_LOG_SHA = "eb751835dbdc10f30c27ddc37c360a5637dbb1c2a4d4ec5651fec23350b74f87"
DASK_ENV_SPEC = {"instance_id": dask_orphan.TASK, "repo": "dask/dask",
                 "base_commit": "853a6b0db11c17c6b36a54057fbd9b240b747919",
                 "environment_setup_commit": "85c99bc20abc382774cfb6e5bf5f2db76ac09378"}


def setup_tls_eof(directory, spec):
    """Recognize a terminal environment-lookup failure before the official instance or tests started."""
    upstream = directory / "upstream.log"
    if (not isinstance(spec, dict) or any(spec.get(k) != v for k, v in DASK_ENV_SPEC.items())
            or not upstream.is_file() or upstream.is_symlink()
            or any(directory.rglob("run_instance.log")) or any(directory.rglob("report.json"))
            or any(directory.rglob("patch.diff")) or any(directory.rglob("eval.sh"))):
        return False
    staged = directory / "output_final" / (spec["instance_id"] + ".json")
    if not staged.is_file() or staged.is_symlink() or read(staged) != spec:
        return False
    text = upstream.read_text(errors="replace").rstrip()
    frames = re.findall(r'File "[^"\n]*/([^/"\n]+\.py)", line \d+, in (\w+)', text.rsplit("Traceback (most recent call last):", 1)[-1])
    expected = [("evaluate_instance.py", "pull_and_retag_instance_images"),
                ("test_spec.py", "make_test_spec"), ("python.py", "get_environment_yml_by_commit")]
    it = iter(frames)
    url = "/" + spec["repo"] + "/" + spec["environment_setup_commit"] + "/continuous_integration/environment-3.10.yaml"
    end = ("requests.exceptions.SSLError: HTTPSConnectionPool(host='raw.githubusercontent.com', port=443): "
           "Max retries exceeded with url: " + url + " (Caused by SSLError(SSLEOFError(8, '[SSL: UNEXPECTED_EOF_WHILE_READING]")
    last = text.splitlines()[-1] if text else ""
    return ("Traceback (most recent call last):" in text and ">>>>> Patch Apply" not in text
            and "All instances run." not in text and all(frame in it for frame in expected)
            and last.startswith(end) and last.endswith("')))"))


def original_setup_tls(directory, spec):
    # Only this original failure was observed and admitted for the additional single-patch replay.
    return (directory.name == "grade-" + DASK_ENV_TID and setup_tls_eof(directory, spec)
            and ref(directory / "upstream.log")["sha256"] == DASK_ENV_LOG_SHA)


def failed_as(files,failure):
    if not files["upstream_log"].is_file():
        return False
    raw=files["upstream_log"].read_text(errors="replace")
    if failure == DASK_ENV_TLS:
        return files["task"].is_file() and original_setup_tls(files["upstream_log"].parent, read(files["task"]))
    if failure=="registry_500":
        return "500 Server Error: Internal Server Error" in raw and "/images/create?" in raw
    if failure=="patch_apply_failed" and files["run_log"].is_file():
        run=files["run_log"].read_text(errors="replace")
        return "Patch Apply Failed" in raw and "Failed to apply patch to container:" in run and "Patch Apply Failed" in run
    return False


def checkout_matches(checkout,revision):
    cmd=["git","-C",str(checkout)]
    head=subprocess.run([*cmd,"rev-parse","HEAD"],capture_output=True,check=False)
    tracked=subprocess.run([*cmd,"diff","--quiet","--no-ext-diff","HEAD","--","SWE-bench"],capture_output=True,check=False)
    require(head.returncode==tracked.returncode==0 and head.stdout.decode().strip()==revision,
            "original upstream grader checkout changed")


def continuation_review(root,plan,job,registration,work):
    """Authorize only an untouched seat in the frozen Dask continuation and the first review of its original failure."""
    require(root.name==dask_orphan.RUN and root.parent.name=="runs" and plan["instance"]==dask_orphan.TASK
            and plan["stage"]=="formal" and plan["timeout_seconds"]==5400,
            "review lies outside the registered Dask continuation")
    admission=root.parent.parent/"jobs/dask-native-continuation-dec01/admission.json"
    require(admission.resolve()==admission,"redirected Dask continuation admission")
    raw=admission.read_bytes()
    digest=hashlib.sha256(raw).hexdigest()
    require(digest==dask_orphan.PINS["admission"],"Dask continuation admission changed")
    admitted=json.loads(raw)
    ids={j["trial_id"] for j in plan["jobs"]}
    before=set(admitted["prior_entered"]);after=set(admitted["untouched"])
    require(admitted["original_run"]==str(root) and admitted["plan_sha256"]==ref(root/"plan.json")["sha256"]
            and registration["plan"]=={"path":str(root/"plan.json"),"sha256":admitted["plan_sha256"]}
            and len(ids)==len(plan["jobs"])==18 and len(before)==len(admitted["prior_entered"])==11
            and len(after)==len(admitted["untouched"])==7 and not before&after and before|after==ids
            and job["trial_id"] in after,"review not bound to one of the original seven unissued Dask seats")
    membership=datetime.fromisoformat(admitted["registered_at"])
    require(membership.tzinfo is not None,"missing Dask admission timezone")
    registered=registration["registered_unix"]
    require(type(registered) in (int,float) and math.isfinite(registered),"invalid Dask review timestamp")
    tid=job["trial_id"]
    actor=root/tid
    old=root/("grade-"+tid)
    artifacts=grading_paths(old,plan["instance"])
    require(membership.timestamp()<= (actor/"receipt.json").stat().st_mtime <= (actor/"candidate.patch").stat().st_mtime
            <= artifacts["upstream_log"].stat().st_mtime <= registered,"Dask actor, original failure and review dates disagree")
    reg_time=(work/"registration.json").stat().st_mtime
    # The host filesystem timestamp can round an instantaneous write down to the current kernel tick.
    require(registered<=reg_time+0.01,"Dask review registration file predates its declared timestamp")
    staged=grading_paths(work/"official",plan["instance"])
    starts=[path.stat().st_mtime for path in (staged["task"],staged["preds"],work/"review.log") if path.exists()]
    require(not starts or max(reg_time,registered)<=min(starts),"Dask review registration follows independent verifier execution")
    require(not list(old.rglob("report.json")) and registration["original_failure"] in ORIGINAL_FAILURES,
            "Dask original grader has a report or an unregistered failure")
    return {"path":str(admission),"sha256":digest}


def read_review(root,plan,job,actor):
    root=Path(root).resolve()
    tid=job["trial_id"]
    require(isinstance(tid,str) and tid==Path(tid).name and tid not in (".",".."),"unsafe candidate ID")
    base=root/"grading-reviews"/tid
    if not base.exists():
        return None
    work=base/"attempt-001"
    require(sorted(p.name for p in base.glob("attempt-*"))==["attempt-001"] and work.resolve()==work,
            "unexpected or redirected grading review attempt")
    regpath=work/"registration.json"
    if not regpath.exists():
        return None
    official=work/"official"
    registration=read(regpath)
    task=plan["instance"]
    require(task in IMAGES and read(root/"plan.json")==plan and read(root/tid/"receipt.json")==actor
            and (root/tid).resolve()==root/tid and (root/("grade-"+tid)).resolve()==root/("grade-"+tid)
            and [j for j in plan["jobs"] if j["trial_id"]==tid]==[job] and not (root/tid/"scored.json").exists(),
            "grading review differs from original run or has primary scoring")
    model=job["model"].removeprefix("workbuddy/")
    key=(model,job["product"],job["repeat"])
    require(tid==f"{root.name}__{model}__{job['product']}__r{job['repeat']}","wrong original review identity")
    admission=None
    if key in APPROVED[task]:
        require(APPROVED[task][key]==registration["original_failure"],"initial failure differs from independent registration")
    else:
        admission=continuation_review(root,plan,job,registration,work)
    if (root/"report.json").exists():
        final=read(root/"report.json")
        original=[r for r in final["rows"] if r["trial_id"]==tid]
        require(len(final["rows"])==final["planned"]==len(plan["jobs"]) and len(original)==1
                and {r["trial_id"] for r in final["rows"]}=={j["trial_id"] for j in plan["jobs"]}
                and all(original[0][k]==v for k,v in job.items()) and original[0]["status"]=="infra_review"
                and original[0]["resolved"] is None and original[0]["on_time_pass"] is None and original[0].get("error_type"),
                "original public matrix lacks an unresolved grading failure")
    require(registration["schema"]==1 and registration["instance"]==task and all(registration[k]==v for k,v in job.items())
            and registration["actor_status"]==actor["status"] and actor["status"] in ("submitted","agent_timeout","product_error")
            and (actor["task"],actor["wiretap_tag"],actor["product"],actor["model"])==(task,tid,job["product"],job["model"])
            and actor["image"]==registration["actor_image"]==plan["image"] and actor["prompt_sha256"]==plan["prompt_sha256"]
            and actor["timeout"]==plan["timeout_seconds"] and actor["requested_effort"]==actor["effective_effort"]==plan["effort"]=="high"
            and type(registration["candidate_attempts_added"]) is int and registration["candidate_attempts_added"]==0
            and registration["source_revision"]==plan["revision"]
            and type(registration["registered_unix"]) in (int,float) and math.isfinite(registration["registered_unix"])
            and actor["profile_sha256"]==plan["files"]["gateway_models.json"],"review actor or original timeout identity differs")
    refs={"grading_review_registration":ref(regpath)}
    if admission:
        refs["review_continuation_admission"]=admission
    data=root.parents[1]
    dataset=data/"datasets/engineering-public-reserve-b"
    checkout=data/"datasets"/("swe-evo-"+plan["revision"][:7])
    python=data/"venvs/swe-evo-official/bin/python"
    grader=Path(__file__).resolve().parents[1]/"suites/engineering/swe-evo/verify.py"
    patchpath=root/tid/"candidate.patch"
    old=grading_paths(root/("grade-"+tid),task)
    for name,path in (("plan",root/"plan.json"),("receipt",root/tid/"receipt.json"),("patch",patchpath),
                      ("grader",grader),("test_package",dataset/"verifier"/task/"task.json"),("original_log",old["upstream_log"])):
        refs["review_original_log" if name=="original_log" else "review_original_"+name]=ref(path,registration[name])
    spec,labels,_,inputs=project_files(root/"plan.json",plan,registration["plan"]["sha256"])
    checkout_matches(checkout,plan["revision"])
    refs["review_upstream_entrypoint"]=ref(checkout/"SWE-bench/evaluate_instance.py",registration["upstream_entrypoint"])
    require(actor["base_commit"]==spec["base_commit"],"candidate base commit differs")
    argv=[str(python),"-B",str(grader),"--checkout",str(checkout),"--dataset",str(dataset),"--instance",task,
          "--patch",str(patchpath),"--output",str(official)]
    require(registration["invocation"]==argv,"review did not invoke the frozen verifier on the original patch")
    goldlog=Path(inputs["gold"]["official_grade"]["path"]).with_name("run_instance.log")
    envs=set(re.findall(r"Environment image (sweb\.env\.[^\s]+) found for "+re.escape(task),goldlog.read_text(errors="replace")))
    image=registration["verifier_image"]
    refs["review_gold_environment_log"]=ref(goldlog,image["gold_log"])
    source=spec["image"].removesuffix(":latest")
    require(image["image_id"]==IMAGES[task] and image["source_ref"]==source+":latest" and envs=={image["env_ref"]}
            and image["instance_ref"]=="sweb.eval.x86_64."+task+":latest" and isinstance(image["repo_digests"],list)
            and image["instance_alias_initial_id"] in (None,IMAGES[task]) and isinstance(image["rootfs_layers"],list)
            and image["rootfs_layers"] and all(re.fullmatch(r"sha256:[0-9a-f]{64}",v) for v in image["rootfs_layers"])
            and any(re.fullmatch(re.escape(source)+r"@sha256:[0-9a-f]{64}",d) for d in image["repo_digests"]),
            "replay image differs from registered official environment")
    patch=patchpath.read_text()
    failure=registration["original_failure"]
    unchanged_inputs(old,spec,patch,failure=="patch_apply_failed")
    require(not old["report"].exists() and failed_as(old,failure),"original exception does not match registered failure")
    if admission:
        original_log=old["upstream_log"].read_text(errors="replace")
        if failure=="registry_500":
            require("docker.errors.APIError: 500 Server Error" in original_log and
                    "fromImage="+quote(spec["image"],safe="") in original_log and
                    not list(old["upstream_log"].parent.rglob("run_instance.log")),"unbound original Dask image-pull failure")
        elif failure=="patch_apply_failed":
            require("All instances run." in original_log and ">>>>> Patch Apply Failed:" in original_log
                    and ">>>>> Patch Apply Failed:" in old["run_log"].read_text(errors="replace") and
                    list(old["upstream_log"].parent.rglob("run_instance.log"))==[old["run_log"]],
                    "incomplete or ambiguous original Dask patch failure")
    old_refs=set()
    for kind in ("task","preds","merged_patch","run_log","upstream_log"):
        if old[kind].is_file():
            refs["review_original_"+kind]=ref(old[kind],registration["original_artifacts"][kind])
            old_refs.add(kind)
    require(set(registration["original_artifacts"])==old_refs and (failure=="patch_apply_failed" or "run_log" not in old_refs),
            "unexpected original grader artifacts")
    reviewed={"disposition":"same_patch_review_pending","original_failure":failure,"refs":refs,"scored":None}
    resultpath=work/"result.json"
    if not resultpath.exists():
        return reviewed
    result=read(resultpath)
    require(result["schema"]==1 and result["trial_id"]==tid and result["registration_sha256"]==refs["grading_review_registration"]["sha256"]
            and type(result["candidate_attempts_added"]) is int and result["candidate_attempts_added"]==0
            and type(result["exit_code"]) is int and type(result["finished_unix"]) in (int,float)
            and math.isfinite(result["finished_unix"]) and result["finished_unix"]>=registration["registered_unix"],
            "review result lacks registration or original candidate identity")
    refs["grading_review_result"]=ref(resultpath)
    refs["review_exit"]=ref(work/"verifier-exit.json")
    exit_doc=read(work/"verifier-exit.json")
    require(type(exit_doc.get("exit_code")) is int and exit_doc=={"exit_code":result["exit_code"]},"review exit differs from verifier")
    if admission:
        require(registration["registered_unix"]<=(work/"verifier-exit.json").stat().st_mtime
                <=result["finished_unix"]+0.01 and result["finished_unix"]<=resultpath.stat().st_mtime+0.01,
                "Dask completion precedes the registered verifier exit")
    files=grading_paths(official,task)
    artifacts=result["artifacts"]
    require(isinstance(artifacts,dict) and set(artifacts)<=set(files)-{"report","script"},"unexpected replay artifact")
    for name in ("task","preds","merged_patch","run_log","upstream_log"):
        if files[name].exists() or artifacts.get(name) is not None:
            require(isinstance(artifacts.get(name),dict) and files[name].resolve()==files[name],"missing or redirected grader proof")
            refs["review_"+name]=ref(files[name],artifacts[name])
    state=result["status"]
    if state in ("graded","patch_apply_failed"):
        unchanged_inputs(files,spec,patch,True)
        require(all(k in refs for k in ("review_task","review_preds","review_merged_patch","review_upstream_log","review_run_log")),
                "independent replay is missing required originals")
    if state=="graded":
        grade=result["official_grade"]
        path=files["report"]
        require(result["exit_code"]==0 and list(official.rglob("report.json"))==[path] and grade["report"]==str(path)
                and type(grade["resolved"]) is bool,"missing unique successful official grade")
        bound=bind_grader(official,task,path,spec,patch,inputs["gold"]["test_script"]["sha256"])
        refs.update(official_grade=bound["official_grade"],review_eval_script=bound["test_script"])
        doc=read(path)[task]
        got=outcomes(doc,labels)
        counts={g:{k:len(v) for k,v in doc["tests_status"][g].items()} for g in GROUPS}
        require(refs["official_grade"]["sha256"]==grade["sha256"] and doc["resolved"] is grade["resolved"]
                and all(v is not None for v in got.values()) and counts==grade["tests"]
                and doc["resolved"] is all(got[g]==labels[g] for g in GROUPS),"grade, named tests or replay receipt differ")
        reviewed.update(disposition="same_patch_official_scored",scored={**job,"status":actor["status"],"resolved":doc["resolved"],
                        "on_time_pass":actor["status"]=="submitted" and doc["resolved"],"grade":grade,"patch_sha256":ref(patchpath)["sha256"]})
    else:
        require(state in ("patch_apply_failed","review_error") and result["official_grade"] is None and
                result["exit_code"]!=0 and not list(official.rglob("report.json")),"unexpected replay outcome or unbound official grade")
        if state=="patch_apply_failed":
            require((failure=="patch_apply_failed" or admission) and failed_as(files,"patch_apply_failed"),"patch conflict did not reproduce")
            reviewed["disposition"]="same_patch_conflict_reproduced" if failure=="patch_apply_failed" else "same_patch_review_inconclusive"
            if failure == DASK_ENV_TLS:
                reviewed["disposition"] = "same_patch_replay_patch_conflict"
        elif failure == DASK_ENV_TLS and setup_tls_eof(official, spec):
            unchanged_inputs(files, spec, patch, False)
            require({"review_task", "review_preds", "review_upstream_log"} <= refs.keys(),
                    "missing independent grader setup failure evidence")
            reviewed["disposition"] = "same_patch_setup_tls_reproduced"
        else:
            reviewed["disposition"]="same_patch_review_inconclusive"
    return reviewed
