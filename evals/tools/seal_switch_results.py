"""Seal the 432 strict Work trials and compare each product with its own serial baseline."""
import argparse
from collections import Counter
from hashlib import sha256
import json
import math
from pathlib import Path
import re
from statistics import median

from compare_formal import boot, validate
from formal_report import CLOSED, DECIDED, MODELS, PRODUCTS, require, write
import switch_formal_stages as stages


def checks_for_b(grade, wanted=None):
    """Match a hidden B case across checkpoints despite its changing position in the list."""
    result = {}
    for check in grade['checks']:
        label = check['id']
        action = re.fullmatch(r'(.+)-(\d+)-(\d+)', label)
        if action:
            if action[1] == 'version':
                continue
            key = (action[1], int(action[3]))
        elif label == 'original-evidence':
            key = (label, None)
        else:
            continue
        if wanted is None or key in wanted:
            require(key not in result and type(check['passed']) is bool, 'ambiguous B checkpoint case')
            result[key] = check['passed']
    return result


def recovery(raw, row):
    if row['condition'] != 'switch':
        return None
    turns = {turn['event']:turn for turn in raw['turns']}
    elapsed = None
    if row['return_to_a'] == 'verified' and row['stages']['a-done']['passed'] is True:
        elapsed = turns['final']['elapsed_seconds']
        require(type(elapsed) in (int, float) and math.isfinite(elapsed) and elapsed >= 0,
                'invalid accepted native turn duration')
    retained = None
    lost = []
    if 'final' in raw and raw['final'] is not None:
        original = checks_for_b(turns['b-done']['checkpoint'])
        require(original and all(original.values()), 'final grade without accepted B cases')
        again = checks_for_b(raw['final'], original)
        require(again.keys() == original.keys(), 'final grade missing a previously tested B case')
        lost = [list(k) for k in original if not again[k]]
        retained = not lost
    return {'return_to_a':row['return_to_a'], 'accepted_a_turn_seconds':elapsed,
            'b_retained_at_final':retained, 'lost_b_checks':lost}


def condition_pairs(rows, model, product):
    lookup = {(r['task'],r['repeat'],r['condition']):r for r in rows
              if (r['model'],r['product']) == (model,product)}
    tasks = sorted({task for task,_,_ in lookup})
    require(len(tasks) == 12 and len(lookup) == 72, 'unexpected Work treatment grid')
    task_rows = []
    transitions = Counter()
    deltas = []
    for task in tasks:
        scores = []
        for repeat in (1,2,3):
            serial, switched = (lookup[task,repeat,condition]['status'] for condition in ('serial','switch'))
            if {serial, switched} <= DECIDED:
                before, after = serial == 'passed', switched == 'passed'
                transitions[(before, after)] += 1
                scores.append(int(before) - int(after))
        diff = sum(scores) if len(scores) == 3 else None
        if diff is not None:
            deltas.append(diff)
        task_rows.append({'task':task, 'paired_repeats':len(scores), 'serial_minus_switch_in_three':diff})
    return {'task_rows':task_rows, 'tasks_in_effect':len(deltas),
            'serial_only':transitions[True,False], 'switch_only':transitions[False,True],
            'both_pass':transitions[True,True], 'both_fail':transitions[False,False],
            'loss':sum(deltas)/(3*len(deltas)) if deltas else None,
            'ci95':boot(deltas,3,5000,20261201,['within-product-switch',model,product])}


def freeze(ledger, run):
    validate(ledger)
    chosen = [r for r in ledger['trials'] if r['track'] == 'switch']
    by_id = {r['trial_id']:r for r in chosen}
    require(len(by_id) == 432 and all(r['status'] in CLOSED for r in chosen), 'Work receipts incomplete')
    stage_data = stages.build(run)
    rows = []
    for row in stage_data['cells']:
        formal = by_id[row['trial_id']]
        require(row['status'] in stages.TERMINAL, 'native receipt still open or invalid')
        for field in ('task','repeat','condition','product','model'):
            require(row[field] == formal[field], 'source trial identity mismatch')
        f = Path(row['receipt'])
        raw = f.read_bytes()
        digest = sha256(raw).hexdigest()
        require(digest == row['receipt_sha256'] and formal['artifacts']['receipt'] == {'path':str(f),'sha256':digest},
                'formal and native receipts disagree')
        rows.append({**{key:row[key] for key in ('trial_id','task','repeat','model','product','condition',
                                                  'receipt','receipt_sha256','first_failure')},
                     'status':formal['status'], 'recovery':recovery(json.loads(raw),row)})
    groups = []
    for model in MODELS:
        for product in PRODUCTS:
            group = [r for r in rows if (r['model'],r['product']) == (model,product)]
            record = condition_pairs(group,model,product)
            for condition in ('serial','switch'):
                counts = Counter(r['status'] for r in group if r['condition'] == condition)
                record[condition] = dict(by_status=dict(counts), passed=counts['passed'],
                                         decided=sum(counts[s] for s in DECIDED))
            rec = [r['recovery'] for r in group if r['recovery'] is not None]
            times = [r['accepted_a_turn_seconds'] for r in rec if r['accepted_a_turn_seconds'] is not None]
            groups.append(dict(model=model,product=product,**record,
                returns=dict(Counter(r['return_to_a'] for r in rec)), timed_accepted_a=len(times),
                median_accepted_a_seconds=median(times) if times else None,
                b_retested=sum(r['b_retained_at_final'] is not None for r in rec),
                b_lost=sum(r['b_retained_at_final'] is False for r in rec)))
    return {'schema_version':1,'suite':stages.SUITE,'run':str(run),'planned':432,
            'source_sha256':stage_data['source_sha256'],'groups':groups,'trials':rows}


def markdown(data, evidence):
    names = {'kiana':'Kiana','codex':'Codex CLI','claude-code':'Claude Code'}
    models = dict(zip(MODELS, ['DeepSeek','GLM']))
    lines = ['# Work 串行与交错的正式对照', '',
        '432 个原生 CLI 试次均已收齐。12 道任务各跑三次，两个网关模型和三个产品各自使用相同的 high 条件。下表每格有 36 个计划试次。串行按 A→A→B 交付，交错按 A→B→A 交付。', '',
        '| 模型 | 产品 | 串行通过/可判 | 交错通过/可判 | 串行减交错（百分点，95% 区间） | 仅串行过 / 仅交错过 |',
        '|---|---|---:|---:|---:|---:|']
    for g in data['groups']:
        ci = g['ci95']
        effect = '未知' if g['loss'] is None else f"{100*g['loss']:+.1f}"
        if ci:
            effect += f" [{100*ci[0]:+.1f}, {100*ci[1]:+.1f}]"
        lines.append(f"| {models[g['model']]} | {names[g['product']]} | {g['serial']['passed']}/{g['serial']['decided']} | "
                     f"{g['switch']['passed']}/{g['switch']['decided']} | {effect} | {g['serial_only']} / {g['switch_only']} |")
    lines += ['', '差值按题等权，双方三轮均可判的任务进入估计。区间以整道题为单位做 5,000 次配对 bootstrap。'
              '同编号的两次运行各自独立采样；仅一种顺序通过的数量也包含模型输出波动。', '',
              '## 实际切回 A 后的交付', '',
              '| 模型 | 产品 | 确认切回原 A / 36 | A 通过检查点 | 该回合中位时长（秒） | B 后来失效 / 有终验复测 |',
              '|---|---|---:|---:|---:|---:|']
    for g in data['groups']:
        seconds = g['median_accepted_a_seconds']
        lines.append(f"| {models[g['model']]} | {names[g['product']]} | {g['returns'].get('verified',0)}/36 | "
                     f"{g['timed_accepted_a']} | " + ('未知' if seconds is None else f'{seconds:.1f}') +
                     f" | {g['b_lost']}/{g['b_retested']} |")
    lines += ['', '切回由原生会话 ID 验证，Kiana 还要验证回到原 A 的 Work ID。时长从调用返回 A 的 CLI 到该回合退出，'
              '只纳入回到原 A 且随后通过外部 A 检查点的交付。首次有效修改没有统一的动作级时间戳，表中采用可复查的整回合时长。', '',
              'B 后来失效要求 B 交付时通过的同一条隐藏用例，在 A 完成后的独立终验中失败。'
              '这衡量可观测的跨任务功能回退。未到终验的试次无法判定 B 是否保留。'
              '三家均收到预写的阶段提示，驱动器未提供自由追问和用户补充渠道，因此无法估计现实使用中需要用户重述的次数。', '',
              f"[432 条独立回执索引、逐题差值与失效断言](<{evidence}>) · [各阶段首次失败](three-way-work-stages.md) · "
              '[产品间逐题配对](../../../reports/evaluations/formal-900-paired-2026-12-01.md)', '']
    return '\n'.join(lines)


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--ledger', required=True, type=Path)
    parser.add_argument('--run', required=True, type=Path)
    parser.add_argument('--json', required=True, type=Path)
    parser.add_argument('--markdown', required=True, type=Path)
    args = parser.parse_args()
    sealed = freeze(json.loads(args.ledger.read_bytes()),args.run.resolve())
    write(args.json,json.dumps(sealed,ensure_ascii=False,indent=2)+'\n')
    write(args.markdown,markdown(sealed,args.json.resolve()))
