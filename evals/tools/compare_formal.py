"""Compare the 900 planned formal evaluations using complete, equally weighted task clusters."""
import argparse
from collections import Counter
from itertools import combinations, product
import hashlib
import json
from pathlib import Path
import random

from formal_report import CLOSED, DECIDED, LABELS, MODELS, PRODUCTS, write


DESIGN = {
    "swe": (60, 1, ("single",)),
    "switch": (12, 3, ("serial", "switch")),
    "engineering": (6, 3, ("project",)),
}
SMALL_SAMPLE = 5


def validate(report):
    rows = report["trials"]
    if report.get("schema_version") != 1 or len(rows) != 900 or report["total"]["planned"] != 900:
        raise ValueError("expected the 900-cell formal report")
    tasks = {track:set() for track in DESIGN}
    index = {}
    ids = set()
    for r in rows:
        track, model, task, condition, cli, repeat = (r[k] for k in ("track","model","task","condition","product","repeat"))
        if track not in DESIGN or model not in MODELS or cli not in PRODUCTS:
            raise ValueError("unexpected track, model or product")
        _, k, conditions = DESIGN[track]
        if (type(repeat) is not int or not 1 <= repeat <= k or condition not in conditions
                or not isinstance(task, str) or not task or not isinstance(r["status"], str)):
            raise ValueError("invalid task, repeat, condition or status")
        cell = track, model, condition, task, cli, repeat
        trial_id = r.get("trial_id")
        if cell in index or (trial_id is not None and trial_id in ids):
            raise ValueError(f"duplicate trial: {cell!r}")
        if trial_id is not None:
            ids.add(trial_id)
        tasks[track].add(task)
        index[cell] = r["status"]
    for track, (n, k, conditions) in DESIGN.items():
        if len(tasks[track]) != n:
            raise ValueError(f"unexpected planned task count for {track}")
        for model, condition, task, cli, repeat in product(MODELS, conditions, tasks[track], PRODUCTS, range(1,k+1)):
            if (track, model, condition, task, cli, repeat) not in index:
                raise ValueError(f"incomplete frozen design for {track}/{task}")
    return index, {track:sorted(values) for track,values in tasks.items()}


def percentile(sorted_values, p):
    index = (len(sorted_values)-1)*p
    i = int(index)
    if i == len(sorted_values)-1:
        return sorted_values[i]
    return sorted_values[i] + (index-i)*(sorted_values[i+1]-sorted_values[i])


def boot(deltas, repeats, draws, seed, key):
    n = len(deltas)
    if n < 2:
        return None
    # Draw paired *tasks*. All repeats and both products remain in their cluster.
    rng = random.Random(hashlib.sha256(json.dumps([seed,key]).encode()).digest())
    samples = sorted(sum(rng.choices(deltas, k=n))/(n*repeats) for _ in range(draws))
    return [percentile(samples, 0.025), percentile(samples, 0.975)]


def coverage(statuses):
    counts = Counter(statuses)
    n = len(statuses)
    terminals = sum(counts[s] for s in CLOSED)
    return {"planned":n, "terminal":terminals, "terminal_rate":terminals/n,
            "decidable":sum(counts[s] for s in DECIDED), "passed":counts["passed"],
            "success_rate_lower_bound":counts["passed"]/n, "by_status":dict(sorted(counts.items()))}


def repeat_reliability(index, tasks, track, model, condition, cli):
    repeats = DESIGN[track][1]
    counts = [0] * (repeats + 1)
    incomplete = {}
    for task in tasks:
        outcomes = [index[track, model, condition, task, cli, r] for r in range(1, repeats + 1)]
        if all(status in DECIDED for status in outcomes):
            counts[outcomes.count("passed")] += 1
        else:
            incomplete[task] = outcomes
    return {"planned_tasks":len(tasks), "decidable_tasks":sum(counts), "tasks_by_pass_count":counts,
            "all_passed_tasks":counts[repeats], "incomplete_tasks":incomplete}


def pair(index, tasks, track, model, conditions, left, right, *, draws, seed):
    repeats = DESIGN[track][1]
    did = len(conditions) == 2
    included = []
    deltas = []
    win_tie_loss = Counter()
    observed_repeats = 0
    for task in tasks:
        statuses = {c:{p:[index[track,model,c,task,p,r] for r in range(1,repeats+1)]
                       for p in (left,right)} for c in conditions}
        matched = sum(all(subset[p][i] in DECIDED for subset in statuses.values() for p in (left,right))
                      for i in range(repeats))
        observed_repeats += matched
        admissible = matched == repeats
        row = {"task":task, "repeat_statuses":statuses, "matched_repeats":matched,
               "complete":admissible, "difference":None}
        if admissible:
            wins = {c:{p:ss.count("passed") for p,ss in subset.items()} for c,subset in statuses.items()}
            effects = {p:wins[conditions[0]][p] - (wins[conditions[1]][p] if did else 0) for p in (left,right)}
            diff = effects[left]-effects[right]
            deltas.append(diff)
            sign = (diff>0) - (diff<0)
            win_tie_loss[sign] += 1
            row.update(left_value=effects[left]/repeats, right_value=effects[right]/repeats,
                       difference=diff/repeats, direction=sign)
        included.append(row)
    n = len(deltas)
    key = [track,model,conditions,left,right]
    result = {"left":left, "right":right, "required_repeats":repeats,
              "planned_tasks":len(tasks), "complete_tasks":n, "excluded_tasks":len(tasks)-n,
              "planned_repeat_pairs":len(tasks)*repeats, "observed_repeat_pairs":observed_repeats,
              "included_repeat_pairs":n*repeats,
              "mean_difference":sum(deltas)/(n*repeats) if n else None,
              "paired_bootstrap_95":boot(deltas,repeats,draws,seed,key), "task_rows":included}
    if did:
        result["penalty_directions"] = {"larger_left":win_tie_loss[1],"equal":win_tie_loss[0],"larger_right":win_tie_loss[-1]}
    else:
        result["task_wins_ties_losses"] = {"wins":win_tie_loss[1],"ties":win_tie_loss[0],"losses":win_tie_loss[-1]}
    return result


def compare(report, *, draws=5000, seed=20261201):
    if type(draws) is not int or draws < 2 or type(seed) is not int:
        raise ValueError("bootstrap draws must be at least two and the seed must be an integer")
    index, tasks = validate(report)
    strata = []
    penalties = []
    pairs = list(combinations(PRODUCTS,2))
    for track, (_, k, conditions) in DESIGN.items():
        for model in MODELS:
            for c in conditions:
                products = {p:coverage([index[track,model,c,t,p,r] for t in tasks[track] for r in range(1,k+1)])
                            for p in PRODUCTS}
                comparisons = [pair(index,tasks[track],track,model,[c],a,b,draws=draws,seed=seed) for a,b in pairs]
                stratum = dict(track=track, model=model, condition=c, products=products, comparisons=comparisons)
                if k > 1:
                    stratum["repeat_reliability"] = {
                        cli:repeat_reliability(index,tasks[track],track,model,c,cli) for cli in PRODUCTS}
                strata.append(stratum)
            if track == "switch":
                comparisons = [pair(index,tasks[track],track,model,["serial","switch"],a,b,draws=draws,seed=seed)
                               for a,b in pairs]
                penalties.append(dict(model=model, comparisons=comparisons))
    all_products = {p:coverage([s for (_,_,_,_,cli,_),s in index.items() if cli==p]) for p in PRODUCTS}
    return {"schema_version":1, "planned":len(index), "snapshot_utc":report.get("read_finished_utc"),
            "bootstrap":{"draws":draws, "seed":seed, "level":0.95, "method":"paired task percentile, linear quantiles"},
            "all_products":all_products, "strata":strata, "switch_penalties":penalties}


def pct(number):
    return "—" if number is None else f"{100*number:.1f}%"


def effect(number):
    return "—" if number is None else f"{100*number:+.1f}"


def interval(pair_row):
    ci = pair_row["paired_bootstrap_95"]
    return "—" if ci is None else f"[{effect(ci[0])}, {effect(ci[1])}]"


def markdown(report):
    lines = ["# 正式评测的产品配对比较", "", f"数据快照时间为 {report['snapshot_utc']}。"
             "900 格包括仓库编程 360 格、任务切换 432 格及大型工程 108 格。", "",
             "## 全计划分母", "", "| 轨道 | 模型 | 条件 | 产品 | 计划格 | 终态格 | 终态率 | 通过格 | 通过率下界 |",
             "|---|---|---|---|---:|---:|---:|---:|---:|"]
    cover_rows = [("合计","全部","全部",report["all_products"])]
    cover_rows.extend((LABELS[s["track"]],s["model"].split("/")[-1],s["condition"],s["products"]) for s in report["strata"])
    for track,model,condition,products in cover_rows:
        for cli, row in products.items():
            lines.append(f"| {track} | {model} | {condition} | {cli} | {row['planned']} | {row['terminal']} | "
                         f"{pct(row['terminal_rate'])} | {row['passed']} | {pct(row['success_rate_lower_bound'])} |")
    lines.extend(["", "通过率下界是已确认通过数除以全部计划格。终态沿用原始账本口径，包含已结束但不可归因的记录。",
                  "", "## 同一任务三次运行的交付稳定性", "",
                  "每家在每道切换题的每种顺序和每个大型工程上各跑三次。按预定轮次全部可判的任务统计通过次数。"
                  "超时、产品错误和预算耗尽均计为该轮未通过。各产品分别计算，最后一列列出尚有轮次无法判定的任务。", "",
                  "| 轨道 | 模型 | 条件 | 产品 | 通过 0 次 | 通过 1 次 | 通过 2 次 | 三次全过 / 三轮可判 / 计划题数 | 含不可判轮次的任务 |",
                  "|---|---|---|---|---:|---:|---:|---:|---|"])
    for s in report["strata"]:
        for cli, row in s.get("repeat_reliability", {}).items():
            counts = row["tasks_by_pass_count"]
            excluded = "、".join(task.replace("|", "\\|") for task in row["incomplete_tasks"]) or "—"
            lines.append(f"| {LABELS[s['track']]} | {s['model'].split('/')[-1]} | {s['condition']} | {cli} | "
                         f"{counts[0]} | {counts[1]} | {counts[2]} | "
                         f"{row['all_passed_tasks']} / {row['decidable_tasks']} / {row['planned_tasks']} | {excluded} |")
    lines.extend(["", "## 同题配对", "",
                  "仓库编程每题一轮，其他轨道每题三轮。每对产品单独匹配。双方该题的预定轮次全部可判时，"
                  "按各自通过轮数判胜、平、负，每题等权。已确认的产品错误、超时与预算耗尽均算未通过。"
                  "尚无结果、基础设施错误或证据待核的轮次会使整题暂时退出该产品对的估计。", "",
                  f"差值为左侧减右侧，单位是百分点。区间在同一轨道、模型和条件内按题有放回抽样 "
                  f"{report['bootstrap']['draws']} 次，取 2.5% 与 97.5% 分位数，至少需两道完整题。", "",
                  "| 轨道 | 模型 | 条件 | 左 / 右 | 双方可判轮/计划轮 | 完整题/计划题 | 胜 / 平 / 负 | 差值 | 95% 区间 |",
                  "|---|---|---|---|---:|---:|---:|---:|---|"])
    small = []
    for s in report["strata"]:
        model = s["model"].split("/")[-1]
        for p in s["comparisons"]:
            w = p["task_wins_ties_losses"]
            desc = f"{LABELS[s['track']]} | {model} | {s['condition']} | {p['left']} / {p['right']}"
            lines.append(f"| {desc} | {p['observed_repeat_pairs']}/{p['planned_repeat_pairs']} | "
                         f"{p['complete_tasks']}/{p['planned_tasks']} | {w['wins']} / {w['ties']} / {w['losses']} | "
                         f"{effect(p['mean_difference'])} | {interval(p)} |")
            small.append((desc,p))
    lines.extend(["", "## 两产品切换损失的差之差", "",
                  "每家每题的切换损失按串行通过率减去交错通过率计算。正值表示左侧产品在这组题上的切换损失更大。"
                  "同一题需两产品在两种顺序下各三轮可判。", "",
                  "| 模型 | 左 / 右 | 四格均可判轮/计划轮 | 完整题/计划题 | 差之差（百分点） | 95% 区间 |",
                  "|---|---|---:|---:|---:|---|"])
    for s in report["switch_penalties"]:
        model = s["model"].split("/")[-1]
        for p in s["comparisons"]:
            lines.append(f"| {model} | {p['left']} / {p['right']} | {p['observed_repeat_pairs']}/{p['planned_repeat_pairs']} | "
                         f"{p['complete_tasks']}/{p['planned_tasks']} | "
                         f"{effect(p['mean_difference'])} | {interval(p)} |")
            small.append((f"任务切换 | {model} | 差之差 | {p['left']} / {p['right']}",p))
    lines.extend(["", "## 小样本原始配对", "", "以下列出有 1 至 4 道完整题的分组。尚无完整题时，列出至少已有一轮配齐的题。"
                  "每格按重复编号顺序列出独立结果。"
                  "完整 JSON 保留所有题目，包括尚未纳入估计的题。", "",
                  "| 轨道 | 模型 | 条件 | 左 / 右 | 任务 | 各条件的原始重复结果（左 / 右） |",
                  "|---|---|---|---|---|---|"])
    for desc,p in small:
        if p["complete_tasks"] < SMALL_SAMPLE:
            for row in p["task_rows"]:
                if row["complete"] or (p["complete_tasks"] == 0 and row["matched_repeats"] > 0):
                    raw = [f"{c} {', '.join(vals[p['left']])} / {', '.join(vals[p['right']])}"
                           for c,vals in row["repeat_statuses"].items()]
                    name = row["task"].replace("|", "\\|")
                    lines.append(f"| {desc} | {name} | {'<br>'.join(raw)} |")
    return "\n".join(lines)+"\n"


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--report", required=True, type=Path)
    parser.add_argument("--json", required=True, type=Path)
    parser.add_argument("--markdown", required=True, type=Path)
    parser.add_argument("--bootstrap-draws", type=int, default=5000)
    parser.add_argument("--seed", type=int, default=20261201)
    args = parser.parse_args()
    if len({p.resolve() for p in (args.report,args.json,args.markdown)}) != 3:
        parser.error("input and both output paths must be distinct")
    source = args.report.read_bytes()
    report = compare(json.loads(source),draws=args.bootstrap_draws,seed=args.seed)
    report["source"] = {"path":str(args.report.resolve()),"sha256":hashlib.sha256(source).hexdigest()}
    write(args.json,json.dumps(report,ensure_ascii=False,indent=2,allow_nan=False)+"\n")
    write(args.markdown,markdown(report))
    print(f"{len(report['strata'])} strata, {len(report['switch_penalties'])} switching contrasts")


if __name__ == "__main__":
    main()
