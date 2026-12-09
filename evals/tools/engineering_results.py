"""Summarize independently scored artifacts from the formal 108-slot engineering ledger."""
import argparse
from collections import Counter
from datetime import datetime
from itertools import product
import hashlib
import json
from pathlib import Path
import re

from formal_report import DASK, DVC, MODELS, PRODUCTS, write
import engineering_overlap
from evo_grade_review import failed_as, grading_paths, unchanged_inputs


DIMENSIONS = {
    "click": {"dispatch":"真实命令与类型分派","incremental":"增量执行和回放","validation":"输入校验","crash_recovery":"崩溃恢复与写入互斥"},
    "diskcache": {"exchange-format-binary-tag-expiry-no-clobber":"可移植格式与覆盖保护",
        "incremental-restore-resume-and-old-client":"增量恢复与旧客户端","malformed-tail-and-zero-limit-leave-target-intact":"异常输入与零上限",
        "skip-expired-on-restore":"过滤过期条目","fault-after-first-write-rolls-back-cursor-and-cache":"故障回滚",
        "six-process-resume-and-independent-bundles":"多进程恢复","sdk-capture":"SDK 导出"},
    "networkx": {"existing_networkx":"原有 API","seed_and_history":"初始版本与历史","transaction_atomicity":"事务原子性",
        "impact_batches":"依赖影响批次","rollback_and_cas":"回滚与条件更新","concurrent_clients":"并发客户端","wide_and_deep":"宽图与深图"},
    "tinydb": {"legacy":"旧数据兼容","replay_and_scope":"回放及作用域","rollback_and_tombstone":"回滚与删除标记",
        "invalid_batch":"无效批次","concurrent":"并发","interrupt_and_recover":"中断恢复"},
}
PUBLIC = {DVC:"DVC 3.12.0→3.13.0", DASK:"Dask 2023.6.0→2023.6.1"}
SLOT = "public-engineering-slot-2"
GROUPS = ("FAIL_TO_PASS", "PASS_TO_PASS")
RETAINED_ADMISSION_SHA="6fd6ccd2f64a1160cdffefebc70fe9af579f0b73ad141967030f663397fb3c79"
RETAINED_DASK = {
    "claude-code": ("57b8002871e1d324284cb2a053298fbbff565153e5371ad9a768bddf0a4d18a1",
                    "65991d8ad67ab70a7d2962fc7531744e57b6b0e0aec36bb0d4bf986c7ccdf419"),
    "kiana": ("616f79c13b78f99f893ab015cf0222f0bbab2c7f11d044c35ea5daf53b9611af",
              "69f08dd3a60873c6e80775e3ddef583789125c3cccb8e70e465a64789832ef7c"),
}


def require(value, message):
    if not value:
        raise ValueError(message)


def digest(data):
    return hashlib.sha256(data).hexdigest()


def evidence(path, reference=None):
    data = path.read_bytes()
    ref = dict(path=str(path), sha256=digest(data), bytes=len(data))
    if reference is not None:
        require(Path(reference["path"]).resolve() == path.resolve() and reference["sha256"] == ref["sha256"],
                f"evidence changed or misbound: {path}")
    return data, ref


def linked(ref, path):
    data, actual = evidence(path, ref)
    return json.loads(data), actual


def test_group(data):
    if data is None:
        return None
    require(isinstance(data,dict), "invalid official test group")
    success, failure = data.get("success"), data.get("failure")
    if success is None or failure is None:
        return None
    require(isinstance(success,list) and isinstance(failure,list) and all(isinstance(t,str) for t in success+failure)
            and len(set(success+failure)) == len(success)+len(failure), "invalid or duplicate official tests")
    return set(success), set(failure)


def official_dimensions(details, baseline):
    outputs = {}
    for g in GROUPS:
        raw = test_group((details.get("tests_status") or {}).get(g))
        expected = baseline[g]
        success, failure = raw if raw is not None else (set(),set())
        require((success|failure) <= expected, f"unexpected official cases in {g}")
        outputs[g] = {"expected":len(expected), "credited":len(success) if success or failure else None,
                      "not_credited":len(failure) if success or failure else None,
                      "unreported":len(expected-success-failure), "fully_reported":bool(expected) and success|failure == expected}
    return outputs


def explicit_log_statuses(data, baseline):
    # The official SWE harness can mark a missing test ID as a failure. Report
    # affirmative pytest status lines separately, without inferring a failed run.
    text = data.decode(errors="replace")
    begin, end = ">>>>> Start Test Output", ">>>>> End Test Output"
    if begin not in text or end not in text.split(begin,1)[1]:
        return None
    expected = set.union(*baseline.values())
    observations = {}
    for line in text.split(begin,1)[1].split(end,1)[0].splitlines():
        m = re.match(r"^(PASSED|FAILED|ERROR|SKIPPED|XFAIL|XPASS)\s+(.+)$",line.strip())
        if m:
            name = m[2].split(" - ",1)[0].strip()
            if name in expected:
                observations.setdefault(name,set()).add(m[1])
    return {g:{"with_explicit_status":len(names & observations.keys()),
               "without_explicit_status":len(names - observations.keys()),
               "by_status":dict(Counter(s for k in names if k in observations for s in observations[k]))}
            for g,names in baseline.items()}


def check_private(grade, task):
    require(type(grade.get("passed")) is bool and isinstance(grade.get("checks"),list), "invalid external grade")
    raw = {}
    for check in grade["checks"]:
        key = check["id"]
        require(key in DIMENSIONS[task] and key not in raw and type(check.get("passed")) is bool, "invalid external check")
        raw[key] = check["passed"]
    values = {key:raw.get(key) for key in DIMENSIONS[task]}
    if len(raw) == len(values):
        require(grade["passed"] == all(raw.values()), "contradictory grader verdict")
    return values


def formal_plan(report):
    require(report["total"]["planned"] == 900 and len(report["trials"]) == 900, "expected the formal 900-cell report")
    rows = [r for r in report["trials"] if r["track"] == "engineering"]
    validate_grid(rows)
    return rows


def validate_grid(rows):
    tasks = {r["task"] for r in rows}
    require(tasks in [set(DIMENSIONS)|{DVC,DASK},set(DIMENSIONS)|{DVC,SLOT}], "unexpected engineering projects")
    keys = {(r["task"],r["model"],r["product"],r["repeat"]) for r in rows}
    require(len(rows)==len(keys)==108 and keys == set(product(tasks,MODELS,PRODUCTS,(1,2,3)))
            and all(r["condition"]=="project" and type(r["repeat"]) is int for r in rows), "invalid engineering coverage")


def baseline_for(plan, task):
    require(plan["stage"] == "formal" and plan["effort"] == "high" and plan["instance"] == task, "wrong public stage")
    control = plan["controls"][0]
    require(control["resolved"] is True, "missing admitted gold control")
    path = Path(control["report"])
    reference = {"path":str(path), "sha256":control["sha256"]}
    doc, info = linked(reference,path)
    require(doc[task]["resolved"] is True, "invalid gold grade")
    keys = {}
    for g in GROUPS:
        values = test_group(doc[task]["tests_status"][g])
        require(values and values[0] and not values[1], "incomplete gold group")
        keys[g] = values[0]
    return keys, info


def inspect_row(row, manifest, baseline):
    task = row["task"]
    result = {k:row.get(k) for k in ("task","trial_id","model","product","repeat","status","raw_status")}
    result.update(on_time_full=None, artifact_full=None, artifact_grade_state="ungraded", patch=None,
                  private_checks=None, public_tests=None, log_statuses=None, evidence={}, evidence_issue=None)
    if task == SLOT:
        return result
    root = Path(row["run"])
    public = task in PUBLIC
    if public:
        require(any(j["trial_id"]==row["trial_id"] and all(j[k]==row[k] for k in ("product","repeat","model"))
                    for j in manifest["jobs"]), "public row not in frozen plan")
        folder = root/row["trial_id"]
    else:
        require(manifest["reasoning_effort"] == "high" and manifest["ledger"]["run_id"] == root.name
                and any(t["suite"]=="engineering-heldout" and t["trial_id"]==row["trial_id"] and t["task"]==task and t["product"]==row["product"]
                    and t["condition"]==row["model"] and t["repeat"]==row["repeat"]
                    for t in manifest["ledger"]["trials"]), "heldout row not in frozen plan")
        folder = root/"trials"/row["trial_id"]
    result["trial_path"] = str(folder)
    if row["status"] in {"timeout","budget_exhausted","product_error"}:
        result["on_time_full"] = False
    art = row["artifacts"]
    if row["status"] == "stale":
        result["evidence_issue"] = row.get("reason") or "formal ledger marked the evidence stale"
        return result
    if not art.get("receipt"):
        return result
    try:
        rec, result["evidence"]["receipt"] = linked(art["receipt"],folder/"receipt.json")
        require((rec["task"],rec["product"],rec["model"]) == (task,row["product"],row["model"]), "receipt identity mismatch")
        if rec["status"] in {"preparing","running"}:
            return result
        if public:
            require(rec["wiretap_tag"]==row["trial_id"] and rec["requested_effort"]=="high", "wrong public capture")
            disposition=row.get("grade_disposition")
            review=None
            if art.get("matrix_final"):
                _,result["evidence"]["matrix_final"]=linked(art["matrix_final"],root/"report.json")
            if disposition:
                result.update(original_grader_error_type=row.get("grader_error_type"),grade_disposition=disposition,
                              original_grader_classification=row.get("original_grader_classification"))
            if row.get("grading_review_issue"):
                result["evidence_issue"]=row["grading_review_issue"]
            if art.get("grading_review_registration"):
                from evo_grade_review import read_review
                job=next(j for j in manifest["jobs"] if j["trial_id"]==row["trial_id"])
                review=read_review(root,manifest,job,rec)
                require(review and review["disposition"]==disposition and all(
                    art.get(k)==v for k,v in review["refs"].items()),"grading review changed since formal snapshot")
                result["evidence"].update(review["refs"])
            patch = folder/"candidate.patch"
            if art.get("patch") or patch.is_file():
                _, info = evidence(patch,art.get("patch") or art.get("unscored_patch"))
                result["patch"] = {**info,"nonempty":info["bytes"]>0,"bound_by_scored_receipt":"patch" in art}
            if review and review["scored"] is not None:
                scored=review["scored"]
                grade_root=root/"grading-reviews"/row["trial_id"]/"attempt-001"/"official"
            elif art.get("scored") and art.get("official_grade"):
                scored, result["evidence"]["scored"] = linked(art["scored"],folder/"scored.json")
                grade_root=root/("grade-"+row["trial_id"])
            else:
                return result
            target = Path(art["official_grade"]["path"])
            require(target.resolve().is_relative_to(grade_root.resolve()), "cross-trial grade")
            docs, info = linked(art["official_grade"],target)
            result["evidence"]["grade"] = info
            raw = docs[task]
            full = raw.get("resolved")
            require(type(full) is bool and scored["trial_id"]==row["trial_id"] and scored["status"]==rec["status"]
                    and scored["resolved"] is full and scored["grade"]["sha256"]==info["sha256"]
                    and result["patch"] and scored["patch_sha256"]==result["patch"]["sha256"], "official grade identity mismatch")
            result["public_tests"] = official_dimensions(raw,baseline)
            require(scored["on_time_pass"] is (rec["status"]=="submitted" and full), "wrong scored delivery status")
            log_path = target.with_name("test_output.txt")
            if log_path.is_file():
                data, result["evidence"]["test_log"] = evidence(log_path)
                result["log_statuses"] = explicit_log_statuses(data,baseline)
        else:
            require(rec["trial_id"]==row["trial_id"] and rec["repeat"]==row["repeat"] and rec["requested_effort"]=="high",
                    "wrong heldout trial")
            grade_ref = art.get("grade")
            target = folder/"external_grade.json"
            if not grade_ref and rec.get("evidence") != str(target):
                return result
            raw, info = linked(grade_ref,target)
            result["evidence"]["grade"] = {**info,"ledger_pinned": grade_ref is not None}
            checks = check_private(raw,task)
            full = raw["passed"]
            require(type(rec["reward"]) is int and rec["reward"]==int(full), "grade and receipt disagree")
            result["private_checks"] = checks
            result["wire_profile_verified"] = rec.get("wire_requests_match") is True
        reported_full = full
        if full and (any(v is None for v in (result["private_checks"] or {}).values())
                     or any(not g["fully_reported"] for g in (result["public_tests"] or {}).values())):
            full = None
        result["reported_artifact_full"] = reported_full
        result["artifact_full"] = full
        result["artifact_grade_state"] = "graded"
        if row["status"] in {"passed","failed"}:
            require(rec["status"]==("submitted" if public else "completed") and (row["status"]=="passed")==reported_full,
                    "formal completion and grade disagree")
            result["on_time_full"] = full
    except (OSError, KeyError, TypeError, ValueError) as exc:
        result.update(evidence_issue=str(exc),artifact_grade_state="unverified",artifact_full=None,public_tests=None,
                      private_checks=None,log_statuses=None)
    return result


def summarize(rows):
    return {"planned":len(rows),"statuses":dict(Counter(r["status"] for r in rows)),
            "on_time_full":sum(r["on_time_full"] is True for r in rows),
            "on_time_decided":sum(r["on_time_full"] is not None for r in rows),
            "graded_artifacts":sum(r["artifact_grade_state"]=="graded" for r in rows),
            "full_artifacts":sum(r["artifact_full"] is True for r in rows),
            "timeouts":sum(r["status"]=="timeout" for r in rows),
            "timeouts_with_nonempty_patch":sum(r["status"]=="timeout" and bool((r["patch"] or {}).get("nonempty")) for r in rows),
            "graded_after_timeout":sum(r["status"]=="timeout" and r["artifact_full"] is not None for r in rows),
            "evidence_issues":sum(bool(r["evidence_issue"]) for r in rows)}


def retained_dask(row, plan, plan_ref, baseline, pins):
    """Inspect the two interrupted actors' separately frozen workspaces and official verifier inputs."""
    root=Path(row["run"])
    tid=row["trial_id"]
    actor=root/tid
    data=root.parent.parent
    incident=data/"jobs/wiretap-continuity-dec01-1957"
    folder=incident/"frozen-actors"/tid
    spec_path=data/"datasets/engineering-public-reserve-b/verifier"/DASK/"task.json"
    out={k:row[k] for k in ("task","product","model","repeat","trial_id","status")}
    out.update(patch=None,grade_state="unverified",public_tests=None,resolved=None,timed_submission_proven=False,
               primary_artifact_eligible=False,verifier_wrapper_exit=None,official_report_count=None,
               sampled_unix=None,late_freeze_seconds=None,evidence={},evidence_issue=None)
    refs=out["evidence"]

    def read_file(name,path,expected=None):
        require(path==path.resolve() and path.is_file(),"missing or redirected "+name)
        raw,refs[name]=evidence(path,expected)
        return raw

    try:
        job={k:row[k] for k in ("trial_id","repeat","product","model")}
        require(root.name=="evo-dask-high-formal-dec01-a" and row["task"]==DASK and plan["instance"]==DASK
                and row["model"]=="workbuddy/glm-5.3-flash" and row["repeat"]==2 and row["product"] in RETAINED_DASK
                and tid==f"{root.name}__glm-5.3-flash__{row['product']}__r2"
                and [j for j in plan["jobs"] if j["trial_id"]==tid]==[job],"wrong retained actor identity")
        registered=json.loads(read_file("admission",data/"jobs/dask-native-continuation-dec01/admission.json"))
        entered,untouched=set(registered["prior_entered"]),set(registered["untouched"])
        require(refs["admission"]["sha256"]==RETAINED_ADMISSION_SHA and registered["original_run"]==str(root)
                and registered["plan_sha256"]==plan_ref["sha256"]
                and len(entered)==11 and len(untouched)==7 and not entered & untouched
                and entered | untouched=={j["trial_id"] for j in plan["jobs"]} and tid in entered,
                "interrupted actor is not bound by the original continuation registration")
        capture=json.loads(read_file("capture",folder/"capture.json"))
        require(refs["capture"]["sha256"]==pins[0] and capture["trial"]==tid
                and capture["original_receipt"]==str(actor/"receipt.json") and capture["workspace"]==str(actor/"actor/workspace")
                and Path(capture["seed"]).parent==actor and capture["native_image"]==plan["image"]
                and capture["exporter_sha256"]==plan["files"]["run_candidate.py"],"retained capture identity mismatch")
        receipt=json.loads(read_file("original_receipt",actor/"receipt.json",row["artifacts"]["receipt"]))
        require(capture["original_receipt_sha256"]==refs["original_receipt"]["sha256"]
                and (receipt["task"],receipt["product"],receipt["model"],receipt["wiretap_tag"])==(DASK,row["product"],row["model"],tid)
                and receipt["status"]=="running" and receipt["requested_effort"]==plan["effort"]=="high"
                and receipt["image"]==plan["image"] and receipt["prompt_sha256"]==plan["prompt_sha256"]
                and receipt["timeout"]==plan["timeout_seconds"],"retained capture differs from original actor receipt")
        raw=read_file("patch",folder/"retained-workspace.patch")
        require(capture["patch_sha256"]==refs["patch"]["sha256"] and capture["patch_bytes"]==len(raw),
                "retained patch digest or size differs")
        out.update(patch=refs["patch"],sampled_unix=capture["sampled_unix"])
        deadline=incident/"dask-glm-claude-r2-deadline.json"
        if row["product"]=="claude-code" and deadline.exists():
            timing=json.loads(read_file("freeze_timing",deadline))
            late=timing["paused_unix"]-timing["deadline_upper_unix"]
            require(timing["trial"]==tid and timing["image"]==plan["image"] and timing["actor_receipt_path"]==str(actor/"receipt.json")
                    and timing["running_receipt_sha256"]==capture["original_receipt_sha256"] and timing["time_limit_seconds"]==receipt["timeout"]
                    and capture["sampled_unix"]>=timing["paused_unix"] and late>=0
                    and abs(late-timing["late_freeze_seconds"])<0.000001,"deadline belongs to another actor or time")
            out["late_freeze_seconds"]=late
        grade=json.loads(read_file("retained_grade",folder/"retained-grade.json"))
        require(refs["retained_grade"]["sha256"]==pins[1] and grade["trial"]==tid and grade["scope"]=="retained artifact only"
                and grade["timed_submission_proven"] is False and grade["capture_sha256"]==pins[0]
                and grade["patch_sha256"]==capture["patch_sha256"] and type(grade["official_exit"]) is int
                and datetime.fromisoformat(grade["finished_at"]).timestamp()>=capture["sampled_unix"],
                "retained grade result belongs to a different capture")
        spec=json.loads(read_file("test_package",spec_path))
        require(refs["test_package"]["sha256"]==plan["verifier_sha256"] and spec["instance_id"]==DASK,
                "retained verifier test package differs from the original")
        read_file("verifier_script",engineering_overlap.SCRIPTS/"verify.py")
        require(refs["verifier_script"]["sha256"]==plan["files"]["verify.py"],"retained verifier implementation differs")
        files=grading_paths(folder/"official",DASK)
        for key in ("preds","task","merged_patch","run_log","upstream_log"):
            read_file(key,files[key])
        unchanged_inputs(files,spec,raw.decode(),True)
        wrapper=read_file("wrapper_log",folder/"official-wrapper.log")
        reports=list((folder/"official/logs").rglob("report.json"))
        out.update(verifier_wrapper_exit=grade["official_exit"],official_report_count=len(reports))
        declared=grade["official"]
        if grade["official_exit"]!=0:
            require(declared is None and not reports and b"0 report(s)" in wrapper,
                    "failed retained verifier conflicts with actual official outputs")
            out["grade_state"]="patch_apply_failed" if failed_as(files,"patch_apply_failed") else "verifier_error"
        else:
            require(isinstance(declared,dict) and reports==[files["report"]],"missing unique retained official parse")
            detail=json.loads(read_file("official_grade",files["report"]))[DASK]
            gold_script=Path(plan["controls"][0]["report"]).with_name("eval.sh")
            require(read_file("retained_eval_script",files["script"])==read_file("gold_eval_script",gold_script),
                    "retained official test command differs from gold")
            dims=official_dimensions(detail,baseline)
            require(declared["report"]==str(files["report"]) and declared["sha256"]==refs["official_grade"]["sha256"]
                    and type(detail["resolved"]) is bool and declared["resolved"] is detail["resolved"] and
                    all(v["fully_reported"] for v in dims.values()) and declared["tests"]=={
                        g:{"success":v["credited"],"failure":v["not_credited"]} for g,v in dims.items()},
                    "retained official test labels or scores disagree")
            out.update(grade_state="independently_graded",public_tests=dims,resolved=detail["resolved"])
    except (OSError,ValueError,TypeError,KeyError) as exc:
        out["evidence_issue"]=str(exc)
    return out


def private_dimensions(rows):
    # formal_plan validates one original seat per project, model, product and repeat.
    checks = {(r["task"], r["model"], r["product"], r["repeat"]): r["private_checks"] or {}
              for r in rows if r["task"] in DIMENSIONS}
    result = {}
    for task, dimensions in DIMENSIONS.items():
        result[task] = {}
        for dimension in dimensions:
            outcomes = {}
            counts = Counter()
            for model in MODELS:
                outcomes[model] = {}
                for cli in PRODUCTS:
                    rounds = [checks[task, model, cli, repeat].get(dimension) for repeat in (1, 2, 3)]
                    outcomes[model][cli] = rounds
                    counts.update(rounds)
            result[task][dimension] = dict(passed=counts[True], failed=counts[False], unknown=counts[None],
                                           outcomes_by_model_product=outcomes)
    return result


def build(report):
    rows = formal_plan(report)
    return build_rows(rows, report["plans"], report["read_finished_utc"])


def build_rows(rows, plan_hashes, snapshot_utc):
    plans, refs, baselines, control_refs = {}, {}, {}, {}
    output = []
    retained=[]
    for row in rows:
        task = row["task"]
        if task == SLOT:
            output.append(inspect_row(row,None,None))
            continue
        path = Path(row["manifest"])
        if path not in plans:
            require(str(path) in plan_hashes, "ledger missing manifest fingerprint")
            plans[path], refs[str(path)] = linked(dict(path=str(path),sha256=plan_hashes[str(path)]),path)
            if task in PUBLIC:
                baselines[task], control_refs[task] = baseline_for(plans[path],task)
        output.append(inspect_row(row,plans[path],baselines.get(task)))
        if task==DASK and row["model"]=="workbuddy/glm-5.3-flash" and row["repeat"]==2 and row["product"] in RETAINED_DASK:
            retained.append(retained_dask(row,plans[path],refs[str(path)],baselines[task],RETAINED_DASK[row["product"]]))
    groups = [{"task":t,"model":m,"product":p,**summarize([r for r in output if (r["task"],r["model"],r["product"])==(t,m,p)])}
              for t,m,p in product(sorted({r["task"] for r in output}), MODELS, PRODUCTS)]
    return dict(schema=1, snapshot_utc=snapshot_utc, total=summarize(output), manifests=refs,
                public_gold=control_refs, expected_tests={t:{g:len(names) for g,names in groups.items()}
                for t,groups in baselines.items()}, groups=groups, private_dimensions=private_dimensions(output), trials=output,
                retained_after_interruption=retained,public_test_overlap=engineering_overlap.build(output, plans, refs))


def grade_fraction(tests, group):
    if not tests:
        return "未评"
    v = tests[group]
    if v["credited"] is None:
        return f"未报告 / {v['expected']}"
    coverage = f"，{v['unreported']} 项未报告" if v["unreported"] else ""
    return f"{v['credited']}/{v['expected']}{coverage}"


def markdown(result):
    total = result["total"]
    lines = ["# 大型工程正式交付与独立验收", "",
             f"账本快照为 {result['snapshot_utc']}。六个工程共 108 个席位，每题按两种网关模型、三款产品、三轮重复计 18 格。"
             f"已有 {total['on_time_decided']} 格可判按时交付，其中 {total['on_time_full']} 格按时完整通过。"
             f"取得独立工件验收的有 {total['graded_artifacts']} 格，其中 {total['full_artifacts']} 格工件完整通过。", "",
             "按时完整通过要求产品正常结束、交付归属于该正式配置，且独立验收全部通过。超时工件仍可独立评分。"
             "配置未核实的工件结果只记在工件栏。缺少试次、最终验收或分项证据的席位保留为未知。", "",
             "| 工程 | 模型 | 产品 | 按时完整/已判/计划 | 工件完整/已评 | 超时 | 超时且有非空补丁 |",
             "|---|---|---|---:|---:|---:|---:|"]
    for group in result["groups"]:
        project = PUBLIC.get(group["task"],group["task"])
        lines.append(f"| {project} | {group['model'].split('/')[-1]} | {group['product']} | "
                     f"{group['on_time_full']}/{group['on_time_decided']}/{group['planned']} | "
                     f"{group['full_artifacts']}/{group['graded_artifacts']} | {group['timeouts']} | "
                     f"{group['timeouts_with_nonempty_patch'] if group['task'] in PUBLIC else '不适用'} |")
    lines += ["","## 私有工程的验收维度","",
              "每个场景组按原始外部 grader 的布尔结果计一次。不同项目的场景粒度各异。每个项目有 18 个计划工件。","",
              "| 工程 | 可复核场景 | 通过 | 未通过 | 未知 |","|---|---|---:|---:|---:|"]
    for t,dims in result["private_dimensions"].items():
        for k,s in dims.items():
            lines.append(f"| {t} | {DIMENSIONS[t][k]}（{k}） | {s['passed']} | {s['failed']} | {s['unknown']} |")
    lines += ["", "### 同一功能在三次运行中的验收表现", "",
              "每格依次为通过轮数 / 有该项外评的轮数 / 计划轮数。没有分项结果的轮次只计入计划分母。"
              "这些行为在每次运行的最终工件上验收，同一工件的场景可能一起通过或失败。"
              "三轮对应同一道工程题。机器表按第 1、2、3 轮保留原始布尔值，缺测用 null 表示。"
              "[逐席结果和外部评分回执](#私有工程逐次工件)", ""]
    configs = list(product(MODELS, PRODUCTS))
    model_names = {"workbuddy/deepseek-v4.1-flash": "DeepSeek", "workbuddy/glm-5.3-flash": "GLM"}
    cli_names = {"kiana": "Kiana", "codex": "Codex CLI", "claude-code": "Claude Code"}
    headings = [f"{model_names[model]} · {cli_names[cli]}" for model, cli in configs]
    lines += ["| 工程 | 验收行为 | " + " | ".join(headings) + " |", "|---|---|" + "---:|" * len(configs)]
    for task, dimensions in result["private_dimensions"].items():
        for dimension, values in dimensions.items():
            cells = []
            for model, cli in configs:
                rounds = values["outcomes_by_model_product"][model][cli]
                cells.append(f"{rounds.count(True)}/{len(rounds) - rounds.count(None)}/{len(rounds)}")
            lines.append(f"| {task} | {DIMENSIONS[task][dimension]} | " + " | ".join(cells) + " |")
    lines += ["","## 公开工程的目标与回归","",
              "目标列为官方 FAIL_TO_PASS，回归列为 PASS_TO_PASS。分母取自准入时已冻结的参考解报告，"
              "分子为本次补丁获官方计分的测试数。官方工具会把部分缺失测试列入未通过，"
              "因此另列能以官方用例名精确匹配到 pytest 状态的数量。这是可见下限，参数化名称被解析器截断时也可能无法匹配。"
              "缺少日志或分项报告时保留未知。",""]
    for t,groups in result["expected_tests"].items():
        ref=result["public_gold"][t]
        graded=sum(row["task"]==t and bool(row["public_tests"]) for row in result["trials"])
        lines.append(f"- {PUBLIC[t]} 的参考解覆盖 {groups['FAIL_TO_PASS']} 项目标与 {groups['PASS_TO_PASS']} 项回归。"
                     f"当前 {graded}/18 个候选工件有官方分项报告。[参考解原始报告]({ref['path']})")
    lines += ["",
              "| 工程 | 模型 / 产品 / 轮次 | 账本状态 | 目标获分/预期 | 回归获分/预期 | 日志有显式状态（目标，回归） | 工件 | 官方报告 |",
              "|---|---|---|---:|---:|---|---|---|"]
    for row in result["trials"]:
        if row["task"] not in PUBLIC or not (row["public_tests"] or row["patch"] or row["status"]=="timeout"):
            continue
        ref=row["evidence"].get("grade")
        grade=f"[{ref['sha256'][:12]}]({ref['path']})" if ref else "未评"
        if row.get("grade_disposition")=="same_patch_official_scored":
            grade="原补丁复核 "+grade
        patch=row["patch"]
        patch_text=f"[{patch['bytes']} 字节]({patch['path']})" if patch else "未核实"
        seen = row["log_statuses"]
        log_counts = "未知" if seen is None else "，".join(str(seen[g]["with_explicit_status"]) for g in GROUPS)
        lines.append(f"| {PUBLIC[row['task']]} | {row['model'].split('/')[-1]} / {row['product']} / {row['repeat']} | "
                     f"{row['status']} | {grade_fraction(row['public_tests'],'FAIL_TO_PASS')} | "
                     f"{grade_fraction(row['public_tests'],'PASS_TO_PASS')} | {log_counts} | {patch_text} | {grade} |")
    reviewed=[r for r in result["trials"] if r.get("original_grader_error_type") or r.get("original_grader_classification")]
    if reviewed:
        lines+=["","### 原评分异常与同补丁复核","",
                "| 工程 | 模型 / 产品 / 轮次 | 原交付状态 | 原评分异常 | 独立复核 |",
                "|---|---|---|---|---|"]
        labels={"same_patch_official_scored":"同一原补丁获官方分数","same_patch_conflict_reproduced":"同一原补丁合并冲突复现，分数未知",
                "same_patch_setup_tls_reproduced":"同一补丁复核时评分环境下载再次 TLS 中断，分数未知",
                "same_patch_replay_patch_conflict":"复核到达补丁应用步骤后冲突，分数未知",
                "same_patch_review_inconclusive":"复核未取得官方分数","official_score_unavailable":"待取得独立官方分数"}
        for r in reviewed:
            refs=r["evidence"]
            src=refs.get("matrix_final") or refs.get("review_original_log")
            flag=labels.get(r.get("grade_disposition"),"证据待核验")
            link=refs.get("grading_review_result") or refs.get("grading_review_registration")
            if link:
                flag+=f" [复核记录]({link['path']})"
            code=r.get("original_grader_classification")
            reason={"environment_setup_tls_eof":"官方评分器下载冻结环境 YAML 时发生 TLS EOF",
                    "registry_500":"拉取官方评分镜像时 HTTP 500","patch_apply_failed":"官方测试与候选合并补丁无法应用"}.get(code) or r["original_grader_error_type"]
            origin=f"[原评分证据]({src['path']})" if src else "待复核"
            lines.append(f"| {PUBLIC[r['task']]} | {r['model'].split('/')[-1]} / {r['product']} / {r['repeat']} | "
                         f"{r.get('raw_status') or '未知'} | {reason} {origin} | {flag} |")
    retained=result.get("retained_after_interruption",[])
    if retained:
        lines+=["","## Dask 中断后保留的工作区","",
                "两份 GLM 第 2 轮工作区由宿主中断后另行导出。截止时的确切内容未知，独立复核仅描述导出文件。"
                "正式 108 格的交付判定、工件已评分数和测试重合度继续沿用原试次。","",
                "| 原试次 | 冻结时点 | 补丁字节 | SHA-256 | 独立官方复核 | 目标 / 回归 |",
                "|---|---|---:|---|---|---|"]
        for r in retained:
            p=r["patch"] or {}
            late=r["late_freeze_seconds"]
            timing="截止上界之后 %.2f 秒暂停"%late if late is not None else "截止时工作区版本未证"
            state={"patch_apply_failed":"官方测试与保留补丁的合并文件未能应用，未生成测试成绩",
                   "verifier_error":"官方验收出错，未生成测试成绩",
                   "independently_graded":"已有官方解析成绩","unverified":"证据待核验"}[r["grade_state"]]
            refs=r["evidence"]
            links=" · ".join(f"[{label}]({refs[k]['path']})" for k,label in
                           (("capture","留存"),("run_log","官方日志"),("retained_grade","独立回执")) if k in refs)
            target=(grade_fraction(r["public_tests"],"FAIL_TO_PASS")+" / "+grade_fraction(r["public_tests"],"PASS_TO_PASS")
                    if r["public_tests"] else "未知 / 未知")
            patch=f"[`{p['sha256']}`]({p['path']})" if p else "未核实"
            actorlink=refs.get("original_receipt")
            who=f"Dask · GLM · {r['product']} · r2"
            if actorlink:
                who=f"[{who}]({actorlink['path']})"
            lines.append(f"| {who} | {timing} | {p.get('bytes','—')} | {patch} | {state} {links} | {target} |")
    lines += engineering_overlap.markdown(result["public_test_overlap"])
    lines += ["","## 私有工程逐次工件","",
              "| 工程 | 模型 / 产品 / 轮次 | 正式状态 | 场景通过/已验/预期 | 未通过场景 | 独立报告 |",
              "|---|---|---|---:|---|---|"]
    for row in result["trials"]:
        if not row["private_checks"]:
            continue
        checks=row["private_checks"]
        ref=row["evidence"]["grade"]
        failed="、".join(DIMENSIONS[row["task"]][k] for k,v in checks.items() if v is False) or "无已知失败"
        lines.append(f"| {row['task']} | {row['model'].split('/')[-1]} / {row['product']} / {row['repeat']} | {row['status']} | "
                     f"{sum(v is True for v in checks.values())}/{sum(v is not None for v in checks.values())}/{len(checks)} | "
                     f"{failed} | [{ref['sha256'][:12]}]({ref['path']}) |")
    return "\n".join(lines)+"\n"


def main():
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--report",type=Path,default=Path("/data/kiana-evals/reports/formal-900-live.json"))
    parser.add_argument("--json",type=Path,required=True)
    parser.add_argument("--markdown",type=Path,required=True)
    args=parser.parse_args()
    payload=args.report.read_bytes()
    source=json.loads(payload)
    paths=[p.resolve() for p in (args.report,args.json,args.markdown)]
    require(len(set(paths))==3 and not any(p.is_relative_to(Path(r["run"]).resolve()) for r in source["trials"]
            if r.get("run") for p in paths[1:]), "output overlaps source")
    result=build(source)
    result["ledger"]={"path":str(paths[0]),"sha256":digest(payload)}
    write(args.json,json.dumps(result,ensure_ascii=False,allow_nan=False,indent=2)+"\n")
    write(args.markdown,markdown(result))
    print(json.dumps(result["total"],ensure_ascii=False))


if __name__=="__main__":
    main()
