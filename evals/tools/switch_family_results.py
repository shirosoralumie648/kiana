"""Compare serial and interrupted delivery within the four original Work scenario families."""
import argparse
from collections import Counter
from hashlib import sha256
from itertools import product
import json
from pathlib import Path

from eval_manifest import index_plan
from formal_report import MODELS, PRODUCTS, require, write
from switch_formal_stages import FAMILIES, ORDER, SUITE

DATA = Path('/data/kiana-evals')
SEAL = DATA / 'reports/work-switch-formal-sealed-432.json'
SEAL_SHA = 'e146556014dcf943b630792ffc70194366da8598b5016ea67aff3a0a4c29adb9'
SUITE_FILE = DATA / 'datasets/work-switch-formal-20261201/manifest.json'
REPORT = Path(__file__).resolve().parents[2] / 'target/kiana-eval-reports/three-way-work-families.md'
NAMES = {'kiana': 'Kiana', 'codex': 'Codex CLI', 'claude-code': 'Claude Code'}
MODEL_NAMES = dict(zip(MODELS, ('DeepSeek', 'GLM'), strict=True))


def checked_doc(path, digest):
    raw = path.read_bytes()
    require(sha256(raw).hexdigest() == digest, f'frozen bytes differ for {path}')
    return json.loads(raw)


def index_outcomes(rows, ledger, tasks):
    planned = index_plan(ledger)
    lookup = {}
    for row in rows:
        registered = planned.pop(row['trial_id'], None)
        require(registered is not None and registered['suite'] == SUITE + '/' + row['model']
                and all(registered[k] == row[k] for k in ('task', 'condition', 'product', 'repeat')),
                'sealed identity differs from its planned arm')
        require(row['status'] in ('passed', 'failed'), 'this sealed cohort requires 432 decided pass/fail outcomes')
        key = (row['task'], row['model'], row['product'], row['condition'], row['repeat'])
        require(key not in lookup, 'duplicate task, model, product, condition and repeat')
        lookup[key] = row
    expected = set(product(tasks, MODELS, PRODUCTS, ORDER, (1, 2, 3)))
    require(not planned and lookup.keys() == expected, 'incomplete 432-seat Work comparison')
    return lookup


def summarize_cell(lookup, tasks, model, client):
    task_results = []
    missed_return = 0
    for task in tasks:
        counts = {}
        for condition in ORDER:
            observations = [lookup[task, model, client, condition, repeat] for repeat in (1, 2, 3)]
            counts[condition] = sum(row['status'] == 'passed' for row in observations)
            if condition == 'switch':
                for row in observations:
                    returned = row['recovery']['return_to_a']
                    failed_before_return = row['first_failure'] in ('a-start', 'b-done')
                    require(returned == ('withheld' if failed_before_return else 'verified')
                            and (row['status'] == 'passed') == (row['first_failure'] is None),
                            'handoff or first-failure evidence conflicts with the sealed result')
                    missed_return += failed_before_return
        task_results.append(dict(task=task, **counts))
    serial = sum(t['serial'] for t in task_results)
    switched = sum(t['switch'] for t in task_results)
    return dict(model=model, product=client, planned_per_condition=3 * len(tasks), serial=serial,
                switch=switched, serial_minus_switch=serial-switched, failed_before_return=missed_return,
                serial_all_three=sum(t['serial'] == 3 for t in task_results),
                switch_all_three=sum(t['switch'] == 3 for t in task_results), tasks=task_results)


def build():
    seal = checked_doc(SEAL, SEAL_SHA)
    root = Path(seal['run'])
    plan_path, ledger_path = root/'plan.json', root/'trial_plan.json'
    plan = checked_doc(plan_path, seal['source_sha256'][str(plan_path)])
    ledger = checked_doc(ledger_path, seal['source_sha256'][str(ledger_path)])
    suite = json.loads(SUITE_FILE.read_bytes())
    require(seal['suite'] == suite['suite'] == plan['suite'] == SUITE and ledger['run_id'] == root.name
            and seal['planned'] == plan['planned_trials'] == 432 and plan['reasoning_effort'] == 'high'
            and plan['tasks'] == suite['tasks'], 'frozen task families or protocol do not match')
    tasks = {t['task']: t for t in plan['tasks']}
    require(len(tasks) == len(plan['tasks']) == 12 and
            Counter(t['family'] for t in tasks.values()) == Counter({k: 3 for k in FAMILIES}),
            'expected four registered families of three independent tasks')
    lookup = index_outcomes(seal['trials'], ledger, tasks)
    cells = []
    for family in FAMILIES:
        names = [t['task'] for t in tasks.values() if t['family'] == family]
        for model, client in product(MODELS, PRODUCTS):
            cells.append(dict(family=family, **summarize_cell(lookup, names, model, client)))
    return dict(seal=str(SEAL), seal_sha256=SEAL_SHA, plan=str(plan_path), ledger=str(ledger_path),
                suite_manifest=str(SUITE_FILE), tasks=plan['tasks'], cells=cells)


def markdown(data):
    lines = ['# 四类 Work 任务切换的正式结果', '']
    restart = {(cell['model'], cell['product']): cell for cell in data['cells']
               if cell['family'] == 'restart-and-investigation'}
    scores = []
    for model in MODELS:
        values = [restart[model, client] for client in PRODUCTS]
        fractions = '、'.join(f"{cell['switch']}/{cell['planned_per_condition']}" for cell in values)
        scores.append(f'{MODEL_NAMES[model]} 下分别通过 {fractions} 次。')
    lines += ['重启与调查要求 A 在交接文件归档前保存快照，返回后用快照继续工作，B 则独立读取调查资料。'
              '采用交错顺序时，按 Kiana、Codex CLI、Claude Code 的顺序，'
              + ''.join(scores), '',
              '串行按 A 初稿→A 完成→B 完成，交错按 A 初稿→B 完成→A 完成。'
             '每种模型与产品在每类的两种顺序下各有 9 个可判试次，来自同样的 3 道独立任务，每道各跑 3 轮。'
             '通过要求在规定时限内整组交付。', '',
             '| 场景 | 模型 | 产品 | 串行通过 | 交错通过 | 串行减交错（百分点） | 三轮全过题数（串行 / 交错，各 3 题） | 交错失败中未切回原 A / 交错失败 |',
             '|---|---|---|---:|---:|---:|---:|---:|']
    by_task = {}
    for c in data['cells']:
        n = c['planned_per_condition']
        failed = n - c['switch']
        before = f"{c['failed_before_return']}/{failed}" if failed else '无失败'
        lines.append(f"| {FAMILIES[c['family']]} | {MODEL_NAMES[c['model']]} | {NAMES[c['product']]} "
                     f"| {c['serial']}/{n} | {c['switch']}/{n} | {100*c['serial_minus_switch']/n:+.1f} "
                     f"| {c['serial_all_three']} / {c['switch_all_three']} | {before} |")
        for t in c['tasks']:
            by_task[t['task'], c['model'], c['product']] = f"{t['serial']} / {t['switch']}"
    lines += ['', '正差表示交错时通过次数较少。同题同轮的两次执行从各自初始状态独立开始。'
              '每类只有三道独立任务，差值用于描述这三题。交错组若在首次处理 A 或交付 B 时就失败，'
              '驱动器会停止投递，无法据此判断切回 A 是否会失败。', '',
              '## 各题三轮分别交付了几次', '',
              '每格为三轮里的串行通过次数 / 交错通过次数。两列计数各自以 3 为分母。', '',
              '| 场景 | 冻结任务 | DeepSeek · Kiana | DeepSeek · Codex CLI | DeepSeek · Claude Code '
              '| GLM · Kiana | GLM · Codex CLI | GLM · Claude Code |', '|---|---|---:|---:|---:|---:|---:|---:|']
    for t in data['tasks']:
        values = [by_task[t['task'], m, p] for m, p in product(MODELS, PRODUCTS)]
        lines.append('| ' + ' | '.join([FAMILIES[t['family']], t['directory'], *values]) + ' |')
    lines += ['', '运行 `python3 -B evals/tools/switch_family_results.py` 可按冻结场景与全部试次复核本表。'
              f" [432 份结果与回执索引]({data['seal']}) · [原生运行计划]({data['plan']}) · "
              f"[场景题库]({data['suite_manifest']}) · [切回身份与阶段验收](three-way-work-stages.md)", '']
    return '\n'.join(lines)


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--write-markdown', action='store_true')
    args = parser.parse_args()
    result = markdown(build())
    if args.write_markdown:
        write(REPORT, result)
    else:
        require(REPORT.read_text() == result, 'saved report differs from frozen Work results')
        print('verified 432 Work trials across 4 scenario families')
