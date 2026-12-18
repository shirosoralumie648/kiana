"""Reconcile formal SWE-Pro patches, official required labels, and independently verified deliveries."""
import argparse
import ast
from collections import Counter, defaultdict
from datetime import datetime, timezone
import hashlib
from itertools import product
import json
import os
from pathlib import Path
import re
import sys

from engineering_results import evidence, linked
from eval_manifest import index_plan, trial_id
from formal_report import CLOSED, MODELS, PRODUCTS, Snapshot, require, write
from harbor_snapshot import file_sha256, task_sha256
import review_inference
from swe_preparation import image_clock
import swe_candidate_timing
import swe_export_timeout
import swe_patch_structure
from wiretap_cost import DEFAULT_TARIFF

SUITE_DIR = Path(__file__).resolve().parents[1] / "suites/swe-pro"
sys.path.insert(0, str(SUITE_DIR))
from controls import CURRENT_VERIFIER, VERIFIER_FILES, frozen_verifier
import public_verifier
import review_nodebb_retained as retained
from prepare import IMAGE_LOCK, REGISTRY, SELECTION, SOURCE, read_lock, verify_inputs

REPORTS = Path("/data/kiana-evals/reports")
LOGS = SUITE_DIR.parents[2] / "target/kiana-eval-reports"
ERRORS = (KeyError, TypeError, ValueError, OSError, IndexError)
READABLE = {"missing":"未见派发", "control_invalid":"对照无效", "control_review":"对照待复核",
            "awaiting_grade":"待评分", "started_unconfirmed":"已派发", "passed":"通过", "failed":"未过",
            "timeout":"超时", "stale":"证据不符", "unverified":"待核", "infra_error":"设施故障",
            "product_error":"产品错误", "budget_exhausted":"预算耗尽"}


def required_groups(config):
    groups = {}
    for key in ("fail_to_pass", "pass_to_pass"):
        value = config[key]
        if isinstance(value, str):
            try:
                value = json.loads(value)
            except ValueError:
                value = ast.literal_eval(value)
        require(isinstance(value, list) and all(isinstance(x, str) and x for x in value), "invalid required test labels")
        groups[key] = set(value)
    require(bool(groups["fail_to_pass"] | groups["pass_to_pass"]), "no frozen required tests")
    return groups


def required_label_coverage(tasks):
    """Count official labels once per task, independent of candidates and their scores."""
    total = Counter()
    by_project = defaultdict(Counter)
    for task in tasks:
        labels = task["official_tests"]
        targets, regressions, union = (labels[k] for k in ("fail_to_pass", "pass_to_pass", "required_unique"))
        require(all(type(count) is int and count >= 0 for count in (targets, regressions, union))
                and union > 0 and max(targets, regressions) <= union <= targets + regressions,
                "inconsistent frozen required label counts")
        counts = dict(tasks=1, tasks_with_targets=int(targets > 0), tasks_without_regressions=int(regressions == 0),
                      fail_to_pass=targets, pass_to_pass=regressions, shared=targets + regressions - union,
                      required_unique=union)
        by_project[task["project"]].update(counts)
        total.update(counts)
    return {"total": dict(total), "by_project": {name: dict(counts) for name, counts in by_project.items()}}


def noop_label_cell(task):
    controls=task["controls"]
    grade=controls.get("nop")
    if grade is None:
        return "证据待核" if task.get("evidence_issue") else "尚无空补丁成绩"
    labels=task["official_tests"]
    require(grade["required"]==labels["required_unique"],"empty control denominator differs from frozen labels")
    credited=grade.get("passed_by_group")
    total=f"{grade['passed']}/{grade['required']}"
    verdict=grade.get("evidence",{}).get("verdict")
    if verdict:
        total=f"[{total}](<{verdict['path']}>)"
    groups=[]
    for key,name in (("fail_to_pass","目标"),("pass_to_pass","回归")):
        n=labels[key]
        if credited is not None:
            require(type(credited[key]) is int and 0<=credited[key]<=n,"invalid empty control group credit")
        groups.append(name+"未登记" if n==0 else f"{name} {credited[key] if credited is not None else '未知'}/{n}")
    shared=labels["fail_to_pass"]+labels["pass_to_pass"]-labels["required_unique"]
    if credited is not None:
        shared_credit=credited["fail_to_pass"]+credited["pass_to_pass"]-grade["passed"]
        require(0<=shared_credit<=min(shared,credited["fail_to_pass"],credited["pass_to_pass"]),
                "empty control group credit and union disagree")
    if shared:
        groups.append(f"共有 {shared_credit if credited is not None else '未知'}/{shared}")
    parts=[total," · ".join(groups)]
    observed=grade.get("named_observations")
    if credited is None:
        parts.append("缺具名分组证据")
    elif observed is None:
        parts.append("具名覆盖未知")
    elif observed["observed"]<grade["required"]:
        parts.append(f"具名 {observed['observed']}/{grade['required']}")
    if controls["state"]!="admitted":
        parts.append("金空对照无效" if controls["state"]=="invalid" else "金空对照待核")
    return "<br>".join(parts)


def noop_baseline(tasks):
    admitted=[t for t in tasks if t["controls"]["state"]=="admitted" and t["controls"].get("nop")]
    groups={"fail_to_pass":{"passed":0,"registered":0},"pass_to_pass":{"passed":0,"registered":0}}
    included=full=partial=empty=unknown=0
    for task in admitted:
        grade=task["controls"]["nop"]
        credits=grade.get("passed_by_group")
        if credits is None:
            continue
        included+=1
        for k,counts in groups.items():
            counts["passed"]+=credits[k]
            counts["registered"]+=task["official_tests"][k]
        observed=grade.get("named_observations")
        if observed is None:
            unknown+=1
        elif observed["observed"]==grade["required"]:
            full+=1
        elif observed["observed"]==0:
            empty+=1
        else:
            partial+=1
    return dict(planned=len(tasks),admitted=len(admitted),group_credit_known=included,groups=groups,
                named_full=full,named_partial=partial,named_empty=empty,named_unknown=unknown)


def named_observations(rows, required):
    states = defaultdict(set)
    missing_status = set()
    for row in rows:
        require(isinstance(row, dict), "invalid official test result row")
        name = row.get("name")
        if not isinstance(name, str) or name not in required:
            continue
        statuses = states[name]
        value = row.get("status")
        if isinstance(value, str) and value:
            statuses.add(value)
        else:
            missing_status.add(name)
    accepted = {name for name, statuses in states.items() if "PASSED" in statuses}
    by_status = Counter(status for statuses in states.values() for status in statuses)
    return accepted, {"parsed_rows":len(rows), "observed":len(states), "unobserved":len(required)-len(states),
                      "by_status":dict(sorted(by_status.items())), "missing_status_names":sorted(missing_status),
                      "conflicting_statuses":{name:sorted(values) for name,values in sorted(states.items()) if len(values)>1}}


def verifier(directory, task, image, kind, groups, pinned=None, patch=None, registration_hash=None):
    """Reapply the official union-of-required / exact-name PASSED rule to the original output."""
    file = directory / "result.json"
    record, ref = linked(pinned,file)
    profile = frozen_verifier(record)
    required = groups["fail_to_pass"] | groups["pass_to_pass"]
    n, k = record["required"], record["passed"]
    require(type(n) is int and n == len(required) and type(k) is int and 0 <= k <= n, "verifier required count mismatch")
    require(type(record["reward"]) in (int,str) and str(record["reward"]) in ("0","1")
            and type(record["exit_code"]) is int and (str(record["reward"])=="1")== (k==n)==(record["exit_code"]==0),
            "contradictory verifier verdict")
    if kind != "patch":
        require(record["task"]==task and record["image"]==image and record["control"]==kind
                and record["verified"] is (str(record["reward"])==("1" if kind=="oracle" else "0")), "control identity mismatch")
    refs={"verdict":ref}
    declared=record.get("artifacts_sha256",{})
    if profile in (CURRENT_VERIFIER,public_verifier.PUBLIC_VERIFIER):
        require(record.get("consistent") is True and set(VERIFIER_FILES)<=declared.keys(), "incomplete v2 verifier")
    if profile==public_verifier.PUBLIC_VERIFIER:
        require(registration_hash and record.get("verifier_registration_sha256")==registration_hash,
                "public verdict lacks its registered binding")
    else:
        require(registration_hash is None,"offline verdict in registered public controls")
    require(set(declared)<=set(VERIFIER_FILES), "unexpected verifier artifact name")
    raw=None
    for name in set(declared) | {"reward.txt","verifier.log"}:
        content, refs[name] = evidence(directory/name)
        if name in declared:
            require(refs[name]["sha256"]==declared[name], f"verifier artifact hash changed: {name}")
        if name=="reward.txt":
            require(content.strip().decode()==str(record["reward"]), "raw reward mismatch")
        elif name=="verifier.log":
            for label, value in (("Required tests",n),("Required tests that passed",k)):
                matches = re.findall(r"^"+label+r": (\d+)\s*$",content.decode(errors="replace"),re.M)
                require(matches==[str(value)], "raw verifier count mismatch")
        elif name=="output.json":
            raw=json.loads(content)
    if profile in (CURRENT_VERIFIER,public_verifier.PUBLIC_VERIFIER) or (directory/"invocation.json").is_file():
        invocation,refs["invocation"]=linked(None,directory/"invocation.json")
        require((invocation["task"],invocation["kind"],invocation["image"],invocation["verifier_protocol"])==
                (task,kind,image,profile), "verifier invocation identity mismatch")
        if profile==public_verifier.PUBLIC_VERIFIER:
            argv=invocation["argv"]
            require(invocation.get("verifier_registration_sha256")==registration_hash
                    and argv.count("--network")==1 and argv[argv.index("--network")+1]=="bridge",
                    "unregistered public invocation or network")
        if kind=="patch":
            require(f"type=bind,src={patch},dst=/tmp/submission.patch,readonly" in invocation["argv"],"wrong replayed patch path")
    accepted=None
    observations=None
    if raw is not None:
        require(isinstance(raw["tests"],list), "invalid official parsed tests")
        accepted,observations=named_observations(raw["tests"],required)
        require(len(accepted)==k, "raw test labels disagree with official required pass count")
    return record, {"passed":k,"required":n,"full":k==n,"protocol_version":profile["version"],"evidence":refs,
                    "named_observations":observations,
                    "passed_by_group":({name:len(accepted & names) for name,names in groups.items()} if accepted is not None else None)},accepted


def audit_controls(work, task, image, groups, rows, proto):
    # A frozen matrix binds the exact paired control result dicts. A blocked ledger instead
    # binds the paths/hashes of the pair that prevented dispatch.
    pins = {kind: next((r["artifacts"][kind] for r in rows if kind in r["artifacts"]),None)
            for kind in ("oracle","nop")}
    folders = sorted((work/"controls").glob("attempt-*"),reverse=True)
    public=None
    if (work/public_verifier.NAME).is_file():
        registered,binding=public_verifier.read_registration(work,task,image)
        public=Path(registered["controls"])
        if not any(pins.values()):
            folders=[public] if public.is_dir() else []
        if proto:
            require(proto.get("verifier_registration_sha256")==binding and proto["network"]==registered["actor_network"],
                    "matrix uses a different public registration or actor network")
    linked_folders={Path(r["path"]).parent.parent for r in pins.values() if r}
    require(len(linked_folders)<=1,"controls span different attempts")
    if linked_folders:
        chosen=next(iter(linked_folders))
        require(chosen.resolve().is_relative_to((work/"controls").resolve()),"unbound blocked controls")
        folders=[chosen]
    if proto:
        folders=[p for p in folders if all((p/k/"result.json").is_file() and
                 json.loads((p/k/"result.json").read_bytes())==expected for k,expected in zip(("oracle","nop"),proto["controls"],strict=True))]
        require(folders,"frozen local controls not found")
    if not folders:
        return {"state":"pending","oracle":None,"nop":None},None
    chosen=folders[0]
    pair={"state":"pending","path":str(chosen),"oracle":None,"nop":None}
    if chosen==public:
        pair["verifier_registration_sha256"]=binding
    sets={}
    for kind in ("oracle","nop"):
        p=chosen/kind
        if (p/"result.json").is_file():
            _,pair[kind],sets[kind]=verifier(p,task,image,kind,groups,pins[kind],
                                              registration_hash=pair.get("verifier_registration_sha256"))
    if all(pair[k] for k in ("oracle","nop")):
        require(pair["oracle"]["protocol_version"]==pair["nop"]["protocol_version"],"control protocols differ")
        pair["state"]="admitted" if pair["oracle"]["full"] and not pair["nop"]["full"] else "invalid"
        if chosen==public and pair["state"]=="admitted":
            public_verifier.validated_pair(work,task,image)
        pair["gold_minus_noop_passed_count"]=pair["oracle"]["passed"]-pair["nop"]["passed"]
    return pair,sets.get("nop")


def initial_cell(row,review):
    cell={k:row.get(k) for k in ("task","trial_id","local_trial_id","model","product","status","raw_status","reason")}
    cell.update(patch=None,grade=None,on_time=None,actor_status=None,submission=None,receipt=None,
                root_core_binary_diff={"state":"unarchived"},
                primary_on_time=({"passed":True,"failed":False,"timeout":False,"budget_exhausted":False,
                                  "product_error":False}.get(row["status"])),
                generation_profile_verified=review.get("profile_verified"),
                generation_requests=review.get("generation",{}).get("requests"),
                generation_review=review.get("profile_review"),reviewed_delivery=review.get("reviewed_delivery"),
                generation_review_issues=review.get("review_issues",{}),
                generation_review_problem_turns=[{"turn":t.get("turn"),"issues":t.get("issues")}
                    for t in review.get("requests",[]) if t.get("issues")],
                trace=review.get("trace"),evidence_issue=None,preparation_block=bool(row.get("preparation",{}).get("current_block")))
    return cell


def patch_reference(path, pinned, *, structures=None, submitted_sha=None):
    before=path.stat()
    footprint=structures.get(submitted_sha) if structures is not None else None
    if structures is not None and not swe_patch_structure.reusable(footprint,submitted_sha,before.st_size):
        digest,footprint=swe_patch_structure.scan(path)
    else:
        digest=file_sha256(path)
    after=path.stat()
    require((before.st_dev,before.st_ino,before.st_size,before.st_mtime_ns,before.st_ctime_ns)==
            (after.st_dev,after.st_ino,after.st_size,after.st_mtime_ns,after.st_ctime_ns), "patch changed during hashing")
    if pinned is not None:
        require(Path(pinned["path"]).resolve()==path.resolve() and pinned["sha256"]==digest
                and pinned.get("bytes",after.st_size)==after.st_size, "patch evidence changed or misbound")
    ref={"path":str(path),"sha256":digest,"bytes":after.st_size}
    if structures is not None:
        require(submitted_sha==digest,"submitted patch changed")
        ref["root_core_binary_diff"]=footprint
        if footprint["state"]=="verified":
            structures[digest]=footprint
    return ref


def inspect_cell(cell, row, selected, image, protocol, matrix, controls, noop, groups, review, structures=None):
    task=row["task"]; status=row["status"]
    art=row["artifacts"]
    if not art.get("local_protocol"):
        require(not any(k in art for k in ("receipt","patch","submission","grade")), "orphan trial evidence")
        return cell
    require(protocol and protocol["task_tree"]==selected["task_tree"] and protocol["official_image"]==image
            and protocol["effort"]=="high" and len(protocol["plan"]["trials"])==6, "local matrix identity mismatch")
    index=index_plan(protocol["plan"])
    t=index[row["local_trial_id"]]
    require((t["product"],t["condition"],t["repeat"],t["task"],t["suite"])==(row["product"],row["model"],1,task,"swe-pro-v2-formal"),
            "local trial does not match formal ID")
    folder=matrix/t["trial_id"]
    if not (art.get("submission") or art.get("receipt")):
        return cell
    if art.get("receipt") and not os.path.lexists(folder/"submitted.json"):
        rec,ref=linked(art["receipt"],folder/"receipt.json")
        require(status=="unverified" and not any(art.get(k) for k in ("submission","patch","grade")),
                "interrupted original has contradictory official artifacts")
        cell["original_interruption"]=swe_export_timeout.verify_receipt(folder,protocol,row,rec)
        cell["receipt"]=ref
        return cell
    sub, cell["submission"] = linked(art.get("submission"),folder/"submitted.json")
    tag=row["product"]+"__"+t["trial_id"]
    require((sub["model"],sub["product"],sub["tag"])==(row["model"],row["product"],tag),"submission identity mismatch")
    cell.update(actor_status=sub["status"],actor_seconds=sub.get("actor_seconds"))
    patch=patch_reference(folder/"candidate.patch",art.get("patch"),structures=structures,submitted_sha=sub["patch_sha256"])
    require(sub["patch_sha256"]==patch["sha256"],"submitted patch changed")
    if "root_core_binary_diff" in patch:
        cell["root_core_binary_diff"]=patch.pop("root_core_binary_diff")
    cell["patch"]=patch
    if not art.get("receipt"):
        return cell
    rec,cell["receipt"]=linked(art["receipt"],folder/"receipt.json")
    require(rec["trial_id"]==t["trial_id"] and rec["attempt"]==1 and rec["wiretap_tag"]==tag
            and rec["patch_sha256"]==patch["sha256"] and rec.get("actor_status",sub["status"])==sub["status"]
            and Path(rec["evidence"]).resolve()==(folder/"grade/result.json").resolve(),"receipt evidence or identity mismatch")
    if status=="stale":
        cell["evidence_issue"]=row.get("reason","ledger marks evidence stale")
    if status in ("timeout","product_error","budget_exhausted") and cell["generation_profile_verified"] is True and cell["generation_requests"]:
        cell["on_time"]=False
    require(controls["state"]=="admitted","no valid frozen controls for patch")
    _,grade,accepted=verifier(folder/"grade",task,image,"patch",groups,art.get("grade"),folder/"candidate.patch",
                              controls.get("verifier_registration_sha256"))
    require(type(rec["reward"]) is int and rec["reward"]==int(grade["full"])
            and controls["oracle"]["protocol_version"]==grade["protocol_version"],"control/patch verifier mismatch")
    if accepted is not None and noop is not None:
        grade.update(newly_passing_vs_noop=len(accepted-noop),lost_vs_noop=len(noop-accepted),
                     kept_vs_noop=len(accepted & noop))
    cell["grade"]=grade
    delivery=(review.get("reviewed_delivery") or status)
    if cell["generation_profile_verified"] is True and cell["generation_requests"]:
        if delivery in ("passed","failed") and sub["status"]=="completed":
            require((delivery=="passed")==grade["full"],"delivery disagrees with full artifact grade")
            cell["on_time"]=grade["full"]
        elif delivery in ("timeout","product_error","budget_exhausted"):
            cell["on_time"]=False
    return cell


def counts(rows):
    timeouts = [c for c in rows if c["status"] == "timeout" or c["actor_status"] == "agent_timeout"]
    archived = [c for c in timeouts if c["patch"] is not None]
    nonempty = [c for c in archived if c["patch"]["bytes"] > 0]
    empty = [c for c in archived if c["patch"]["bytes"] == 0]
    nonempty_grades = [c["grade"]["full"] for c in nonempty if c["grade"] is not None]
    empty_grades = [c["grade"]["full"] for c in empty if c["grade"] is not None]
    return {"planned":len(rows), "artifact_full":sum(bool(c["grade"] and c["grade"]["full"]) for c in rows),
            "artifact_graded":sum(c["grade"] is not None for c in rows),
            "primary_on_time_pass":sum(c["primary_on_time"] is True for c in rows),
            "primary_on_time_decided":sum(c["primary_on_time"] is not None for c in rows),
            "on_time_pass":sum(c["on_time"] is True for c in rows),
            "on_time_decided":sum(c["on_time"] is not None for c in rows),
            "on_time_unknown":sum(c["on_time"] is None for c in rows),
            "timeouts":len(timeouts), "timeout_with_patch":len(archived), "timeout_missing_patch":len(timeouts)-len(archived),
            "timeout_nonempty_patch":len(nonempty), "timeout_nonempty_graded":len(nonempty_grades),
            "timeout_nonempty_full":sum(nonempty_grades), "timeout_empty_patch":len(empty),
            "timeout_empty_graded":len(empty_grades), "timeout_empty_full":sum(empty_grades),
            "timeout_artifact_full":sum(nonempty_grades)+sum(empty_grades),
            "ungraded_patches":sum(c["patch"] is not None and c["grade"] is None for c in rows),
            "control_invalid":sum(c["status"]=="control_invalid" for c in rows),
            "no_dispatch_evidence":sum(c["status"]=="missing" for c in rows),
            "preparation_block":sum(c["preparation_block"] for c in rows),
            "evidence_issues":sum(bool(c["evidence_issue"]) for c in rows)}


RETAINED_REVIEW_SHA = "86057c2e423942d7e4eb84a25749f270e14fb0181b4392d453d59f6b70d3c019"


def retained_artifacts(rows, out):
    """The later workspace snapshots have their own denominator and source checks."""
    section = {"task":retained.TASK, "model":"workbuddy/glm-5.3-flash", "included_in_primary":False,
               "protocol_version":3, "evidence":{}, "required_labels":[], "cells":[]}
    cells = section["cells"]
    for product, (native, _, _) in retained.CELLS.items():
        cells.append({"product":product, "local_trial_id":native, "trial_id":None, "original_on_time":None,
                      "original_submitted_at_unix":None, "original_reward":None, "patch":None, "grade":None,
                      "state":"awaiting_snapshot", "evidence":{}, "evidence_issue":None})
    if not (out/"manifest.json").exists():
        return section
    try:
        require((out/"manifest.json").resolve()==out/"manifest.json", "redirected retained manifest")
        manifest, section["evidence"]["manifest"] = linked(None,out/"manifest.json")
        task, pair = retained.sources()
        require(retained.digest(Path(retained.__file__).resolve()) == manifest["review_protocol_sha256"] == RETAINED_REVIEW_SHA
                and manifest["matrix_sha256"] == retained.MATRIX_SHA and manifest["verifier_registration_sha256"] == retained.REG_SHA
                and manifest["v3_controls"] == pair and manifest["original"] == retained.ORIGINAL
                and manifest["cell_ids"] == [v[0] for v in retained.CELLS.values()] and manifest["task"] == retained.TASK
                and manifest["official_image"] == retained.IMAGE and manifest["matrix"] == str(retained.MATRIX)
                and manifest["seed_commit"] == retained.SEED_HEAD, "retained snapshot manifest identity mismatch")
        section["evidence"].update(pair)
        section["evidence"]["registration"] = evidence(retained.WORK/public_verifier.NAME)[1]
        labels = section["required_labels"] = sorted(public_verifier.required_names(task))
    except ERRORS as error:
        for c in cells:
            c.update(state="evidence_issue",evidence_issue=str(error))
        return section
    for c in cells:
        native, rec_sha, patch_sha = retained.CELLS[c["product"]]
        try:
            archived = retained.MATRIX/native
            folder = out/native
            rows_here = [r for r in rows if r["task"]==retained.TASK and r["model"]==section["model"]
                         and r["product"]==c["product"] and r["local_trial_id"]==native]
            require(len(rows_here)==1, "missing or duplicate formal identity for retained workspace")
            row = rows_here[0]
            formal = trial_id(retained.ROOT.name, {"suite":"swe-pro-v2-formal", "task":retained.TASK, "product":c["product"],
                                                   "condition":section["model"],"repeat":1})
            require(row["trial_id"]==formal, "wrong formal identity for retained workspace")
            c["trial_id"] = formal
            original, ref = linked(row["artifacts"]["receipt"],archived/"receipt.json")
            require(ref["sha256"]==rec_sha and original["status"]==retained.ORIGINAL["status"]
                    and original["reason"]==retained.ORIGINAL["reason"] and original["reward"] is None,
                    "wrong interrupted original receipt")
            c["evidence"]["original"] = ref
            snap, snap_ref = linked(None,folder/"snapshot.json")
            require(snap["trial_id"]==native and snap["product"]==c["product"] and snap["task"]==retained.TASK
                    and snap["model"]==section["model"] and snap["original"]==retained.ORIGINAL
                    and snap["original_receipt"]=={"path":ref["path"],"sha256":rec_sha}
                    and snap["disposition"]=="later_retained_workspace" and snap["model_attempts_added"]==0
                    and snap["seed_commit"]==retained.SEED_HEAD and snap["workspace"]==str(archived/"actor/workspace"),
                    "retained workspace snapshot identity mismatch")
            require(all((folder/name).resolve()==folder/name for name in ("snapshot.json","retained.patch","official-retained-review")),
                    "redirected retained workspace artifact")
            patch, patch_ref = evidence(folder/"retained.patch")
            require(snap["retained_patch_sha256"]==patch_sha==patch_ref["sha256"] and len(patch)==snap["bytes"],
                    "retained workspace bytes or SHA changed")
            c.update(patch=patch_ref, captured_unix=snap["captured_unix"], state="awaiting_official_grade")
            c["evidence"]["snapshot"] = snap_ref
            dest = folder/"official-retained-review"
            if not (dest/"result.json").exists():
                if dest.is_dir():
                    c["state"]="awaiting_official_result"
                continue
            require(retained.existing_result(out,task,native), "retained workspace grade incomplete")
            score, verdict_ref = linked(None,dest/"result.json")
            inv, inv_ref = linked(None,dest/"invocation.json")
            output, output_ref = linked(None,dest/"output.json")
            a = score["artifact"]
            require(score["disposition"]=="official_retained_workspace_scored" and inv["original"]==retained.ORIGINAL
                    and inv["model_attempts_added"]==0 and inv["timeout_seconds"]==3000 and set(labels)==set(a["required_labels"])
                    and score["snapshot_sha256"]==snap_ref["sha256"] and score["invocation_sha256"]==inv_ref["sha256"]
                    and a["artifacts_sha256"]["output.json"]==output_ref["sha256"],
                    "retained grade source, timeout or labels differ")
            items = [{"name":name,"credited":name in a["passed_labels"],
                      "reported_statuses":sorted({t["status"] for t in output["tests"] if t.get("name")==name})}
                     for name in labels]
            c.update(state="verified",grade={"passed":a["passed"],"required":a["required"],"reward":a["reward"],
                                            "labels":items,"finished_unix":score["finished_unix"]})
            c["evidence"].update(official_result=verdict_ref,invocation=inv_ref,official_tests=output_ref)
        except ERRORS as error:
            c.update(state="evidence_issue",evidence_issue=str(error))
    return section


def retained_md(section):
    if not section:
        return []
    names={"kiana":"Kiana","codex":"Codex","claude-code":"Claude Code"}
    states={"awaiting_snapshot":"待快照","awaiting_official_grade":"待外评","awaiting_official_result":"待官方结果",
            "evidence_issue":"证据待核"}
    lines=["","## NodeBB 00c70ce7 的 GLM 留存工作区","",
           "三条原回执均记录提交前中断。下表单列事后保存的工作区及其 v3 官方复评，原按时交付和原始分数均未知。正式补丁全过数及按时交付分母沿用原账本。","",
           "| 产品 | 留存补丁字节 | SHA-256 | 原按时交付 | 留存工件官方验收 | 来源 |","|---|---:|---|---|---|---|"]
    for c in section["cells"]:
        patch=c["patch"];grade=c["grade"];refs=c["evidence"]
        score=f"{grade['passed']}/{grade['required']}" if grade else states.get(c["state"],"未知")
        links=" · ".join(f"[{label}]({refs[k]['path']})" for k,label in
                         (("original","原回执"),("snapshot","快照"),("official_result","复评"),("official_tests","具名测试")) if k in refs)
        lines.append(f"| {names[c['product']]} | {patch['bytes'] if patch else '—'} | "+
                     (f"[`{patch['sha256']}`]({patch['path']})" if patch else "—")+f" | 未知 | {score} | {links or '—'} |")
    if section["required_labels"]:
        lines += ["","| 官方 required 标签 | Kiana | Codex | Claude Code |","|---|---|---|---|"]
        for name in section["required_labels"]:
            values=[]
            for c in section["cells"]:
                if c["grade"] is None:
                    values.append(states.get(c["state"],"未知"))
                    continue
                item=next(r for r in c["grade"]["labels"] if r["name"]==name)
                values.append("通过" if item["credited"] else ("未计通过（"+"/".join(item["reported_statuses"])+"）"
                              if item["reported_statuses"] else "未计通过（无同名记录）"))
            lines.append("| `"+name.replace("|","\\|")+"` | "+" | ".join(values)+" |")
    refs=section["evidence"]
    links=" · ".join(f"[{label}]({refs[k]['path']})" for k,label in
                     (("manifest","留存清单"),("registration","v3 登记"),("oracle","金控"),("nop","空控")) if k in refs)
    if links:
        lines.extend(["","该复评绑定原任务、镜像、正负对照和官方同名标签。 "+links])
    return lines


def build(ledger_file, checkout=SOURCE, selection_file=SELECTION, images_file=IMAGE_LOCK,
          trace_root=Path("/data/kiana-evals/wiretap/isolated-actors-dec01"), cache_file=None):
    report,ledger_ref=linked(None,ledger_file)
    rows=[r for r in report["trials"] if r["track"]=="swe"]
    require(len(report["trials"])==report["total"]["planned"]==900 and len(rows)==360,"expected original formal 900/360")
    selection,selection_ref=linked(None,selection_file)
    _,image_ref=linked(None,images_file)
    official_root=verify_inputs(checkout,selection)
    locked=read_lock(selection,images_file)
    tasks=[t for t in selection["tasks"] if t["split"]=="formal"]
    ids={t["id"] for t in tasks}
    project_sizes = Counter(t["project"] for t in tasks)
    require(len(tasks)==len(ids)==60 and sorted(project_sizes.values())==[10]*6,
            "expected ten original formal tasks in each of six repositories")
    require({(r["task"],r["model"],r["product"]) for r in rows}==set(product(ids,MODELS,PRODUCTS)),
            "missing, duplicate or unknown formal SWE comparison cells")
    paths={r["manifest"] for r in rows}
    require(len(paths)==1,"SWE ledger spans multiple suite protocols")
    protocol_path=Path(next(iter(paths)))
    frozen,protocol_ref=linked({"path":str(protocol_path),"sha256":report["plans"][str(protocol_path)]},protocol_path)
    plan=index_plan(frozen["plan"])
    wanted={k for k,v in plan.items() if v["suite"]=="swe-pro-v2-formal"}
    require(wanted=={r["trial_id"] for r in rows} and frozen["source"]==selection["revision"]
            and frozen["effort"]=="high","SWE ledger, revision or effort mismatch")
    root=protocol_path.parent
    structures=swe_patch_structure.previous_results(ledger_file.parent/"formal-swe-360-artifacts.json",
                                                     protocol_ref["sha256"],selection_ref["sha256"])
    candidate_archive=root.parent.parent/'reports'/swe_candidate_timing.ARCHIVE
    observation_limit=swe_candidate_timing.cutoff_ns(report['read_finished_utc'])
    by_task=defaultdict(list)
    for r in rows:
        t=plan[r["trial_id"]]
        require((t["task"],t["condition"],t["product"],t["repeat"])==(r["task"],r["model"],r["product"],1)
                and r["repeat"]==1 and r["condition"]=="single" and Path(r["run"])==root,
                "formal trial identity mismatch")
        by_task[r["task"]].append(r)
    # The same inference review engine checks current trace fingerprints and uses only matched terminal sources.
    cache=json.loads(cache_file.read_bytes()) if cache_file and cache_file.is_file() else {}
    audits=review_inference.build({"trials":rows,"read_finished_utc":report["read_finished_utc"]},
                                  trace_root,DEFAULT_TARIFF,cache)
    reviewed={r["trial_id"]:r for r in audits["trials"]}
    summaries=[]; cells=[]
    preparation_snapshot=Snapshot()
    pull_history={p["task"]:p["history"] for p in report.get("swe_preparation",[])}
    for t in tasks:
        key=t["id"]
        require(locked[key]["image_digest"]==frozen["images"][key],"frozen official digest differs")
        image=REGISTRY+"@"+frozen["images"][key]
        base=official_root/"tasks"/key
        config,config_ref=linked(None,base/"tests/config.json")
        groups=required_groups(config)
        short=hashlib.sha256(key.encode()).hexdigest()[:16]
        work=root/"tasks"/short
        matrix=Path(frozen["external_matrices"].get(key,work/(root.name+"-"+short)))
        local_refs=[r["artifacts"]["local_protocol"] for r in by_task[key] if "local_protocol" in r["artifacts"]]
        proto=None; local_ref=None; issue=None
        controls={"state":"unverified","oracle":None,"nop":None}; noop=None
        try:
            if local_refs:
                require(all(ref==local_refs[0] for ref in local_refs),"divergent local protocol references")
                proto,local_ref=linked(local_refs[0],matrix/"protocol.json")
                require(proto["task_input_sha256"]==task_sha256(base) and proto["task_tree"]==t["task_tree"]
                        and proto["official_image"]==image and len(proto["controls"])==2,"local task identity mismatch")
                if "dispatch_schedule" in proto:
                    require(proto["dispatch_schedule"]["selection_sha256"]==selection_ref["sha256"],"selection SHA mismatch")
            controls,noop=audit_controls(work,key,image,groups,by_task[key],proto)
        except ERRORS as error:
            issue=str(error)
        current=[]
        for r in by_task[key]:
            rev=reviewed[r["trial_id"]]
            cell=initial_cell(r,rev)
            if issue and r["artifacts"].get("local_protocol"):
                cell["evidence_issue"]=issue
            else:
                try:
                    inspect_cell(cell,r,t,image,proto,matrix,controls,noop,groups,rev,structures)
                except ERRORS as error:
                    cell["evidence_issue"]=str(error)
            cell["candidate_container"]=swe_candidate_timing.observation(
                r,matrix,proto if not issue else None,protocol_ref["sha256"],selection_ref["sha256"],
                candidate_archive,observation_limit)
            current.append(cell)
        cells.extend(current)
        summaries.append({"task":key, **{f:t[f] for f in ("project","language","hard51","task_tree","title")},
            "image":image,"frozen_config":config_ref, "local_protocol":local_ref,
            "image_clock":image_clock(work,key,image,preparation_snapshot,pull_history.get(key,())),
            "official_tests":{k:len(v) for k,v in groups.items()} | {"required_unique":len(set.union(*groups.values()))},
            "controls":controls,"evidence_issue":issue,"counts":counts(current),"trials":current})
    result={"schema_version":1,"ledger":ledger_ref,"ledger_time":report["read_finished_utc"],
            "read_finished_utc":datetime.now(timezone.utc).isoformat(),"selection":selection_ref,"image_lock":image_ref,
            "suite_protocol":protocol_ref,"source_revision":selection["revision"],
            "inference_review_engine":evidence(Path(review_inference.__file__))[1],
            "tariff_sha256":audits["tariff_sha256"],"total":counts(cells),"tasks":summaries,
            "required_label_coverage":required_label_coverage(summaries)}
    result["root_core_binary_groups"]=core_binary_groups(cells)
    result["noop_label_baseline"]=noop_baseline(summaries)
    if root==retained.ROOT:
        result["retained_workspaces"]=retained_artifacts(rows,retained.DEFAULT)
    strata=[("all","all",summaries)]
    for axis in ("project","language","hard51"):
        for value in dict.fromkeys(t[axis] for t in summaries):
            strata.append((axis,value,[t for t in summaries if t[axis]==value]))
    result["groups"]=[{"axis":axis,"value":value,"model":model,"product":prod,
                       **counts([c for t in selected for c in t["trials"] if (c["model"],c["product"])==(model,prod)])}
                      for axis,value,selected in strata for model,prod in product(MODELS,PRODUCTS)]
    return result


def compact(cell):
    if cell["grade"]:
        g=cell["grade"]
        suffix = ""
        if cell["status"] == "timeout" or cell["actor_status"] == "agent_timeout":
            suffix = "†（零字节）" if cell["patch"]["bytes"] == 0 else "†"
        return f"{g['passed']}/{g['required']}" + suffix
    if cell["evidence_issue"]:
        return "待核"
    if cell.get("original_interruption",{}).get("partial_export"):
        return "导出超时（缺原评分）"
    if cell["preparation_block"]:
        return "准备中"
    return READABLE.get(cell["status"],cell["status"])


def short_task(task):
    return re.search(r"-([0-9a-f]{40})(?:-|$)",task)[1][:8]


def interrupted_exports_md(tasks,products):
    cells=[c for t in tasks for c in t["trials"] if c.get("original_interruption",{}).get("partial_export")]
    if not cells:
        return []
    lines=["","## 导出超时的原始试次","",
           "下列试次的工作区导出超过 120 秒。表内字节来自中断时保留的原输出，缺少完整提交回执和原补丁评分。"
           "CLI 终态取自原生进程记录，主账保留交付未知。","",
           "| 题号 | 模型 | 产品 | 原生状态 | 导出处置来源 | 部分文件字节 | 原件 SHA-256 | 处置证据 |",
           "|---|---|---|---|---|---:|---|---|"]
    for cell in cells:
        info=cell["original_interruption"]["partial_export"]
        source="运行器" if info["source"]=="runner_timeout" else "事后核验"
        status={"completed":"正常结束","agent_timeout":"原生超时","unclassified_error":"原生终态待核"}[info["native_status"]]
        refs=f"[处置回执](<{cell['receipt']['path']}>)"
        if "provenance" in info:
            refs+=f" · [旁证](<{info['provenance']['path']}>)"
        name=products[PRODUCTS.index(cell["product"])]
        lines.append(f"| {short_task(cell['task'])} | {cell['model'].split('/')[-1]} | {name} | {status} | {source} | "
                     f"{info['bytes']:,} | [`{info['sha256']}`](<{info['path']}>) | {refs} |")
    return lines


def core_binary_groups(cells):
    result=[]
    for model,prod in product(MODELS,PRODUCTS):
        subset=[c for c in cells if (c["model"],c["product"])==(model,prod)]
        archived=[c for c in subset if c.get("patch") is not None]
        verified=[c for c in archived if c.get("root_core_binary_diff",{}).get("state")=="verified"]
        matched=[c for c in verified if c["root_core_binary_diff"]["sections"]]
        graded=[c for c in matched if c["grade"] is not None]
        result.append(dict(model=model,product=prod,planned=len(subset),archived=len(archived),
                           no_verified_archive=len(subset)-len(archived),structure_verified=len(verified),
                           archived_structure_unknown=len(archived)-len(verified),matching_patches=len(matched),
                           matching_graded=len(graded),matching_full=sum(c["grade"]["full"] for c in graded),
                           section_bytes=sum(c["root_core_binary_diff"]["section_bytes"] for c in matched)))
    return result


def core_binary_md(result, products):
    if "root_core_binary_groups" not in result:
        return []
    lines=["","## 原补丁中的根目录二进制文件 core.数字","",
           "表中统计新加的普通文件，文件名须在仓库根目录且完全匹配 `core.<十进制数字>`。"
           "逐份以原补丁 SHA-256 绑定 Git 路径头、新建模式、二进制标记和 literal 块首尾。"
           "字节数从该文件的 diff 头算至下一文件或补丁末尾，含 Git 编码与元数据。"
           "这些统计描述交付内容。文件内容、运行时崩溃及受影响的进程需另查运行证据。","",
           "| 模型 | 产品 | 结构已核 / 已归档 / 计划 | 缺可核原补丁 | 已归档但结构待核 | 含匹配段的补丁 | 其中官方全过 / 已评 | 匹配段合计（字节） |",
           "|---|---|---:|---:|---:|---:|---:|---:|"]
    for g in result["root_core_binary_groups"]:
        name=products[PRODUCTS.index(g["product"])]
        lines.append(f"| {g['model'].split('/')[-1]} | {name} | {g['structure_verified']} / {g['archived']} / {g['planned']} | "
                     f"{g['no_verified_archive']} | {g['archived_structure_unknown']} | {g['matching_patches']} | "
                     f"{g['matching_full']} / {g['matching_graded']} | {g['section_bytes']:,} |")
    lines+=["","机器成绩单逐席列出匹配路径、从零起的字节偏移和长度。结构待核及缺归档席位的匹配情况未知。"
            "补丁没有此类路径时，运行中是否曾发生崩溃仍需其他证据。"]
    return lines


def candidate_events_md(tasks, products):
    cells=[c for t in tasks for c in t["trials"]]
    if not any("candidate_container" in c for c in cells):
        return []
    states=Counter()
    observed=events=0
    exceptions=[]
    for c in cells:
        obs=c.get("candidate_container",{"state":"unobserved","oom_state":"unknown"})
        states[obs["state"]]+=1
        if obs["oom_state"]=="observed":
            observed+=1
            events+=len(obs["oom_events"])
        if (obs["state"]=="evidence_issue" or obs["oom_state"]=="observed"
                or (obs.get("die") and obs["die"]["exit_code"]!=0)):
            exceptions.append((c,obs))
    lines=["", "## 原生候选容器的启动、OOM 与退出", "",
           f"截至主账截点，{states['exited']} 席有启动和退出事件，可计算容器运行时长，"
           f"{states['start_only']} 席仅有启动时刻，{states['unobserved']} 席缺少绑定的启动记录，"
           f"{states['evidence_issue']} 席的时钟证据有异常。"
           f"{observed} 席共观察到 {events} 次容器内存组 OOM，其他 {len(cells)-observed} 席是否发生 OOM 未知。",
           "时长采用 Docker 的启动至退出事件，事件和留存文件均须在主账截点之内。"
           "OOM 记录的范围是整个容器内存组，确认被杀进程须核对内核日志。"
           "交付状态与官方测试得分沿用各自原始证据。逐席时钟、退出码和来源摘要见本页机器成绩单。"]
    if exceptions:
        lines+=["","| 题号 | 模型 | 产品 | 观测到的 OOM 次数 | 容器秒数 | 退出码 | 事件证据 |",
                "|---|---|---|---:|---:|---:|---|"]
    for c,obs in exceptions:
        duration=obs.get("container_seconds")
        die=obs.get("die")
        count=len(obs.get("oom_events",[])) or "未知"
        refs=[("启动",obs.get("start")),*[(f"OOM {i}",o) for i,o in enumerate(obs.get("oom_events",[]),1)],("退出",die)]
        links=" · ".join(f"[{label}](<{entry['source']['path']}>)" for label,entry in refs if entry)
        if obs["state"]=="evidence_issue":
            path=obs.get("source_directory")
            links=f"[证据待核](<{path}>)" if path else "证据待核"
        seconds=f"{duration:.2f}" if duration is not None else "—"
        code=die["exit_code"] if die else "—"
        lines.append(f"| {short_task(c['task'])} | {c['model'].split('/')[-1]} | {products[PRODUCTS.index(c['product'])]} | "
                     f"{count} | {seconds} | {code} | {links} |")
    return lines


def closed_projects_md(result, products):
    # build() binds each selected task to exactly one original seat per model and product.
    terminal = Counter(t["project"] for t in result["tasks"] for c in t["trials"] if c["status"] in CLOSED)
    rows = [g for g in result["groups"] if g["axis"] == "project" and terminal[g["value"]] == 60]
    if not rows:
        return []
    lines = ["", "## 已结案仓库的同模型三方比较", "",
             "每个仓库的 10 道题均已取得六份主账终态。每行覆盖同一组 10 道题，计划数与中间分母之差为该口径的未知数。"
             "工件栏只计能绑定原次交付的补丁，包括超时留存并获独立评分的原补丁。", "",
             "| 仓库 | 模型 | 产品 | 主账按时通过 / 可判 / 计划 | 请求复核按时通过 / 可判 / 计划 | 原补丁全过 / 已评 / 计划 |",
             "|---|---|---|---:|---:|---:|"]
    for g in rows:
        name = products[PRODUCTS.index(g["product"])]
        lines.append(f"| {g['value']} | {g['model'].split('/')[-1]} | {name} | "
                     f"{g['primary_on_time_pass']} / {g['primary_on_time_decided']} / {g['planned']} | "
                     f"{g['on_time_pass']} / {g['on_time_decided']} / {g['planned']} | "
                     f"{g['artifact_full']} / {g['artifact_graded']} / {g['planned']} |")
    return lines


def image_clock_md(tasks):
    inspected=[t for t in tasks if "image_clock" in t]
    if not inspected:
        return ["", "## 原题镜像取得耗时", "", "这份快照缺少按题绑定的镜像取得时钟。"]
    recorded=[t for t in inspected if t["image_clock"]["events"] or t["image_clock"]["issues"]]
    timed=sum(any(e["status"]=="succeeded" and e["seconds"] is not None for e in t["image_clock"]["events"])
              for t in inspected)
    lines=["", "## 原题镜像取得耗时", "",
           f"{len(tasks)} 道正式题中，{timed} 道有可核的镜像取得成功时钟，{len(tasks)-timed} 道暂缺。"
           "该阶段发生在派发前，供同题六个候选共用。秒数取每次原收据的结束时间减开始时间，每次尝试单列，跨次和跨题均不累计。",
           "官方拉取可以复用本机已有镜像层。缓存操作从本地检查开始，成功时包含导入及镜像摘要和平台确认。"
           "预取服务下载压缩层发生在本机导入之前。"
           "仅有超时阈值、单侧时间或缺少收据的阶段均保留未知。", "",
           "| 仓库 · 题号 | 官方拉取成功（秒） | 缓存导入成功（秒） | 官方拉取其他记录 | 缓存检查、失败及进行中 | 证据待核 |",
           "|---|---:|---:|---|---|---|"]
    labels={"running":"运行中","checking":"检查中","loading":"导入中","timeout":"超时","permanent_error":"拉取错误",
            "transient_error":"拉取暂时失败","not_ready":"未命中","identity_mismatch":"镜像身份不符",
            "digest_or_platform_unconfirmed":"摘要或平台未确认","stream_failed":"载入失败","import_error":"导入出错"}
    for task in recorded:
        cells=defaultdict(list)
        for event in task["image_clock"]["events"]:
            status=event["status"]
            seconds=event["seconds"]
            duration="缺完整时钟" if seconds is None else ("<0.01" if 0 < seconds < .01 else f"{seconds:.2f}")
            label=duration if status=="succeeded" else f"{labels[status]}（{duration}）"
            cells[event["method"],status=="succeeded"].append(f"[{label}](<{event['evidence']['path']}>)")
        values=["、".join(cells[method,ok]) or "—" for method,ok in
                (("registry_pull",True),("cache_import",True),("registry_pull",False),("cache_import",False))]
        issues=len(task["image_clock"]["issues"])
        lines.append("| "+" | ".join([task["project"]+" · "+short_task(task["task"]),*values,str(issues)])+" |")
    return lines


def named_observations_md(tasks, products):
    graded=[c for t in tasks for c in t["trials"] if c["grade"] is not None]
    coverage=Counter()
    exceptions=[]
    for cell in graded:
        grade=cell["grade"]
        counts=grade.get("named_observations")
        if counts is None:
            coverage["unknown"]+=1
        elif counts["unobserved"]==0:
            coverage["full"]+=1
        elif counts["observed"]==0:
            coverage["none"]+=1
        else:
            coverage["partial"]+=1
        if counts is None or counts["unobserved"] or counts["conflicting_statuses"] or counts["missing_status_names"]:
            exceptions.append(cell)
    lines=["", "## 官方输出中的具名用例", "",
           f"{len(graded)} 份已评分原补丁中，{coverage['full']} 份的输出列出了全部必验名称，"
           f"{coverage['partial']} 份只列出部分，{coverage['none']} 份没有列出任何必验名称，"
           f"{coverage['unknown']} 份缺少可核的具名观测。",
           "具名观测指原评分器 output.json 中出现与冻结配置完全匹配的测试名称。"
           "状态按题内同名去重，SKIPPED、FAILED 或 ERROR 描述评分器报告的状态，实际执行到哪些断言需要测试日志佐证。"
           "同名多次出现不同状态时保留各状态，任一条 PASSED 即按官方规则获分。"]
    if exceptions:
        lines+=["", "| 题号 | 模型 | 产品 | 官方获分 / 必验 | 解析记录数（含非必验） | 必验具名 / 无记录 | 各状态具名数 | 状态冲突名数 / 状态缺失名数 | 证据 |",
                "|---|---|---|---:|---:|---:|---|---:|---|"]
    for cell in exceptions:
        grade=cell["grade"]
        counts=grade.get("named_observations")
        parsed=seen=states=conflicts="未知"
        if counts is not None:
            parsed=counts.get("parsed_rows","未知")
            seen=f"{counts['observed']} / {counts['unobserved']}"
            states="、".join(f"{status} {n}" for status,n in counts["by_status"].items()) or "无"
            conflicts=f"{len(counts['conflicting_statuses'])} / {len(counts['missing_status_names'])}"
        refs=grade["evidence"]
        links=" · ".join(f"[{label}](<{refs[k]['path']}>)" for k,label in
                         (("verdict","判定"),("output.json","具名记录"),("run-script-stdout.txt","测试输出")) if k in refs)
        name=products[PRODUCTS.index(cell["product"])]
        lines.append(f"| {short_task(cell['task'])} | {cell['model'].split('/')[-1]} | {name} | {grade['passed']} / {grade['required']} | "
                     f"{parsed} | {seen} | {states} | {conflicts} | {links} |")
    return lines


def md(result,json_path=None):
    total=result["total"]; products=("Kiana","Codex","Claude Code")
    groups = result["groups"]
    if "timeouts" not in total:
        # Earlier snapshots already recorded each original patch's verified byte length.
        cells = [c for t in result["tasks"] for c in t["trials"]]
        total = counts(cells)
        groups = [{**g, **counts([c for c in cells if (c["model"], c["product"]) == (g["model"], g["product"])])}
                  if g["axis"] == "all" else g for g in groups]
    lines=["# SWE-Pro 正式补丁成绩单","",
        f"正式账本截至 {result['ledger_time']}，工件读取截至 {result['read_finished_utc']}。原 60 道题、两个 high 模型、三款产品，共 360 席。",
        "",f"**{total['artifact_full']} 份补丁全过，{total['artifact_graded']} 份有可核独立评分。** "
        f"主账端到端按时成功 / 可判为 {total['primary_on_time_pass']}/{total['primary_on_time_decided']}。"
        f"逐生成请求复核后为 {total['on_time_pass']}/{total['on_time_decided']}，另有 {total['on_time_unknown']} 席未知。"
        f"共有 {total['timeouts']} 席超时，{total['timeout_with_patch']} 席取得可核补丁归档，"
        f"其中 {total['timeout_nonempty_patch']} 份非空、{total['timeout_empty_patch']} 份零字节，另有 {total['timeout_missing_patch']} 席缺归档。"
        f"超时后的非空补丁全过 / 已评为 {total['timeout_nonempty_full']}/{total['timeout_nonempty_graded']}，"
        f"零字节补丁为 {total['timeout_empty_full']}/{total['timeout_empty_graded']}。"
        f"账本有提交但评分尚未核实 {total['ungraded_patches']} 席，对照无效 {total['control_invalid']} 席，未见派发 {total['no_dispatch_evidence']} 席。","",
        "官方全过要求精确命中的 required 标签全部通过，即 FAIL_TO_PASS 与 PASS_TO_PASS 的并集。工件成绩与交付状态独立。"
        "端到端沿用正式账本对交付和超时的判定，并逐一复核真实生成请求的模型和思考档位。仅有 count_tokens 无法确认档位。缺证保留未知。"
        "各题的空补丁已经能通过部分标签，新增通过与原有通过按同名标签分别比较。","",
        "原始 66 道题的 task.toml 均为评分器声明 public 网络、为候选声明 no-network。"
        "本轮 v1/v2 评分器在无网容器内运行上游测试，并检查同环境的金、空两份对照。"
        "对已登记使用上游公网评分环境的题目，v3 要求在相同网络下取得新的金、空对照，之后六份候选补丁统一按 v3 验收。"
        "上游环境声明为 1 CPU、4096 MB 内存。本轮三款 CLI 的候选容器统一为 2 CPU、2 GiB 内存，"
        "仅可访问评测网关；独立评分容器为 1 CPU、4 GiB 内存。逐题复现需沿用该题实际的评分器版本。"
        " [评分器协议](../../../evals/suites/swe-pro/controls.py) · [候选资源设置](../../../evals/tools/native_work.py)","",
        "## 分层成绩","","每格依次为**官方全过 / 已评分 / 原计划**。列顺序先 DeepSeek，再 GLM。Hard51 指固定清单内的上游 Hard51 成员。","",
        "| 分层 | DeepSeek · Kiana | DeepSeek · Codex | DeepSeek · Claude Code | GLM · Kiana | GLM · Codex | GLM · Claude Code |",
        "|---|---:|---:|---:|---:|---:|---:|"]
    label={"all":"全体","project":"仓库","language":"语言","hard51":"Hard51"}
    blocks=defaultdict(list)
    for g in groups:
        blocks[(g["axis"],g["value"])].append(g)
    for (axis,value),gs in blocks.items():
        name="全体" if axis=="all" else label[axis]+" · "+({"True":"是","False":"否"}.get(str(value),str(value)))
        lines.append("| "+name+" | "+" | ".join(f"{g['artifact_full']} / {g['artifact_graded']} / {g['planned']}" for g in gs)+" |")
    lines += closed_projects_md(result, products)
    lines += candidate_events_md(result["tasks"],products)
    lines += interrupted_exports_md(result["tasks"],products)
    lines += core_binary_md(result,products)
    lines += image_clock_md(result["tasks"])
    coverage = required_label_coverage(result["tasks"])
    require("required_label_coverage" not in result or result["required_label_coverage"] == coverage,
            "reported coverage differs from frozen task label counts")
    covered = coverage["total"]
    lines += ["", "## 冻结题目的目标与回归测试覆盖", "",
              f"{covered['tasks']} 道正式题中有 {covered['tasks_without_regressions']} 道未登记回归标签。"
              "这些题的满分只确认登记的修复目标全部通过。下表以题为单位统计，覆盖情况与候选是否派发无关。",
              "", "目标项取自 FAIL_TO_PASS，回归项取自 PASS_TO_PASS。每题每组按官方测试名去重。"
              "两组共有的名称在各组各计一次，在必验并集中计一次。仓库合计逐题相加，同名测试出现在不同题中分别计数。", "",
              "| 仓库 | 正式题 | 有目标标签的题 | 无回归标签的题 | 目标项 | 回归项 | 两组共有项 | 必验并集项 |",
              "|---|---:|---:|---:|---:|---:|---:|---:|"]
    for name, scope in [*coverage["by_project"].items(), ("全部", covered)]:
        lines.append(f"| {name} | {scope['tasks']} | {scope['tasks_with_targets']} | {scope['tasks_without_regressions']} | "
                     f"{scope['fail_to_pass']} | {scope['pass_to_pass']} | {scope['shared']} | {scope['required_unique']} |")
    baseline=noop_baseline(result["tasks"])
    require("noop_label_baseline" not in result or result["noop_label_baseline"]==baseline,
            "empty control summary differs from underlying grouped credits")
    lines+=["",f"已有 {baseline['admitted']}/{baseline['planned']} 题通过金、空两项对照，"
           f"其中 {baseline['group_credit_known']} 题可从原评分器输出复算空补丁的分组获分。"]
    if baseline["group_credit_known"]:
        parts=[]
        for k,name in (("fail_to_pass","目标"),("pass_to_pass","回归")):
            group=baseline["groups"][k]
            parts.append(f"{name} {group['passed']}/{group['registered']} 项" if group["registered"] else f"{name}未登记")
        lines[-1]+=(f"在这 {baseline['group_credit_known']} 题中，空补丁分组获分为{'、'.join(parts)}。"
                    f"原输出列全必验名的有 {baseline['named_full']} 题，"
                    f"列出部分的有 {baseline['named_partial']} 题，未列出任何必验名的有 {baseline['named_empty']} 题，"
                    f"具名覆盖未知的有 {baseline['named_unknown']} 题。")
    lines+=["","## 端到端交付覆盖","",
            "超时总数包括主账或原生执行记录已确认的超时试次。归档按原补丁的实际字节数区分，缺归档表示无法核实原补丁。",
            "",
            "| 模型 | 产品 | 主账按时通过 / 可判 | 请求复核按时通过 / 可判 | 复核未知 | 超时总数 | 超时归档（非空 / 零字节 / 缺归档） | 超时非空全过 / 已评 | 超时零字节全过 / 已评 | 有补丁待评分 | 对照无效 | 未见派发 |",
            "|---|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|"]
    for g in blocks["all","all"]:
        lines.append(f"| {g['model'].split('/')[-1]} | {products[PRODUCTS.index(g['product'])]} | "
                     f"{g['primary_on_time_pass']} / {g['primary_on_time_decided']} | {g['on_time_pass']} / {g['on_time_decided']} | "
                     f"{g['on_time_unknown']} | {g['timeouts']} | "
                     f"{g['timeout_nonempty_patch']} / {g['timeout_empty_patch']} / {g['timeout_missing_patch']} | "
                     f"{g['timeout_nonempty_full']} / {g['timeout_nonempty_graded']} | {g['timeout_empty_full']} / {g['timeout_empty_graded']} | "
                     f"{g['ungraded_patches']} | {g['control_invalid']} | {g['no_dispatch_evidence']} |")
    lines+=["","## 逐题官方标签","","点击题名可查看原始需求，目标 / 回归列链接到该题的冻结测试配置。金、空及候选总分均按必验名称并集计算。"
            "空补丁格另列目标与回归各自已获分 / 登记数，共有名称在两组均获分时于总分计一次。"
            "具名覆盖不足时附原输出中出现的必验名称数。† 表示候选超时后留存的补丁。"
            "无评分的席位保留当时的证据状态。题号为该题提交标识的前八位，完整题号、镜像摘要和源路径列于 JSON。","",
            "| 仓库 · 题号与原始需求 | Hard51 | 目标 / 回归 | 金 | 空补丁总分与分组获分 | DeepSeek · Kiana | Codex | Claude Code | GLM · Kiana | Codex | Claude Code |",
            "|---|:---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|"]
    for t in result["tasks"]:
        base=t["controls"]
        oracle=base.get("oracle")
        gold=f"{oracle['passed']}/{oracle['required']}" if oracle else ("待核" if t["evidence_issue"] else "—")
        ordered={(c["model"],c["product"]):c for c in t["trials"]}
        labels=t["official_tests"]
        coverage_link=f"[{labels['fail_to_pass']} / {labels['pass_to_pass']}](<{t['frozen_config']['path']}>)"
        title = re.sub(r"([\\`*_\[\]<>|])", r"\\\1", t["title"])
        instruction = Path(t["frozen_config"]["path"]).parents[1] / "instruction.md"
        task_label = f"{t['project']} · {short_task(t['task'])}<br>[{title}](<{instruction}>)"
        row=[task_label,"是" if t["hard51"] else "否",coverage_link,gold,noop_label_cell(t)]
        row += [compact(ordered[m,p]) for m,p in product(MODELS,PRODUCTS)]
        lines.append("| "+" | ".join(row)+" |")
    lines+=named_observations_md(result["tasks"],products)
    lines+=["","## 逐份原补丁","","新增与丢失均以该题同版本的空补丁作逐标签对照。"
            "全过数采用原始官方判定。字节数计入实际提交的完整 Git 补丁，含二进制差异编码。模型档位、超时、待验及未派发另列。","",
            "| 题号 | 模型 | 产品 | 独立验收 | 具名 / 无记录 | 相对空补丁新增 / 丢失 | 按时交付（主账 / 请求复核） | 补丁字节数 | 补丁 SHA-256 |",
            "|---|---|---|---:|---:|---:|---|---:|---|"]
    for t in result["tasks"]:
        for c in t["trials"]:
            if not c["patch"]:
                continue
            grade=c["grade"] or {}
            observed=grade.get("named_observations")
            names=f"{observed['observed']} / {observed['unobserved']}" if observed is not None else "未知"
            delta=(f"{grade['newly_passing_vs_noop']} / {grade['lost_vs_noop']}" if "newly_passing_vs_noop" in grade else "—")
            terms={None:"未知",True:"通过",False:"未通过"}
            ontime=terms[c["primary_on_time"]]+" / "+terms[c["on_time"]]
            name=products[PRODUCTS.index(c["product"])]
            lines.append(f"| {short_task(t['task'])} | {c['model'].split('/')[-1]} | {name} | {compact(c)} | {names} | {delta} | {ontime} | "
                         f"{c['patch']['bytes']:,} | [`{c['patch']['sha256']}`]({c['patch']['path']}) |")
    if not any(c["patch"] for t in result["tasks"] for c in t["trials"]):
        lines.append("| — | — | — | — | — | — | — | — | — |")
    lines+=retained_md(result.get("retained_workspaces"))
    bad=[t for t in result["tasks"] if t["controls"]["state"]=="invalid" or t["evidence_issue"]]
    if bad:
        lines+=["","## 对照和证据待复核",""]
        for t in bad:
            ctl=t["controls"]
            why=t["evidence_issue"] or "金补丁与空补丁未构成有效正负对照"
            link=f" [对照目录]({ctl['path']})" if ctl.get('path') else ""
            lines.append(f"- {t['project']} · {short_task(t['task'])}，{why}。原六席保留。"+link)
    first=next((t for t in result["tasks"] if "NodeBB-f083cd55" in t["task"]),None)
    if first and first["controls"]["state"]=="admitted":
        ctl=first["controls"]; g=ctl["oracle"]; n=ctl["nop"]; s=first["counts"]
        lines+=["","## 首道正式 NodeBB 复算","",
            f"`f083cd55` 的金补丁通过 {g['passed']}/{g['required']}，空补丁通过 {n['passed']}/{n['required']}。"
            f"本题只有 {g['required']-n['passed']} 项 required 标签在空补丁上尚未通过。六份计划中，已有 {s['artifact_graded']} 份独立评分、"
            f"{s['artifact_full']} 份全过，主账 {s['primary_on_time_decided']} 份端到端可判，逐生成请求复核后 {s['on_time_decided']} 份可判。"
            f" [金补丁]({g['evidence']['verdict']['path']}) · [空补丁]({n['evidence']['verdict']['path']})"]
    differences=[c for t in result["tasks"] for c in t["trials"] if c["primary_on_time"]!=c["on_time"]]
    for c in differences:
        issues="、".join(k+" × "+str(v) for k,v in c["generation_review_issues"].items())
        turns="、".join(x["turn"] for x in c["generation_review_problem_turns"])
        if issues or c["evidence_issue"] or c["reviewed_delivery"]:
            lines+=["",f"{short_task(c['task'])} · {c['product']} · {c['model'].split('/')[-1]} 的两种交付口径存在差异。"
                    +(issues or c["evidence_issue"] or "原始计数请求影响模型档位检查")+"。"
                    +(f"涉及 {turns}。" if turns else "")+(f" [旁路证据]({c['trace']})" if c['trace'] else "")]
    lines+=["","机器结果含逐席完整身份、工件路径与 SHA、正式状态、档位复核及每个分层的端到端分母。"
            " [复算入口](../../../evals/tools/swe_results.py) · [原始正式账本]("+result["ledger"]["path"]+")"
            +(f" · [机器成绩单]({json_path})" if json_path is not None else "")]
    return "\n".join(lines)+"\n"


def main():
    p=argparse.ArgumentParser(description=__doc__)
    p.add_argument("--ledger",type=Path,default=REPORTS/"formal-900-live.json")
    p.add_argument("--checkout",type=Path,default=SOURCE)
    p.add_argument("--trace-root",type=Path,default=Path("/data/kiana-evals/wiretap/isolated-actors-dec01"))
    p.add_argument("--inference-cache",type=Path,default=REPORTS/"formal-inference-cache.json")
    p.add_argument("--json",type=Path,default=REPORTS/"formal-swe-360-artifacts.json")
    p.add_argument("--md",type=Path,default=LOGS/"three-way-swe-results.md")
    a=p.parse_args()
    result=build(a.ledger,a.checkout,trace_root=a.trace_root,cache_file=a.inference_cache)
    write(a.json,json.dumps(result,ensure_ascii=False,indent=2,allow_nan=False)+"\n")
    write(a.md,md(result,a.json.resolve()))
    print(json.dumps(result["total"]))


if __name__=="__main__":
    main()
