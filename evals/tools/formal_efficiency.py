"""Post-hoc task-weighted paired efficiency among original formal deliveries both products passed."""
import argparse
from collections import defaultdict
from decimal import Decimal, InvalidOperation
from itertools import combinations
import hashlib
import json
from pathlib import Path

import compare_formal
import formal_report

METRICS = {"native_actor_seconds": "原生交互秒", "logical_tokens_complete": "完整逻辑 token",
           "complete_tariff_usd": "完整网关估价美元"}
IDENTITY=("track","model","condition","task","repeat","product","trial_id","status")
DEFAULT_DRAWS=5000
DEFAULT_SEED=20261201


def measure(row,key):
    raw=row.get(key) if row and not row.get("trace_profile_issue") else None
    if raw is None:
        return None
    if type(raw) not in ((int,float) if key=="native_actor_seconds" else (int,) if key=="logical_tokens_complete" else (str,int)):
        raise ValueError("invalid paired efficiency field: "+key)
    try:
        value=Decimal(str(raw))
    except InvalidOperation as exc:
        raise ValueError("invalid paired efficiency number: "+key) from exc
    if not value.is_finite() or value<0:
        raise ValueError("negative or nonfinite paired efficiency value: "+key)
    return value


def number(x,key):
    # Prices keep the exact decimal source value. Fractional task means are descriptive estimates.
    if key=="complete_tariff_usd":
        return str(x)
    if key=="logical_tokens_complete" and x==x.to_integral_value():
        return int(x)
    return float(x)


def analyze(report, usage, *, draws=DEFAULT_DRAWS, seed=DEFAULT_SEED):
    if type(draws) is not int or draws<1:
        raise ValueError("at least one bootstrap draw required")
    _,tasks=compare_formal.validate(report)
    registered={tuple(r[k] for k in IDENTITY[:6]):r for r in report["trials"]}
    measures={}
    for row in usage["trials"]:
        key=tuple(row[k] for k in IDENTITY[:6])
        primary=registered.get(key)
        if (key in measures or primary is None or primary["status"] not in formal_report.CLOSED or not row.get("trial_id")
                or any(primary[k]!=row[k] for k in IDENTITY)):
            raise ValueError("duplicate or unbound formal usage cell")
        measures[key]=row
    if set(measures)!={k for k,row in registered.items() if row["status"] in formal_report.CLOSED}:
        raise ValueError("measurement ledger does not cover the original terminal cells")
    strata=[]
    for track,(_,repeats,conditions) in compare_formal.DESIGN.items():
        for model in formal_report.MODELS:
            for condition in conditions:
                for left,right in combinations(formal_report.PRODUCTS,2):
                    matched=[]
                    passed={left:0,right:0}
                    # Retain each complete pair with the two original source IDs; all metric subsets are explicit.
                    points={k:defaultdict(list) for k in METRICS}
                    for task in tasks[track]:
                        for repeat in range(1,repeats+1):
                            a=(track,model,condition,task,repeat,left)
                            b=(track,model,condition,task,repeat,right)
                            ra,rb=registered[a],registered[b]
                            passed[left]+=int(ra["status"]=="passed")
                            passed[right]+=int(rb["status"]=="passed")
                            if ra["status"]!="passed" or rb["status"]!="passed":
                                continue
                            pair={"task":task,"repeat":repeat,"left_trial_id":ra["trial_id"],"right_trial_id":rb["trial_id"],"metrics":{}}
                            for k in METRICS:
                                x,y=measure(measures[a],k),measure(measures[b],k)
                                pair["metrics"][k]={"left":None if x is None else number(x,k),"right":None if y is None else number(y,k)}
                                if x is not None and y is not None:
                                    points[k][task].append((x,y))
                            matched.append(pair)
                    metrics={}
                    for k,clusters in points.items():
                        means=[]
                        for task,pairs in clusters.items():
                            a=sum(p[0] for p in pairs)/len(pairs)
                            b=sum(p[1] for p in pairs)/len(pairs)
                            means.append({"task":task,"complete_pairs":len(pairs),"left_mean":number(a,k),
                                          "right_mean":number(b,k),"difference":float(a-b)})
                        n=len(means)
                        deltas=[r["difference"] for r in means]
                        metrics[k]=dict(complete_pairs=sum(len(v) for v in clusters.values()),independent_tasks=n,task_means=means,
                            left_task_weighted_mean=sum(float(r["left_mean"]) for r in means)/n if n else None,
                            right_task_weighted_mean=sum(float(r["right_mean"]) for r in means)/n if n else None,
                            mean_difference=sum(deltas)/n if n else None,
                            paired_bootstrap_95=compare_formal.boot(deltas,1,draws,seed,["efficiency",track,model,condition,left,right,k]))
                    strata.append(dict(track=track,model=model,condition=condition,left=left,right=right,
                        planned_repeat_pairs=len(tasks[track])*repeats,planned_tasks=len(tasks[track]),passed=passed,
                        joint_success_pairs=len(matched),joint_success_tasks=len({r["task"] for r in matched}),
                        metrics=metrics,joint_success_rows=matched))
    return {"schema":1,"analysis":"post_hoc_conditional_efficiency","source_snapshot_utc":report.get("read_finished_utc"),
            "direction":"left_minus_right","bootstrap":{"unit":"task","draws":draws,"seed":seed,"percentiles":[2.5,97.5]},
            "strata":strata}


def markdown(result):
    rows=["## 双方均按时通过时的配对效率（事后分析）","",
        "在同一原任务、模型、条件和轮次里，只有两家都按时完整通过才纳入。每项分别要求双方都有完整计量。"
        "已知实际请求模型与登记不符的计量保留为缺证。先平均每题配齐轮次的差，再对该指标有数据的任务等权平均。各产品对、各指标可能覆盖不同题集。"
        "全体终态及每次成功成本仍计入失败消耗。","",
        "差值为左侧减右侧，负值表示左侧平均更快或耗用更少。每个差值后括号内为该项完整配对轮数 / 独立题数。"
        f"机器可读结果保留逐轮双值及原身份。至少两题时按配对题抽样 {result['bootstrap']['draws']} 次，"
        f"以种子 {result['bootstrap']['seed']} 给出 95% 百分位区间。","",
        "| 轨道 | 模型 | 条件 | 左 / 右 | 双方通过 / 计划轮 | 共同通过题 / 计划题 | 交互秒差 | 逻辑 token 差 | 网关美元差 |",
        "|---|---|---|---|---:|---:|---:|---:|---:|"]
    for s in result["strata"]:
        values=[]
        for k in METRICS:
            m=s["metrics"][k];x=m["mean_difference"]
            digits=4 if k=="complete_tariff_usd" else 1
            text="—" if x is None else f"{x:+,.{digits}f}"
            values.append(f"{text} ({m['complete_pairs']}/{m['independent_tasks']})")
        cond={"serial":"串行","switch":"交错","single":"单题","project":"工程"}[s["condition"]]
        rows.append(f"| {formal_report.LABELS[s['track']]} | {s['model'].split('/')[-1]} | {cond} | {s['left']} / {s['right']} | "
                    f"{s['joint_success_pairs']}/{s['planned_repeat_pairs']} | {s['joint_success_tasks']}/{s['planned_tasks']} | "
                    +" | ".join(values)+" |")
    return "\n".join(rows)+"\n"


def main():
    p=argparse.ArgumentParser(description=__doc__)
    p.add_argument("--report",type=Path,default=Path("/data/kiana-evals/reports/formal-900-live.json"))
    p.add_argument("--usage",type=Path,default=Path("/data/kiana-evals/reports/formal-900-usage.json"))
    p.add_argument("--json",type=Path,required=True)
    p.add_argument("--markdown",type=Path,required=True)
    args=p.parse_args()
    if len({x.resolve() for x in (args.report,args.usage,args.json,args.markdown)})!=4:
        p.error("inputs and outputs must be distinct")
    data=args.report.read_bytes(); raw=args.usage.read_bytes()
    source=json.loads(data);usage=json.loads(raw)
    digest=hashlib.sha256(data).hexdigest()
    if usage.get("source_report_sha256")!=digest:
        p.error("usage belongs to a different primary snapshot")
    result=analyze(source,usage)
    result["source"]={"ledger":{"path":str(args.report.resolve()),"sha256":digest},
                      "usage":{"path":str(args.usage.resolve()),"sha256":hashlib.sha256(raw).hexdigest()}}
    formal_report.write(args.json,json.dumps(result,ensure_ascii=False,allow_nan=False,indent=2)+"\n")
    formal_report.write(args.markdown,markdown(result))


if __name__=="__main__":
    main()
