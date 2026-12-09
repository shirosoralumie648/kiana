"""Compare exact SWE-EVO test credits within each original project/model/repeat block."""
import hashlib
import itertools
import json
from pathlib import Path
from statistics import median

from formal_report import DASK, DVC, MODELS, PRODUCTS

GROUPS = ("FAIL_TO_PASS", "PASS_TO_PASS")
PROJECTS = {DVC: "DVC", DASK: "Dask"}
SCRIPTS = Path(__file__).resolve().parents[1] / "suites/engineering/swe-evo"


def read(path):
    return json.loads(path.read_bytes())


def sha(data):
    return hashlib.sha256(data).hexdigest()


def require(test, reason):
    if not test:
        raise ValueError(reason)


def reference(path):
    return {"path": str(path), "sha256": sha(path.read_bytes())}


def outcomes(doc, labels):
    tests = doc["tests_status"]
    result = {}
    for g, expected in labels.items():
        group = tests.get(g)
        if not isinstance(group, dict) or not isinstance(group.get("success"), list) or not isinstance(group.get("failure"), list):
            result[g] = None
            continue
        yes, no = group["success"], group["failure"]
        require(all(isinstance(x, str) for x in yes + no) and len(yes + no) == len(set(yes + no)), "duplicate or invalid official label")
        require(set(yes + no) <= expected, "unexpected official label")
        result[g] = set(yes) if set(yes + no) == expected else None
    return result


def bind_grader(root, instance, grade, spec, prediction, expected_script=None):
    parts = grade.relative_to(root).parts
    require(len(parts) == 6 and parts[:2] == ("logs", "run_evaluation") and parts[2] == parts[3] and
            parts[-2:] == (instance, "report.json") and grade.resolve().is_relative_to(root.resolve()),
            "external grader belongs to another run")
    scaffold = parts[2]
    inp = root / scaffold / "preds.json"
    require(read(inp) == {instance: {"model_patch": prediction}}, "verifier prediction differs from submission")
    frozen_task = root / "output_final" / (instance + ".json")
    require(read(frozen_task) == spec, "verifier input differs from registered task")
    applied = grade.with_name("patch.diff")
    require(applied.read_bytes() == (spec["test_patch"] + prediction).encode(), "test and candidate patch bytes differ")
    script = reference(grade.with_name("eval.sh"))
    if expected_script:
        require(script["sha256"] == expected_script, "different official test command")
    return {"official_grade": reference(grade), "prediction": reference(inp), "combined_patch": reference(applied),
            "verifier_input": reference(frozen_task), "test_script": script}


def project_files(plan_path, plan, pinned):
    task = plan["instance"]
    require(reference(plan_path)["sha256"] == pinned and plan["stage"] == "formal" and plan["effort"] == "high"
            and plan["timeout_seconds"] == 5400, "primary plan identity differs")
    jobs = plan["jobs"]
    require(len(jobs) == 18 and len({j["trial_id"] for j in jobs}) == 18 and
            {(j["product"], j["model"], j["repeat"]) for j in jobs} == set(itertools.product(PRODUCTS, MODELS, (1, 2, 3))),
            "public plan is not a full matched matrix")
    dataset = plan_path.parents[2] / "datasets/engineering-public-reserve-b"
    manifest = read(dataset / "manifest.json")
    declared = [row for row in manifest["tasks"] if row["id"] == task]
    require(manifest["revision"] == plan["revision"] and len(declared) == 1 and
            all(declared[0][k] == plan[k] for k in ("public_sha256", "verifier_sha256")), "different upstream freeze")
    inputs = {k: reference(p) for k,p in {"task":dataset/"verifier"/task/"task.json", "actor":dataset/"actor"/task/"task.json",
              "source":dataset/"actor"/task/"base.tar", "verifier_script":SCRIPTS/"verify.py"}.items()}
    for name, expected in (("task", plan["verifier_sha256"]), ("actor", plan["public_sha256"]),
                           ("source", plan["source_sha256"]), ("verifier_script",plan["files"]["verify.py"])):
        require(inputs[name]["sha256"] == expected, "frozen input mismatch: " + name)
    spec = read(Path(inputs["task"]["path"]))
    labels = {g: set(spec[g]) for g in GROUPS}
    require(spec["instance_id"] == task and not labels[GROUPS[0]] & labels[GROUPS[1]] and
            all(labels[g] and len(labels[g]) == len(spec[g]) for g in GROUPS), "invalid verifier test labels")
    controls, control_refs, prior_script = [], {}, None
    for i, name in enumerate(("gold", "noop")):
        c = plan["controls"][i]
        grade = Path(c["report"])
        base = grade.parents[5]
        require(base.parent.resolve() == plan_path.parent.parent.resolve() and base.name == f"swe-evo-{PROJECTS[task].lower()}-{name}-control-a",
                "control path differs from registered cohort")
        refs = bind_grader(base, task, grade, spec, spec["patch"] if i == 0 else "", prior_script)
        prior_script = refs["test_script"]["sha256"]
        detail = read(grade)[task]
        got = outcomes(detail, labels)
        counts = {g:{k:len(v) for k,v in detail["tests_status"][g].items()} for g in GROUPS}
        require(c["sha256"] == refs["official_grade"]["sha256"] and c["tests"] == counts and c["resolved"] is (i == 0)
                and detail["resolved"] is (i == 0) and all(v is not None for v in got.values()), "control labels or verdict differ")
        require(i != 0 or got == labels, "gold omitted registered labels")
        controls.append(got)
        control_refs[name] = refs
    return spec, labels, controls[1], {"plan": reference(plan_path), "inputs": inputs, **control_refs}


def reductions(yes, base, target):
    return {"credited": len(yes), "retained_from_noop": len(yes & base), "new_from_noop": len(yes - base),
            "lost_from_noop": len(base - yes), "not_credited": len(target - yes)}


def block_scores(members, groups, labels):
    compared = {}
    for g in GROUPS:
        if any(groups.get(p, {}).get(g) is None for p in PRODUCTS):
            compared[g] = None
            continue
        partitions = {}
        for label in sorted(labels[g]):
            mask = "".join("1" if label in groups[p][g] else "0" for p in PRODUCTS)
            partitions.setdefault(mask, []).append(label)
        compared[g] = {key: {"count": len(names), "label_set_sha256":sha(json.dumps(names,ensure_ascii=False,separators=(",",":")).encode()),
                             "representative_labels":names[:2],
                             **({"differing_labels": names} if key not in ("000","111") else {})}
                       for key,names in sorted(partitions.items())}
    return {"members": members, "products_in_mask_order": list(PRODUCTS), "by_group": compared}


def medians(cells, model, product):
    three = sorted((r for r in cells if r["model"] == model and r["product"] == product), key=lambda r: r["repeat"])
    ready = [r for r in three if r["groups"] and all(r["groups"].get(g) is not None for g in GROUPS)]
    result = {"model": model, "product": product, "complete_groups": len(ready),
              "target_new": None, "regression_retained": None, "patch_bytes": None}
    if [r["repeat"] for r in ready] == [1, 2, 3]:
        result.update(target_new=median(r["groups"][GROUPS[0]]["new_from_noop"] for r in ready),
                      regression_retained=median(r["groups"][GROUPS[1]]["retained_from_noop"] for r in ready),
                      patch_bytes=median(r["patch_bytes"] for r in ready))
    return result


def candidate_score(root, plan, row, actor):
    tag = row["trial_id"]
    if row.get("grade_disposition") == "same_patch_official_scored":
        # The official replay binds its own invocation and keeps the primary failure.
        from evo_grade_review import read_review
        job = next(j for j in plan["jobs"] if j["trial_id"] == tag)
        review = read_review(root, plan, job, actor)
        require(review and review["disposition"] == "same_patch_official_scored", "original patch regrade is unbound")
        evidence = review["refs"]["grading_review_result"]
        expected = row["evidence"]["grading_review_result"]
        require(evidence == {k: expected[k] for k in ("path","sha256")}, "regrade receipt changed")
        return review["scored"], root/"grading-reviews"/tag/"attempt-001/official", {"grading_review_result":evidence}
    path = root/tag/"scored.json"
    require(reference(path) == {k:row["evidence"]["scored"][k] for k in ("path","sha256")}, "scored receipt changed")
    return read(path), root/("grade-"+tag), {}


def build(rows, plans, manifest_refs):
    out = {"planned":36, "projects":{}}
    for task,title in PROJECTS.items():
        members = [r for r in rows if r["task"] == task]
        if not members:
            out["projects"][task] = {"label":title, "planned":18, "issue":"slot_not_bound", "verified":0}
            continue
        plan_path, plan = next((p,v) for p,v in plans.items() if v.get("instance") == task and v.get("stage") == "formal")
        project = {"label":title, "planned":18, "verified":0, "plan":manifest_refs[str(plan_path)]}
        out["projects"][task] = project
        try:
            spec, labels, noop, refs = project_files(plan_path, plan, project["plan"]["sha256"])
        except (OSError, KeyError, ValueError, TypeError, IndexError) as exc:
            project["issue"] = str(exc)
            continue
        project.update(evidence=refs, sizes={g:len(labels[g]) for g in GROUPS}, noop={g:len(noop[g]) for g in GROUPS},
                       cells=[], matched=[], medians=[])
        cache = {}
        for r in members:
            who = {k:r[k] for k in ("trial_id","model","product","repeat","status")}
            who.update(groups=None, patch_bytes=(r["patch"] or {}).get("bytes"), evidence=None,
                       artifact_grade_state=r["artifact_grade_state"])
            project["cells"].append(who)
            if r["artifact_grade_state"] != "graded":
                continue
            try:
                folder = Path(r["trial_path"])
                actor_path = folder/"receipt.json"
                require(reference(actor_path) == {k:r["evidence"]["receipt"][k] for k in ("path","sha256")},
                        "actor receipt changed")
                actor = read(actor_path)
                require(actor["image"] == plan["image"] and actor["profile_sha256"] == plan["files"]["gateway_models.json"]
                        and actor["prompt_sha256"] == plan["prompt_sha256"] and actor["timeout"] == plan["timeout_seconds"]
                        and actor["base_commit"] == spec["base_commit"], "actor does not match registered input")
                grade = Path(r["evidence"]["grade"]["path"])
                scored, score_root, review_evidence = candidate_score(plan_path.parent,plan,r,actor)
                require(all(scored[k] == r[k] for k in ("product","model","repeat","trial_id")) and
                        Path(scored["grade"]["report"]).resolve() == grade.resolve(), "scored report identity differs")
                patch = (folder/"candidate.patch").read_bytes()
                require(sha(patch) == scored["patch_sha256"] == r["patch"]["sha256"], "patch changed")
                grade_refs = bind_grader(score_root, task, grade, spec,
                                         patch.decode(), refs["gold"]["test_script"]["sha256"])
                grade_refs.update(review_evidence)
                require(grade_refs["official_grade"]["sha256"] == r["evidence"]["grade"]["sha256"],"grade changed")
                doc = read(grade)[task]
                require({g:{k:len(v) for k,v in vals.items()} for g,vals in doc["tests_status"].items() if g in GROUPS}
                        == scored["grade"]["tests"], "scored subgroup counts differ")
                ys = outcomes(doc, labels)
                cache[(r["model"],r["repeat"],r["product"])] = ys
                who.update(groups={g: reductions(ys[g],noop[g],labels[g]) if ys[g] is not None else None for g in GROUPS},
                           evidence=grade_refs,patch_bytes=len(patch))
                if all(v is not None for v in ys.values()):
                    project["verified"] += 1
            except (OSError, ValueError, KeyError, IndexError, TypeError) as exc:
                who["issue"] = str(exc)
        for m in MODELS:
            for repeat in (1,2,3):
                group = {r["product"]: r for r in project["cells"] if r["model"] == m and r["repeat"] == repeat}
                who = {p:{k:group[p][k] for k in ("trial_id","status","patch_bytes","groups")} for p in PRODUCTS}
                block = block_scores(who,{p:cache.get((m,repeat,p),{}) for p in PRODUCTS},labels)
                block.update(model=m,repeat=repeat)
                project["matched"].append(block)
            project["medians"].extend(medians(project["cells"], m, p) for p in PRODUCTS)
    return out


def markdown(out):
    lines = ["", "## 公开工程同模型、同轮的逐项对照", "",
             "每轮按 Kiana、Codex CLI、Claude Code 的顺序比较同一组官方测试名称。目标新增数取候选获分而空补丁未获分的测试，"
             "回归保住数取候选和空补丁均获分的测试。通过官方报告、提交给 verifier 的补丁和实际测试脚本三项复核后才纳入。"
             "“共同未获分”也可能包含官方评测未采集到状态的测试。"]
    show = lambda x: "—" if x is None else str(x)
    for task, project in out["projects"].items():
        title = project["label"]
        lines.extend(["",f"### {title}",""])
        if "issue" in project:
            lines.append("18 个登记席位保留，暂缺可复核的对照集合。")
            continue
        refs = project["evidence"]
        links = f"[登记计划]({refs['plan']['path']}) · [验证器题目]({refs['inputs']['task']['path']}) · [金补丁]({refs['gold']['official_grade']['path']}) · [空补丁]({refs['noop']['official_grade']['path']})"
        lines += [f"完整具名分项覆盖 {project['verified']}/18 个工件。金补丁通过全部 {project['sizes'][GROUPS[0]]} 项目标和 "
                  f"{project['sizes'][GROUPS[1]]} 项回归，空补丁分别通过 {project['noop'][GROUPS[0]]} 和 {project['noop'][GROUPS[1]]} 项。{links}",
                  "", "| 模型 / 轮 | 三家目标新增 | 三家回归保住 | 目标共同获分 / 三家不同 | 回归共同获分 / 三家不同 | 官方报告 |",
                  "|---|---:|---:|---:|---:|---|"]
        for block in project["matched"]:
            m, n = block["model"],block["repeat"]
            def tri(g,field):
                return " / ".join(show((((block["members"][p]["groups"] or {}).get(g)) or {}).get(field)) for p in PRODUCTS)
            def common(g):
                d=block["by_group"][g]
                if d is None:
                    return "—"
                different=sum(v["count"] for k,v in d.items() if k not in ("000","111"))
                return f"{d.get('111',{}).get('count',0)} / {different}"
            cells = {r["product"]:r for r in project["cells"] if r["model"]==m and r["repeat"]==n}
            gr = " · ".join(f"[{p}]({cells[p]['evidence']['official_grade']['path']})" for p in PRODUCTS if cells[p]["evidence"]) or "待验"
            lines.append(f"| {m.split('/')[-1]} / {n} | {tri(GROUPS[0],'new_from_noop')} | {tri(GROUPS[1],'retained_from_noop')} | "
                         f"{common(GROUPS[0])} | {common(GROUPS[1])} | {gr} |")
        lines += ["", "三轮中位数仅使用该产品同项目、同模型的三份完整具名工件。字节数取原始候选补丁。",
                  "", "| 模型 | 产品 | 完整轮次 | 目标新增中位 | 回归保住中位 | 补丁字节中位 |","|---|---|---:|---:|---:|---:|"]
        for md in project["medians"]:
            lines.append(f"| {md['model'].split('/')[-1]} | {md['product']} | {md['complete_groups']}/3 | {show(md['target_new'])} | "
                         f"{show(md['regression_retained'])} | {show(md['patch_bytes'])} |")
        lines += ["","同轮差异样例从每个模型首个具有三方完整报告且存在差异的轮次提取，优先展示目标测试。"]
        for model in MODELS:
            picked = False
            for block in project["matched"]:
                if block["model"]!=model or not all(v is not None for v in block["by_group"].values()):
                    continue
                for g in GROUPS:
                    d=block["by_group"][g]
                    examples=[(mask,v) for mask,v in d.items() if mask not in ("000","111")]
                    if not examples:
                        continue
                    descriptions = []
                    for mask,v in sorted(examples,key=lambda e:(-e[1]["count"],e[0]))[:2]:
                        owners="、".join(p for i,p in enumerate(PRODUCTS) if mask[i]=="1")
                        label=v["representative_labels"][0].replace("|","\\|")
                        descriptions.append(f"{v['count']} 项仅 {owners} 获分，例如 `{label}`")
                    refs_=["["+r["product"]+"]("+r["evidence"]["official_grade"]["path"]+")" for r in project["cells"]
                           if r["model"]==model and r["repeat"]==block["repeat"] and r["evidence"]]
                    lines += ["",f"- {model.split('/')[-1]} 第 {block['repeat']} 轮的{'目标' if g==GROUPS[0] else '回归'}测试中，"
                              +"。".join(descriptions)+"。"+" · ".join(refs_)]
                    picked=True
                    break
                if picked:
                    break
    return lines
