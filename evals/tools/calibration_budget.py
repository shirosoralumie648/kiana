"""Reproduce high-calibration spending and the 900-seat planning scenario from frozen evidence."""
import argparse
from collections import Counter, defaultdict
from decimal import Decimal, ROUND_FLOOR
import hashlib
import json
from pathlib import Path
import statistics

import formal_report
import formal_usage
import review_inference
from calibration_report import PYDANTIC
from wiretap_cost import decimal_text

ROOT = Path(__file__).resolve().parents[2]
REPORTS = Path('/data/kiana-evals/reports')
INPUTS = REPORTS / 'calibration-budget-inputs-96'
INDEX_SHA = '9e2123a2a916573249c1aeca4945ef5155e136258eeb722a82ac6e01031bed4d'
JSON_PATH = REPORTS / 'calibration-budget-96.json'
MD_PATH = ROOT / 'target/kiana-eval-reports/three-way-calibration-budget.md'
TRACKS = {'swe': '仓库编程', 'switch': '任务切换', 'engineering': '大型工程'}
CAL = {'swe': 6, 'switch': 8, 'engineering': 2}
PLANNED = {'swe': 60, 'switch': 72, 'engineering': 18}
NAMES = {'kiana': 'Kiana', 'codex': 'Codex CLI', 'claude-code': 'Claude Code'}
MODELS = {'workbuddy/deepseek-v4.1-flash': 'DeepSeek', 'workbuddy/glm-5.3-flash': 'GLM'}
COORDS = ('track', 'task', 'model', 'product', 'repeat', 'condition', 'trial_id')
TOKENS = 'observed_logical_tokens_lower_bound'
USD = 'observed_tariff_lower_bound_usd'
METRICS = ((TOKENS, 'complete_logical_tokens'), (USD, 'complete_tariff_usd'))


def require(value, message):
    if not value:
        raise ValueError(message)


def verified(path, digest):
    raw = path.read_bytes()
    require(hashlib.sha256(raw).hexdigest() == digest, 'changed evidence: ' + str(path))
    return json.loads(raw)


def check_measurement(review, capture):
    m = capture['measurement']
    require(review['trace'] == capture['directory']
            and capture['group'] == 'high', 'physical capture belongs to a different trial')
    for key, field in [('requests', 'requests'), ('complete_usage_requests', 'usage_requests_complete'),
                       ('fully_priced_requests', 'requests_fully_priced'), (TOKENS, 'logical_tokens_lower_bound'),
                       ('complete_logical_tokens', 'logical_tokens_complete'), (USD, 'tariff_lower_bound_usd'),
                       ('complete_tariff_usd', 'complete_tariff_usd')]:
        require(review['all_http'][key] == m[field], 'physical ledger / request audit mismatch: ' + key)
    requests = review['requests']
    gap = bool(m['missing_request_sequence_numbers'])
    for kind in ('all_http', 'generation', 'count_tokens', 'unknown'):
        chosen = requests if kind == 'all_http' else [q for q in requests if q['kind'] == kind]
        measured = review_inference.metrics(chosen, gap)
        if kind == 'unknown':
            require(len(chosen) == review['unknown_endpoint_requests'], 'unclassified endpoint count changed')
        else:
            require(measured == review[kind], 'request detail / endpoint summary mismatch: ' + kind)
    require(len(requests) == len({q['turn'] for q in requests})
            and all(q['kind'] in ('generation', 'count_tokens', 'unknown') for q in requests),
            'duplicate or unclassified request')


def point(row, review, capture, sources):
    require(all(row[k] == review[k] for k in COORDS) and row['status'] == review['primary_status']
            and row['artifacts']['receipt'] == review['receipt']
            and row['status'] in formal_report.CLOSED and row['status'] != 'stale', 'mismatched high-calibration outcome')
    cell = row['trial_id'] or '/'.join((Path(row['run']).name, row['product'], row['condition'], str(row['repeat'])))
    require(cell == capture['cell_id'], 'campaign cell identity differs from original run')
    check_measurement(review, capture)
    receipt = review['receipt']
    path = Path(receipt['path'])
    record = verified(path, receipt['sha256'])
    manifest = row['artifacts'].get('local_protocol') or {'path': row['manifest'], 'sha256': sources[row['manifest']]}
    rules = verified(Path(manifest['path']), manifest['sha256'])
    wall = next((rules[k] for k in ('wall_clock_cap', 'timeout_seconds') if k in rules), None)
    require(type(wall) is int and wall > 0, 'calibration has no verified deadline')
    measured = formal_usage.actor_timing(row, record, path.parent)
    if row['task'] == PYDANTIC:
        require(rules.get('instance') == PYDANTIC and rules.get('stage') == 'calibration'
                and record.get('task') == PYDANTIC and formal_usage.seconds(record.get('agent_seconds')),
                'Pydantic calibration lacks its original runner clock')
        measured.update(runner_actor_envelope_seconds=record['agent_seconds'], runner_actor_envelope_field='agent_seconds')
    # This frozen calibration export predates the formal report's additional clocks.
    timing = {key: measured[key] for key in ('submission', 'runner_actor_envelope_seconds',
                                              'runner_actor_envelope_field', 'native_actor_seconds') if key in measured}
    return {**{k: row[k] for k in COORDS}, 'cell_id': cell, 'status': row['status'], 'profile_review': review['profile_review'],
            'trace': review['trace'], 'receipt': receipt, 'manifest': manifest, 'wall_cap_seconds': wall,
            **timing, 'actual_billed_usd': row['actual_cost_usd'],
            'all_http': review['all_http'], 'generation': review['generation'], 'count_tokens': review['count_tokens'],
            'other_http': review_inference.metrics([q for q in review['requests'] if q['kind'] == 'unknown'],
                                                  bool(capture['measurement']['missing_request_sequence_numbers'])),
            'token_breakdown': capture['measurement']['token_breakdown']}


def stats(values):
    if not values:
        return {'n': 0, 'min': None, 'median': None, 'max': None}
    return dict(n=len(values), min=min(values), median=statistics.median(values), max=max(values))


def amounts(items, key):
    vals = [x[key] for x in items if x[key] is not None]
    return [Decimal(v) for v in vals] if key.endswith('usd') else vals


def summarize(rows, planned=None):
    http = [r['all_http'] for r in rows]
    result = dict(n=len(rows), planned=planned, statuses=dict(Counter(r['status'] for r in rows)),
                  native_seconds=stats([r['native_actor_seconds'] for r in rows if 'native_actor_seconds' in r]),
                  endpoint={})
    for name in ('all_http', 'generation', 'count_tokens', 'other_http'):
        parts = [r[name] for r in rows]
        requested = sum(a['requests'] for a in parts)
        item = dict(requests=requested, observed_seats=sum(a['requests'] > 0 for a in parts),
                    usage_complete_requests=sum(a['complete_usage_requests'] for a in parts),
                    fully_priced_requests=sum(a['fully_priced_requests'] for a in parts))
        for lower, complete in METRICS:
            low = amounts(parts, lower)
            full = amounts(parts, complete)
            item[lower] = sum(low) if low else (0 if not requested else None)
            item[complete] = sum(full) if len(full) == item['observed_seats'] else None
        result['endpoint'][name] = item
    for lower, complete in METRICS:
        seen = amounts(http, lower)
        full = amounts(http, complete)
        result[lower] = stats(seen)
        result[complete] = stats(full)
        if planned:
            # Unknown contributions have a nonnegative lower bound of zero, but are not observed samples.
            result['scenario_' + lower] = Decimal(sum(seen)) * planned / len(rows) if seen else None
            result['scenario_' + complete] = (Decimal(sum(full)) * planned / len(rows)
                                               if len(full) == len(rows) else None)
    return result


def validated_groups(rows, planned):
    groups = defaultdict(list)
    ids, traces = set(), set()
    for r in rows:
        key = r['track'], r['model'], r['product']
        require(r['cell_id'] not in ids and r['trace'] not in traces, 'reused trial or physical capture')
        ids.add(r['cell_id'])
        traces.add(r['trace'])
        groups[key].append(r)
    expected = {(t, m, p) for t in TRACKS for m in MODELS for p in NAMES}
    require(set(groups) == expected, 'unexpected high-calibration grid')
    for (track, model, product), members in groups.items():
        coords = {(r['task'], r['condition'], r['repeat']) for r in members}
        require(len(coords) == len(members) == CAL[track], 'incorrect high-calibration denominator')
        require(planned[track][model][product] == PLANNED[track], 'formal denominator changed')
        for peer in NAMES:
            require(coords == {(r['task'], r['condition'], r['repeat']) for r in groups[track, model, peer]},
                    'unmatched high-calibration task grid')
    return groups


def scenario(groups, field):
    values = [g['scenario_' + field] for g in groups]
    return sum(values) if all(v is not None for v in values) else None


def build():
    index = verified(INPUTS / 'index.json', INDEX_SHA)
    inputs = {k: verified(INPUTS / k, v) for k, v in index['sources'].items()}
    cal, inf, campaign = (inputs[s] for s in ('calibration.json', 'inference.json', 'campaign.json'))
    require(inf['scope'] == 'calibration_high' and inf['planned'] == 96
            and inf['source_sha256'] == index['sources']['calibration.json'], 'different calibration snapshots')
    require(inf['tariff_sha256'] == campaign['tariff']['sha256'], 'different tariff in request and campaign accounting')
    verified(Path(inf['tariff']), inf['tariff_sha256'])
    limits = []
    for path, digest in index['formal_plans'].items():
        plan = verified(Path(path), digest)
        limits.extend(plan[k] for k in ('timeout', 'timeout_seconds', 'actor_wall_seconds') if k in plan)
    require(Counter(limits) == Counter([3000, 900, 5400, 5400, 5400]), 'formal first-release time limits changed')
    high = cal['high']['cells']
    audits = {tuple(x[k] for k in COORDS): x for x in inf['trials']}
    physical = {x['directory']: x for x in campaign['physical_traces'] if x['group'] == 'high'}
    require(len(high) == len(audits) == len(physical) == len(inf['trials']) == 96
            and sum(x['group'] == 'high' for x in campaign['physical_traces']) == 96, 'incorrect archive population')
    points = []
    for r in high:
        review = audits[tuple(r[k] for k in COORDS)]
        points.append(point(r, review, physical[review['trace']], cal['sources']))
    grouped = validated_groups(points, index['formal_planned_per_cell'])
    require({(p['track'], p['wall_cap_seconds']) for p in points} ==
            {('swe', 3000), ('switch', 480), ('engineering', 900), ('engineering', 2700)},
            'calibration time limits changed')
    groups = [{'track': t, 'model': m, 'product': p, **summarize(grouped[t, m, p], PLANNED[t])}
              for t in TRACKS for m in MODELS for p in NAMES]
    by_track = {t: summarize([r for r in points if r['track'] == t], PLANNED[t] * 6) for t in TRACKS}
    total = summarize(points)
    for low, full in METRICS:
        require(Decimal(str(campaign['groups']['high'][low])) == Decimal(total['endpoint']['all_http'][low]),
                'campaign high subtotal differs from the 96 physical captures')
        total['scenario_' + low] = scenario(groups, low)
        total['scenario_' + full] = scenario(groups, full)
    return dict(input_index={'path': str(INPUTS / 'index.json'), 'sha256': INDEX_SHA},
                source_sha256=index['sources'], tariff={'path': inf['tariff'], 'sha256': inf['tariff_sha256']},
                calibration_snapshot_utc=inf['snapshot_time'], formal_plan_sha256=index['formal_plans'],
                groups=groups, by_track=by_track, total=total, points=points)


def display(value, *, money=False):
    if value is None:
        return '未知'
    if money:
        # Rounding a lower bound upward would overstate the evidence.
        return format(Decimal(value).quantize(Decimal('0.000001'), rounding=ROUND_FLOOR), 'f')
    return f'{value:,}' if int(value) == value else f'{value:,.1f}'


def spread(distribution, *, money=False):
    if not distribution['n']:
        return '未知'
    n = lambda v: display(distribution[v], money=money)
    return f"{n('median')} [{n('min')}, {n('max')}]"


def markdown(report):
    total = report['total']
    http = total['endpoint']['all_http']
    lines = ['# 96 席校准实耗与 900 席排期情景', '',
             f"校准快照 {report['calibration_snapshot_utc']}。两模型、三款产品的 96 次 high 运行共观测至少 "
             f"{display(http[TOKENS])} 个逻辑 token，按冻结网关价表估算至少 {display(http[USD], money=True)} 美元。"
             '计划中的 73.8M token 是排期算例。校准实际观测量已超过该算例的 2.65 倍。账户实付金额未知。', '',
             '## 按题型外推的排期情景', '',
             '在每个模型、产品、题型层内，将该层全部校准席的已观测用量之和除以校准席数，再乘正式计划席数。'
             '缺测请求的额外用量仍然未知。这个情景假设正式题与对应校准题的平均消耗相同，两组的题目和时限实际不同。'
             '正式运行最终可能高于或低于此数。', '',
             '| 题型 | 校准席 | 用量完整席 | 计价完整席 | 校准已观测 token | 校准已观测估价（美元） | 正式计划席 | 同校准混合的 token 情景 | 同校准混合的费用情景（美元） |',
             '|---|---:|---:|---:|---:|---:|---:|---:|---:|']
    for t, s in list(report['by_track'].items()) + [('all', total)]:
        source = s['endpoint']['all_http']
        lines.append(f"| {TRACKS.get(t, '合计')} | {s['n']} | {s['complete_logical_tokens']['n']} | "
                     f"{s['complete_tariff_usd']['n']} | {display(source[TOKENS])} | {display(source[USD], money=True)} | "
                     f"{s['planned'] or 900} | {display(s['scenario_' + TOKENS])} | {display(s['scenario_' + USD], money=True)} |")
    lines += ['', '工程层每种产品与模型只有两席，一席实现持久队列，限时 15 分钟，另一席升级 Pydantic，限时 45 分钟。'
              '正式工程使用另外六道题，每席 90 分钟。切换校准为 8 分钟、正式为 15 分钟，SWE 均为 50 分钟。'
              '增加 token 额度会否提高通过率需要各档独立的配对实测。本表来自同一主控 high 档的自然消耗。', '',
              '## 每种模型和产品的单席分布', '',
              '格式为中位数 [最小值, 最大值]。观测列使用每席可计量的 token 或估价，缺失请求使该席的数值成为下界。'
              '完整列只使用该指标可完整计量的席。超时和验收失败均保留。金额显示到六位小数并向下取整，逐席原始精度见 JSON。', '',
              '| 题型 | 模型 | 产品 | 样本 / 正式席 | token 完整 / 估价完整 | 各席观测 token | 完整席 token | 各席观测估价（美元） | 完整席估价（美元） |',
              '|---|---|---|---:|---:|---:|---:|---:|---:|']
    for g in report['groups']:
        lines.append(f"| {TRACKS[g['track']]} | {MODELS[g['model']]} | {NAMES[g['product']]} | {g['n']} / {g['planned']} | "
                     f"{g['complete_logical_tokens']['n']} / {g['complete_tariff_usd']['n']} | "
                     f"{spread(g[TOKENS])} | {spread(g['complete_logical_tokens'])} | "
                     f"{spread(g[USD], money=True)} | {spread(g['complete_tariff_usd'], money=True)} |")
    lines += ['', '按相同校准题型混合，每种产品和模型对应正式计划的 150 席。下表把三个题型各自的情景估算相加，'
              '同时列出单席原生交互耗时的中位数和时间可核的样本量。超时计入用量，原生回合耗时缺失时不以时限代填。', '',
              '| 模型 | 产品 | 正式 150 席的 token 情景 | 正式 150 席的估价情景（美元） | 仓库交互秒（n） | 切换交互秒（n） | 工程交互秒（n） |',
              '|---|---|---:|---:|---:|---:|---:|']
    for model, name in MODELS.items():
        for product, cli in NAMES.items():
            selected = [g for g in report['groups'] if (g['model'], g['product']) == (model, product)]
            times = {g['track']: g['native_seconds'] for g in selected}
            timing = ' | '.join(f"{times[t]['median']:.1f} ({times[t]['n']})" if times[t]['n'] else '未知 (0)' for t in TRACKS)
            lines.append(f"| {name} | {cli} | {display(scenario(selected, TOKENS))} | "
                         f"{display(scenario(selected, USD), money=True)} | {timing} |")
    lines += ['', '## 区分模型生成与计数请求', '',
              '| 端点 | 涉及席 | 请求数 | 用量完整请求 | 计价完整请求 | 观测 token | 观测估价（美元） |',
              '|---|---:|---:|---:|---:|---:|---:|']
    for kind, title in (('generation','模型生成'), ('count_tokens','token 计数'), ('other_http','其他'), ('all_http','全部 HTTP')):
        s = total['endpoint'][kind]
        lines.append(f"| {title} | {s['observed_seats']} | {s['requests']} | {s['usage_complete_requests']} | "
                     f"{s['fully_priced_requests']} | {display(s[TOKENS])} | {display(s[USD], money=True)} |")
    lines += ['', '校准账的 96 个原席均通过身份匹配，每份物理请求记录仅计一次。费用完整要求对应请求具备计价所需的'
              '模型身份、用量与费率。档位附录里复用的 high 席位已计入这 96 席。', '',
              '逐点 JSON 保存原收据及 SHA、计量轨迹路径、冻结时限、原判状态、生成和计数端点用量、可核原生交互秒数、'
              '未缓存输入、缓存读写、未分类输入及输出。缺少完整原生回合时计时为空。超时后未记录里程碑快照的试次，'
              '无法确定到限时刻已经交付的功能。', '',
              '在仓库根目录运行 `python3 -B evals/tools/calibration_budget.py` 可复核冻结输入和两份发布文件。'
              f' [逐席用量及各层投影]({JSON_PATH}) · [冻结来源索引]({INPUTS / "index.json"})'
              ' · [校准原始验收](three-way-calibration-live.md) · [整场去重成本账](three-way-campaign-usage.md)', '']
    return '\n'.join(lines)


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--publish', action='store_true', help='publish verified frozen data and Markdown')
    args = parser.parse_args()
    result = build()
    machine = json.dumps(result, ensure_ascii=False, indent=2, allow_nan=False, default=decimal_text) + '\n'
    report = markdown(result)
    for file, contents in ((JSON_PATH, machine), (MD_PATH, report)):
        if args.publish:
            formal_report.write(file, contents)
        else:
            require(file.read_text(encoding='utf-8') == contents, 'published report differs from evidence: ' + str(file))
    print('verified 96 high-calibration seats and the 900-seat planning scenario')
