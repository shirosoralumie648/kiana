"""Read the registered 360 Kiana ablation identities and their original first-attempt evidence."""
import argparse
from collections import Counter
from datetime import datetime, timezone
import hashlib
import json
import os
from pathlib import Path
import re
import uuid
from urllib.parse import urlsplit

import register
import observation
from arms import PLAIN, WORK, DELEGATE
from compare_formal import pair
from engineering_results import DIMENSIONS
from formal_report import write

PIN = "85d89b170fe37901d6fde0352b41a3e7cd947d28ee7b64efffe9bd08bbda3384"
ENDPOINTS = ("on_time_full", "artifact_full", "profile_reviewed_on_time_full")
ARM_NAMES = {PLAIN:"普通禁委派", WORK:"Work 禁委派", DELEGATE:"Work 开放委派"}
END_NAMES = {"on_time_full":"按时完整", "artifact_full":"独立终验工件", "profile_reviewed_on_time_full":"协议核验后按时完整"}
SHA = re.compile(r"[0-9a-f]{64}")
WIRE = re.compile(r"turn-[0-9]+\.(?:req\.json|req\.raw|resp\.summary\.json|meta\.json)")
UNPINNED = object()


def need(ok, reason):
    if not ok:
        raise ValueError(reason)


def blob(path, expected=UNPINNED):
    need(path.is_file() and not path.is_symlink(), "missing_or_unsafe_evidence")
    data = path.read_bytes()
    h = hashlib.sha256(data).hexdigest()
    need(expected is UNPINNED or h == expected, "evidence_digest_differs")
    return data, {"path":str(path), "sha256":h}


def doc(path, expected=UNPINNED):
    data, ref = blob(path, expected)
    obj = json.loads(data)
    need(isinstance(obj, dict), "invalid_evidence_object")
    return obj, ref


def lookup(root, rel):
    bits = Path(rel)
    need(not bits.is_absolute() and ".." not in bits.parts, "unbound_source_path")
    current = root
    for part in bits.parts:
        current = current / part
        need(not current.is_symlink(), "linked_source_path")
    return current


def protocol(root, reg, trace):
    p = root / "execution-protocol.json"
    if not os.path.lexists(p):
        return None
    execplan, ref = doc(p)
    need(execplan["run_id"] == reg["ledger"]["run_id"] and execplan["registration_sha256"] == PIN, "wrong_execution_freeze")
    runtime = execplan["runtime"]
    need((runtime["image"],runtime["binary_sha256"],runtime["binary_version"],runtime["internal_network"]) ==
         (reg["image_id"],reg["actor_cli"]["expected_sha256"],reg["actor_cli"]["expected_version"],reg["network"]),
         "runtime_identity_differs")
    need(Path(execplan["wiretap_root"]).resolve() == trace.resolve(), "different_gateway_archive")
    sources = execplan["runtime_sources"]
    prefix = "suites/engineering/heldout/ablation/"
    need(all(prefix + name in sources for name in ("execute.py","switch_runner.py","engineering_runner.py","observation.py","arms.py"))
         and sources[prefix+"arms.py"] == reg["helpers"]["registration"]["arms.py"], "execution_sources_incomplete")
    for name,h in sources.items():
        blob(lookup(root,"execution-code/"+name),h)
    primary = execplan["primary"]
    need(primary["cells"] == 900 and SHA.fullmatch(primary["seal_sha256"])
         and sum(primary["dispositions"].values()) == 900, "unbound_primary_close")
    ledger, primary_ref = doc(Path(primary["ledger_path"]),primary["ledger_sha256"])
    need(ledger["total"]["planned"] == len(ledger["trials"]) == 900, "incomplete_sealed_primary")
    indexed={r["trial_id"]:r for r in ledger["trials"]}
    need(len(indexed)==900,"duplicate_primary_ids")
    for c in reg["ledger"]["trials"]:
        paired=indexed[c["primary_trial_id"]]
        need(all(paired[k]==c[k] for k in ("track","task","model","product","repeat"))
             and paired["condition"]==(c["condition"] if c["track"]=="switch" else "project"),
             "different_primary_matched_cell")
    return {"ref":ref,"sealed_primary":primary_ref,"primary_seal_sha256":primary["seal_sha256"]}


def same_cell(row, cell):
    return all(type(row.get(k)) is type(v) and row.get(k) == v for k,v in cell.items())


def clean_id(s):
    try:
        return str(uuid.UUID(s)) == s
    except (TypeError, ValueError, AttributeError):
        return False


def as_grade(v):
    need(isinstance(v,dict) and type(v.get("passed")) is bool, "invalid_external_grade")
    return v["passed"]


def switch_grade(cell, receipt, directory, reg, out):
    name = "strict-receipt.json"
    need(Path(receipt["evidence"]) == directory/name, "wrong_strict_path")
    raw, ref = doc(directory/name,receipt["raw_result_sha256"])
    need(ref["sha256"] == receipt["strict_receipt_sha256"] and
         all(raw.get(k)==cell[k] for k in ("model","condition","task","product")) and
         raw["wiretap_tag"]==out["wiretap_tag"] and raw["image"]==reg["image_id"] and raw["timeout_seconds"]==900,
         "wrong_strict_identity")
    journal = directory/"switch-events.jsonl"
    need(Path(receipt["events_evidence"]) == journal, "wrong_switch_journal")
    journal_bytes, jr = blob(journal,receipt["events_sha256"])
    events = [json.loads(line) for line in journal_bytes.splitlines()]
    need(events and events[0].get("kind")=="attempt" and events[0].get("trial_id")==cell["trial_id"]
         and events[0].get("arm")==cell["arm"] and events[0].get("wiretap_tag")==out["wiretap_tag"], "wrong_event_journal")
    out["sources"].update(raw=ref,journal=jr)
    order = reg["wall_clock"]["switch"]["orders"][cell["condition"]]
    turns = raw["turns"]
    need([t["event"] for t in turns] == order[:len(turns)] and turns == receipt["turns"], "turn_order_or_binding")
    phases = {p:None for p in order}
    seen = {}
    for i,t in enumerate(turns):
        event=t["event"]
        need(t["work"]==("B" if event=="b-done" else "A") and t["channel"]=="main" and t["product"]=="kiana"
             and clean_id(t["session_id"]), "unbound_switch_session")
        seen[event]=t
        if "checkpoint" in t:
            phases[event]=as_grade(t["checkpoint"])
    s=raw["status"]
    need(s == receipt["strict_status"] and receipt["status"]==("unclassified_error" if s=="client_error" else s),
         "strict_outcome_differs")
    if s=="completed":
        need(list(seen)==order and all(v is True for v in phases.values()), "incomplete_successful_sequence")
        end=as_grade(raw["final"])
        grades=[e for e in events if e.get("kind")=="grader" and e.get("phase")=="final" and e.get("state")=="returned"]
        need(len(grades)==1 and grades[0]["result"]==raw["final"] and type(grades[0]["within_deadline"]) is bool,
             "missing_final_deadline_grade")
        artifact=end
        on_time=end and grades[0]["within_deadline"]
    elif s=="checkpoint_failed":
        need(turns and phases[turns[-1]["event"]] is False and all(phases[t["event"]] is True for t in turns[:-1])
             and "final" not in raw, "unconfirmed_checkpoint_failure")
        artifact,on_time=None,False
    else:
        need(s in ("agent_timeout","client_error","infra_error") and "final" not in raw, "unknown_strict_terminal")
        artifact,on_time=None,False if s=="agent_timeout" else None
    expected_reward=int(artifact) if artifact is not None else 0 if s=="checkpoint_failed" else None
    need(receipt["reward"] == raw["reward"] == expected_reward and receipt["on_time_full"] is on_time, "strict_score_differs")
    first,last=seen.get("a-start"),seen.get("final")
    resumed=None
    if first and last:
        resumed=(last["resumed"] is True and first["session_id"]==last["session_id"] and
                 first["work_id"]==last["work_id"] and
                 (first["work_id"] is None if cell["arm"]==PLAIN else type(first["work_id"]) is int and first["work_id"]>0))
    need(resumed is receipt["a_resume_verified"],"resume_claim_differs")
    out.update(as_scored_reward=expected_reward,artifact_full=artifact,on_time_full=on_time,
               stages=phases,a_resume_verified=resumed,b_acknowledged="b-done" in seen)


def engineering_grade(cell, receipt, directory, fixture, out):
    actor,ref=doc(directory/"actor-outcome.json")
    out["sources"]["actor"]=ref
    need(actor["project_identity"]==receipt["project_identity"] and
         actor["project_identity"]["sha256"]==fixture["identity_sha256"],"wrong_engineering_fixture")
    need(actor["actor_status"]==actor["status"]==receipt["actor_status"] and
         actor.get("turn")==receipt.get("turn") and actor["actor_seconds"]==receipt["actor_seconds"]
         and actor["actor_finished_unix"]==receipt["actor_finished_unix"],"engineering_actor_differs")
    who=actor["actor_status"]
    need(who in ("completed","agent_timeout","unclassified_error"),"unknown_engineering_actor")
    if who=="completed":
        turn=actor["turn"]
        need(isinstance(turn,dict) and turn.get("product")=="kiana" and turn.get("channel")=="main" and
             clean_id(turn.get("session_id")) and turn.get("resumed") is False, "engineering_native_ack_missing")
    out["actor_status"]=who
    if receipt.get("grade_error"):
        p=Path(receipt["evidence"])
        need(p in (directory/"actor-outcome.json",directory/"external_grade.json") and receipt["reward"] is None,
             "wrong_ungraded_engineering_evidence")
        _,out["sources"]["raw"]=blob(p,receipt["raw_result_sha256"])
        need(receipt["on_time_full"] is (False if who=="agent_timeout" else None), "ungraded_delivery")
        out["on_time_full"]=False if who=="agent_timeout" else None
        return
    p=directory/"external_grade.json"
    need(Path(receipt["evidence"])==p and receipt["grade_sha256"]==receipt["raw_result_sha256"], "wrong_engineering_grader")
    grade,ref=doc(p,receipt["raw_result_sha256"])
    full=as_grade(grade)
    checks={c["id"]:as_grade(c) for c in grade["checks"]}
    need(len(checks)==len(grade["checks"]) and set(checks)==set(DIMENSIONS[cell["task"]]) and
         all(checks.values()) is full and receipt["checks_passed"]==sum(checks.values())
         and receipt["checks_total"]==len(checks) and receipt["reward"]==int(full), "incomplete_engineering_checks")
    on_time=full if who=="completed" else False if who=="agent_timeout" else None
    need(receipt["on_time_full"] is on_time and receipt["status"]==who, "engineering_score_differs")
    out["sources"]["raw"]=ref
    out.update(as_scored_reward=int(full),artifact_full=full,on_time_full=on_time,checks=checks)


def wire_model(row, folder, model):
    turn=row["turn"]
    need(re.fullmatch(r"turn-[0-9]+",turn) is not None,"invalid_wire_turn")
    req,_=doc(folder/(turn+".req.json"))
    meta,_=doc(folder/(turn+".meta.json"))
    path=urlsplit(meta["path"]).path
    response=meta.get("response_summary") or doc(folder/(turn+".resp.summary.json"))[0]
    if path=="/v1/messages":
        effort=(req.get("output_config") or {}).get("effort")
    elif path=="/v1/responses":
        effort=(req.get("reasoning") or {}).get("effort")
    elif path=="/v1/chat/completions":
        effort=req.get("reasoning_effort")
    else:
        raise ValueError("wrong_generation_route")
    need(meta["turn"]==int(turn[5:]) and meta["trial_id"]==folder.name and meta["method"]=="POST" and
         req["model"]==response["model"]==model and row.get("effort")==effort and
         (row["session_role"]!="main" or effort=="high"), "raw_generation_profile_differs")


def verify_observation(cell, receipt, directory, trace, out):
    val,ref=doc(directory/"evidence.json",receipt["observation_sha256"])
    out["sources"]["observation"]=ref
    profile=val["protocol_status"]
    need(profile in ("verified","unverified","deviation") and profile==receipt["protocol_status"],"profile_status_differs")
    if val.get("capture_complete") is False and val.get("trial_id") is None:
        need(profile=="unverified","unbound_observation")
        out["protocol_status"]="unverified"
        return
    need(val.get("trial_id")==cell["trial_id"] and val.get("arm")==cell["arm"],"observation_identity_differs")
    wire=val["wiretap"]
    need(wire["tag"]==out["wiretap_tag"],"gateway_tag_differs")
    wire_dir=lookup(trace,wire["tag"])
    manifest=wire["artifacts"]
    names={f["name"] for f in manifest}
    need(len(names)==len(manifest) and all(WIRE.fullmatch(s) for s in names),"invalid_trace_manifest")
    for f in manifest:
        p=lookup(wire_dir,f["name"])
        need(p.stat().st_size==f["bytes"],"trace_size_differs")
        blob(p,f["sha256"])
    if wire_dir.exists():
        need({p.name for p in wire_dir.iterdir() if WIRE.fullmatch(p.name)}==names, "trace_file_set_changed")
    if val.get("cli_journal_sha256"):
        blob(directory/(cell["track"]+"-events.jsonl"),val["cli_journal_sha256"])
    native_unknown=set()
    native=observation.native_observations(directory,cell["track"],native_unknown)
    frozen_sessions=val.get("session_artifacts", [])
    def source_keys(sources):
        return sorted((r["session_id"],r["relative_path_sha256"],r["sha256"]) for r in sources)
    need(source_keys(frozen_sessions)==source_keys(native["sources"]), "native_transcript_digest_differs")
    stored_work=val.get("work_ledger_artifacts_sha256",[])
    if stored_work or val.get("worker_runs"):
        _,work_hashes=observation.work_records(directory,native,native_unknown)
        need(sorted(stored_work)==sorted(work_hashes),"work_ledger_digest_differs")
    if profile=="verified":
        need(manifest and not val.get("protocol_unknowns") and not val.get("protocol_deviations"),"verified_profile_has_gaps")
        generation=[r for r in wire["requests"] if r["kind"]=="generation"]
        need(any(r["session_role"]=="main" for r in generation) and all(
            r["session_role"] in ("main","child") and (r["session_role"]!="main" or r["effort"]=="high") and
            r["request_model"]==cell["model"] and r["returned_model"]==cell["model"] for r in generation),
            "main_generation_not_verified")
        for r in generation:
            need(r["session_id"] in (native["main"] if r["session_role"]=="main" else native["reachable"]-native["main"]),
                 "native_request_session_unbound")
            wire_model(r,wire_dir,cell["model"])
    reviewed=out["on_time_full"] if profile=="verified" else None
    stored=receipt["on_time_full"] if profile=="verified" else None
    need(receipt.get("profile_reviewed_on_time_full") is stored,"reviewed_delivery_differs")
    unknowns=set(val.get("unknowns",[]))
    native_complete=bool(val.get("session_artifacts")) and not (unknowns & {
        "native_transcripts_missing_or_unsafe","unsafe_native_evidence","unreadable_native_transcript",
        "unlinked_or_missing_native_session","invalid_child_link","inconsistent_child_session_header","main_session_evidence_incomplete"})
    out.update(protocol_status=profile,profile_reviewed_on_time_full=reviewed,
               observed_child_count=val.get("observed_child_count") if native_complete else None,
               worker_peak=val.get("worker_peak"),compaction_count=val.get("observed_compaction_count") if native_complete else None,
               profile_issues={"unknown":sorted(unknowns),"deviations":val.get("protocol_deviations",[])})
    req=wire["requests"]
    generations=[r for r in req if r["kind"]=="generation"]
    out["observed_efforts"]=dict(Counter((r.get("session_role") or "unattributed")+"/"+(r.get("effort") or "unknown") for r in generations))
    g=(wire.get("profile_review") or {}).get("generation") or {}
    out["complete_generation_tokens"]=g.get("complete_logical_tokens")
    if generations and profile=="verified" and all(isinstance(r.get("called_tools"),list) and None not in r["called_tools"] for r in generations):
        out["observed_task_calls"]=sum(r["called_tools"].count("task") for r in generations)


def issue(exc):
    return str(exc) if type(exc) is ValueError and re.fullmatch(r"[a-z_]+",str(exc)) else type(exc).__name__


def inspect(cell, root, reg, proto, trace):
    tag="kiana__"+cell["trial_id"]
    r={**cell,"wiretap_tag":tag,"state":"not_dispatched","claimed":False,"protocol_status":None,"sources":{},
       **{k:None for k in ENDPOINTS},"as_scored_reward":None,"actual_billed_usd":None,"stages":None,
       "checks":None,"actor_status":None,"a_resume_verified":None,"b_acknowledged":None,"observed_child_count":None,
       "worker_peak":None,"compaction_count":None,"observed_task_calls":None,"observed_efforts":None,
       "complete_generation_tokens":None,"issues":[]}
    try:
        directory=lookup(root,cell["result_dir"])
        if not directory.exists():
            if os.path.lexists(trace/tag):
                r["state"]="gateway_without_dispatch"
            return r
        need(proto is not None and directory.is_dir(),"missing_execution_protocol")
        if not (directory/"dispatch.json").exists():
            r["state"]="directory_without_dispatch"
            return r
        marker,dispatch_ref=doc(directory/"dispatch.json")
        need(same_cell(marker,cell) and marker["registration_sha256"]==PIN and
             marker["execution_protocol_sha256"]==proto["ref"]["sha256"] and marker["wiretap_tag"]==tag, "wrong_dispatch_identity")
        r["sources"]["dispatch"]=dispatch_ref
        r["claimed"]=True
        if not (directory/"receipt.json").exists():
            r["state"]="dispatch_without_terminal"
            return r
        receipt,ref=doc(directory/"receipt.json")
        need(same_cell(receipt,cell) and receipt["execution_protocol_sha256"]==proto["ref"]["sha256"] and
             receipt["dispatch_sha256"]==dispatch_ref["sha256"] and receipt["attempt"]==1 and receipt["wiretap_tag"]==tag and
             receipt["requested_effort"]=="high" and receipt["status"] in
             ("completed","agent_timeout","unclassified_error","infra_error","checkpoint_failed"),"wrong_terminal_identity")
        r.update(state=receipt["status"])
        r["sources"]["receipt"]=ref
    except (ValueError,KeyError,IndexError,TypeError,OSError) as exc:
        r["state"]="identity_unverified"
        r["issues"].append(issue(exc))
        return r
    try:
        if receipt.get("evidence"):
            if cell["track"]=="switch":
                switch_grade(cell,receipt,directory,reg,r)
                r["actor_status"]=r["state"]
            else:
                engineering_grade(cell,receipt,directory,reg["fixtures"]["engineering"][cell["task"]],r)
        else:
            need(receipt["reward"] is None and receipt["on_time_full"] is None,"missing_raw_grade")
    except (ValueError,KeyError,IndexError,TypeError,OSError) as exc:
        r["issues"].append("grade/"+issue(exc))
        for field in ("as_scored_reward", "artifact_full", "on_time_full", "checks", "stages", "a_resume_verified"):
            r[field]=None
    try:
        verify_observation(cell,receipt,directory,trace,r)
    except (ValueError,KeyError,IndexError,TypeError,OSError) as exc:
        r["issues"].append("observation/"+issue(exc))
        r["protocol_status"]="unverified"
        r["profile_reviewed_on_time_full"]=None
    return r


def counts(values):
    return {"yes":sum(x is True for x in values),"no":sum(x is False for x in values),"unknown":sum(x is None for x in values)}


def effects(rows, reg, *, draws=5000, seed=20261201):
    result=[]
    for metric in ENDPOINTS:
        ix={(r["track"],r["model"],r["condition"],r["task"],r["arm"],r["repeat"]):
            "passed" if r[metric] is True else "failed" if r[metric] is False else "unknown" for r in rows}
        def add(source, tasks, track, model, conditions, a, b, kind, arm=None):
            p=pair(source,tasks,track,model,conditions,a,b,draws=draws,seed=seed)
            raw=Counter()
            for t in p["task_rows"]:
                if not t["complete"]:
                    continue
                vals=t["repeat_statuses"]
                for i in range(3):
                    lhs=int(vals[conditions[0]][a][i]=="passed")-int(vals[conditions[0]][b][i]=="passed")
                    if len(conditions)==2:
                        lhs-=int(vals[conditions[1]][a][i]=="passed")-int(vals[conditions[1]][b][i]=="passed")
                    raw[(lhs>0)-(lhs<0)]+=1
            p["included_repeat_wins_ties_losses"]={"wins":raw[1],"ties":raw[0],"losses":raw[-1]}
            result.append({**p,"endpoint":metric,"kind":kind,"track":track,"model":model,"conditions":conditions,"arm":arm})
        for model in register.MODELS:
            st=sorted(reg["fixtures"]["switch"])
            et=sorted(reg["fixtures"]["engineering"])
            for condition in ("serial","switch"):
                add(ix,st,"switch",model,[condition],WORK,PLAIN,"work_minus_plain")
            for a,b,key in ((WORK,PLAIN,"work_minus_plain"),(DELEGATE,WORK,"delegation_available_minus_disabled")):
                add(ix,et,"engineering",model,["delivery"],a,b,key)
            for arm in (PLAIN,WORK):
                # Treat the two orderings of this same arm as the paired entities.
                mapped={("switch",model,arm,t,cond,n):ix["switch",model,cond,t,arm,n]
                        for t in st for cond in ("serial","switch") for n in (1,2,3)}
                add(mapped,st,"switch",model,[arm],"serial","switch","serial_minus_switch",arm)
            add(ix,st,"switch",model,["serial","switch"],WORK,PLAIN,"switch_loss_work_minus_plain")
    return result


def summarize(rows):
    by={}
    for r in rows:
        key=(r["track"],r["model"],r["condition"],r["arm"])
        by.setdefault(key,[]).append(r)
    groups=[]
    for (track,model,condition,arm),members in by.items():
        measures={m:counts([r[m] for r in members]) for m in ENDPOINTS}
        secondary={}
        for k in ("observed_child_count","worker_peak","compaction_count","observed_task_calls","complete_generation_tokens"):
            vals=[r[k] for r in members if type(r[k]) is int]
            secondary[k]={"known":len(vals),"unknown":len(members)-len(vals),"zero":vals.count(0),"sum_known":sum(vals) if vals else None}
        efforts=Counter()
        for r in members:
            efforts.update(r["observed_efforts"] or {})
        groups.append({"track":track,"model":model,"condition":condition,"arm":arm,"planned":len(members),
                       "claimed":sum(r["claimed"] for r in members),"states":dict(Counter(r["state"] for r in members)),
                       "profiles":dict(Counter(r["protocol_status"] or "unknown" for r in members)),
                       "endpoints":measures,"secondary":secondary,"observed_request_efforts":dict(efforts),
                       "actual_billed_usd":None,
                       "a_resume":counts([r["a_resume_verified"] for r in members]) if track=="switch" else None})
    return groups


def engineering_checks(rows):
    grouped={}
    for r in rows:
        if r["track"]!="engineering":
            continue
        grouped.setdefault((r["task"],r["model"],r["arm"]),[]).append(r)
    dimensions=[]
    for (t,m,a),members in grouped.items():
        late=[r for r in members if r["actor_status"]=="agent_timeout"]
        dimensions.append({"task":t,"model":m,"arm":a,"planned":len(members),"actor_timeouts":len(late),
                           "timeout_artifact":counts([r["artifact_full"] for r in late]),
                           "checks":{key:counts([(r["checks"] or {}).get(key) for r in members]) for key in DIMENSIONS[t]},
                           "checks_at_timeout":{key:counts([(r["checks"] or {}).get(key) for r in late]) for key in DIMENSIONS[t]}})
    return dimensions


def build(data_root, registration=register.HERE/"registration.json"):
    data_root=Path(data_root).resolve()
    reg,regref=doc(registration,PIN)
    ledger=reg["ledger"]["trials"]
    root=lookup(data_root,reg["result_root"])
    need(len(ledger)==360 and len({r["trial_id"] for r in ledger})==360,"unexpected_registered_cells")
    eng_plan=str(Path(register.ENGINEERING)/"plan.json")
    parents={p:doc(lookup(data_root,p),h)[0] for p,h in reg["plan_inputs"].items()}
    original=parents[eng_plan]
    trace=Path(original["wiretap_root"])
    proto=protocol(root,reg,trace)
    rows=[inspect(cell,root,reg,proto,trace) for cell in ledger]
    return {"schema_version":1,"snapshot_utc":datetime.now(timezone.utc).isoformat(),"registration":regref,
            "execution_protocol":proto,"result_root":str(root),"trace_root":str(trace),"planned":360,
            "claimed":sum(r["claimed"] for r in rows),"terminal_receipts":sum("receipt" in r["sources"] for r in rows),
            "states":dict(Counter(r["state"] for r in rows)),"actual_billed_usd":None,"bootstrap":reg["bootstrap"],
            "groups":summarize(rows),"engineering_dimensions":engineering_checks(rows),
            "comparisons":effects(rows,reg,draws=reg["bootstrap"]["draws"],seed=reg["bootstrap"]["seed"]),"trials":rows}


def markdown(report):
    lines=["# Kiana 普通会话、Work 与委派的预登记配对结果","",
           f"截至 {report['snapshot_utc']}，360 个登记席位中有 {report['claimed']} 个可核验派发，"
           f"{report['terminal_receipts']} 份可核验终态回执。切换共 288 席，工程共 72 席。"
           "登记时已经看到部分三方主测结果。档位、工具或请求身份缺证时，仍保留已核实的原始工件与按时交付结果。实付金额未知。"
           f"[预登记]({report['registration']['path']})"]
    if report["execution_protocol"]:
        lines.append(f"[冻结执行协议]({report['execution_protocol']['ref']['path']})")
    lines+=["","## 登记臂的覆盖与终点","",
            "三项结果依次为独立终验工件、按时完整和协议核验后按时完整，每格显示通过 / 可判 / 计划。"
            "切换中止在中间里程碑时，按时完整记失败，独立终验工件保留未知。超时工程按已交付的工作区独立评分。",
            "","| 轨道 / 顺序 | 模型 | 条件 | 已派发 | 独立终验工件 | 按时完整 | 协议核验后按时完整 |","|---|---|---|---:|---:|---:|---:|"]
    for g in report["groups"]:
        def unit(k):
            d=g["endpoints"][k]
            return f"{d['yes']} / {d['yes']+d['no']} / {g['planned']}"
        lines.append(f"| {g['track']} / {g['condition']} | {g['model'].split('/')[-1]} | {ARM_NAMES[g['arm']]} | {g['claimed']} | "
                     f"{unit('artifact_full')} | {unit('on_time_full')} | {unit('profile_reviewed_on_time_full')} |")
    labels={"work_minus_plain":"Work 禁委派 − 普通禁委派","delegation_available_minus_disabled":"Work 开放 − 禁委派",
            "serial_minus_switch":"串行 − 交错","switch_loss_work_minus_plain":"切换损失之差（Work − 普通）"}
    def pct(x):
        return "—" if x is None else f"{100*x:+.1f}"
    lines+=["","## 同题配对差与 95% 区间","",
            "每个模型单列。两条件各三轮可判才计入该题，差之差还需两种顺序都齐全。各题等权，至少两题才给出按题重采样的百分位区间。"
            "切换损失是串行通过率减去交错通过率，差之差为 Work 的切换损失减去普通会话的切换损失。"
            "委派臂包括模型选择零次委派的席位。胜 / 平 / 负以纳入的原始配对轮计，JSON 另存每题的三轮结果。",
            "","| 终点 | 模型 | 轨道 / 顺序 | 对比 | 可配轮 / 计划轮 | 完整题 / 计划题 | 胜 / 平 / 负 | 差（百分点） | 95% 区间 |",
            "|---|---|---|---|---:|---:|---:|---:|---:|"]
    for c in report["comparisons"]:
        ci=c["paired_bootstrap_95"];wins=c["included_repeat_wins_ties_losses"]
        condition=ARM_NAMES[c["arm"]] if c["arm"] else "、".join(c["conditions"])
        lines.append(f"| {END_NAMES[c['endpoint']]} | {c['model'].split('/')[-1]} | {c['track']} / {condition} | {labels[c['kind']]} | "
                     f"{c['observed_repeat_pairs']}/{c['planned_repeat_pairs']} | {c['complete_tasks']}/{c['planned_tasks']} | "
                     f"{wins['wins']}/{wins['ties']}/{wins['losses']} | {pct(c['mean_difference'])} | "
                     + (f"{pct(ci[0])} 至 {pct(ci[1])}" if ci else "—")+" |")
    lines+=["","## 恢复、协议证据与工程分项","",
            "会话日志确认 A 的原会话恢复，Work 臂还需原 Work ID。子代理数和并发峰值依赖原生证据，压缩依赖可信会话记录。"
            "各列仅计有证据的席位，未核实的零值不计入已知。","",
            "| 模型 / 条件 | 轨道 / 顺序 | A 恢复成功 / 可判 | 已核验 / 偏离 / 未核验 | 有证据零次委派调用 / 已知 | 并发峰值已知 | 压缩数已知 |",
            "|---|---|---:|---:|---:|---:|---:|"]
    for g in report["groups"]:
        resume=g["a_resume"]; p=g["profiles"]; t=g["secondary"]["observed_task_calls"]
        coverage="—" if resume is None else f"{resume['yes']}/{resume['yes']+resume['no']}"
        lines.append(f"| {g['model'].split('/')[-1]} / {ARM_NAMES[g['arm']]} | {g['track']} / {g['condition']} | {coverage} | "
                     f"{p.get('verified',0)}/{p.get('deviation',0)}/{g['planned']-p.get('verified',0)-p.get('deviation',0)} | "
                     f"{t['zero']}/{t['known']} | {g['secondary']['worker_peak']['known']}/{g['planned']} | "
                     f"{g['secondary']['compaction_count']['known']}/{g['planned']} |")
    lines+=["","| 工程 | 模型 / 条件 | 超时工件通过 / 可判 / 超时 | 各分项通过 / 可判（含超时工件） |","|---|---|---:|---|"]
    for g in report["engineering_dimensions"]:
        if not g["actor_timeouts"] and not any(v["unknown"]!=g["planned"] for v in g["checks"].values()):
            continue
        t=g["timeout_artifact"]
        d="、".join(f"{DIMENSIONS[g['task']][k]} {v['yes']}/{v['yes']+v['no']}" for k,v in g["checks"].items())
        lines.append(f"| {g['task']} | {g['model'].split('/')[-1]} / {ARM_NAMES[g['arm']]} | "
                     f"{t['yes']}/{t['yes']+t['no']}/{g['actor_timeouts']} | {d} |")
    return "\n".join(lines)+"\n"


def main():
    cli=argparse.ArgumentParser(description=__doc__)
    cli.add_argument("--data-root",type=Path,default=Path("/data/kiana-evals"))
    cli.add_argument("--json",type=Path,required=True)
    cli.add_argument("--markdown",type=Path,required=True)
    args=cli.parse_args()
    data=args.data_root.resolve()
    result=build(data)
    outputs=[p.resolve() for p in (args.json,args.markdown)]
    protected=[data/d for d in ("runs","datasets","counterfactuals","wiretap")]+[register.HERE,Path(result["trace_root"])]
    if len(set(outputs))!=2 or any(p.is_relative_to(root) for p in outputs for root in protected):
        cli.error("the two report destinations must be distinct and outside source evidence")
    if not result["claimed"] and not result["terminal_receipts"]:
        print("360 planned, no verified dispatch; report publication skipped")
        return
    write(args.json,json.dumps(result,ensure_ascii=False,indent=2,allow_nan=False)+"\n")
    write(args.markdown,markdown(result))
    print(f"{result['claimed']} claimed, {result['terminal_receipts']} terminal receipts / 360")


if __name__=="__main__":
    main()
