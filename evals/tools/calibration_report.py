"""Reconcile the first-release high calibration and the durable-queue effort comparison."""
import argparse
from collections import Counter
from datetime import datetime, timezone
import hashlib
from itertools import product
import json
import os
from pathlib import Path
import time

from eval_manifest import trial_id
from swe_preparation import preparation_markdown, preparation_summary
from formal_report import (CLOSED, MODELS, PRODUCTS, Snapshot, cell, digest_file, guard, in_progress, link,
                           public_rows, receipt_status, require, swe_rows, write)
from probe_efforts import get_requests

EVALS = Path(__file__).resolve().parents[1]
SELECTION = EVALS / 'suites/swe-pro/selection.json'
CATALOG = EVALS / 'adapters/harbor/gateway_models.json'
SWE = 'swe-pro-six-high-suite-dec01'
PYDANTIC = 'pydantic__pydantic_v2.7.0_v2.7.1'
PUBLIC = 'evo-pydantic-high-cal-b'
DISPATCH = 'work-calibration-dispatch-dec01'
QUEUE = 'engineering-durable-queue-calibration-v1'
SWITCH = {
    'export-import': ('export-import', 'work-switch-export-import-v1'),
    'schema-update': ('schema', 'work-switch-schema-update-v2'),
    'recover-import': ('recover-import', 'work-switch-recover-import-v1'),
    'incident-research': ('incident-v2', 'work-switch-incident-research-v2'),
}
# This revision supersedes the incident v1 registered in the initial dispatcher.
INCIDENT_V2 = '4927e1948bdecc8846c1949ece049ab33d4cded97c51870cebe1f36731c644e1'
ROUTES = {MODELS[0]: 'deepseek', MODELS[1]: 'glm'}
LEVELS = ('low', 'high', 'ultra')
STATUS_LABELS = {
    'planned': '待派', 'running': '执行中', 'overdue': '运行超期', 'started_unconfirmed': '已派待回执',
    'awaiting_grade': '待验', 'passed': '通过', 'failed': '失败', 'timeout': '超时',
    'product_error': '产品报错', 'budget_exhausted': '预算耗尽', 'infra_error': '基础设施错误',
    'stale': '证据冲突', 'unverified': '待核实', 'missing': '缺证据',
}


def identity_key(row):
    return row['task'], row['model'], row['product'], row['condition'], row['repeat']


def matrix(rows):
    return {identity_key(row) for row in rows}


def supplied_rows(generated, expected, source, snapshot):
    """Map the specified cells even when an entire source vanishes, without admitting other trials."""
    try:
        records = list(generated) if snapshot.read(source) is not None else []
        require(matrix(records) <= matrix(expected) and len(records) == len(matrix(records)),
                'source contains duplicate or unexpected calibration identities')
    except (KeyError, TypeError, OSError, ValueError) as exc:
        for row in expected:
            row.update(status='stale', reason=str(exc), dispatched=False)
        return expected
    index = {identity_key(row): row for row in records}
    for fallback in expected:
        raw = index.get(identity_key(fallback))
        if raw is None:
            fallback.update(reason='no matching trial registration', dispatched=False)
            continue
        fallback.update(raw)
        fallback['dispatched'] = bool(raw['artifacts'].get('receipt') or raw['artifacts'].get('submission')
                                       or raw['status'] == 'started_unconfirmed')
        if raw['status'] == 'missing':
            # SWE-EVO creates its per-job directory at dispatch, before the first receipt.
            started = raw['track'] == 'engineering' and (Path(raw['run']) / raw['trial_id']).is_dir()
            fallback.update(status='started_unconfirmed' if started else 'planned', dispatched=started)
        elif raw['status'] == 'stale':
            artifacts = raw['artifacts']
            receipt = artifacts.get('receipt')
            grade_missing = raw['track'] == 'swe' and raw.get('raw_status') in ('completed','submitted') and (
                'grade' not in artifacts or 'patch' not in artifacts)
            if raw['track'] == 'engineering' and 'scored' in artifacts:
                scored = snapshot.read(Path(artifacts['scored']['path']))
                oracle = (scored.get('grade') or {}).get('report')
                grade_missing = (oracle and not Path(oracle).is_file()) or not (source.parent/raw['trial_id']/'candidate.patch').is_file()
            if receipt and grade_missing:
                fallback['status'] = 'missing'
    return expected


def verdict(grade):
    checks = (grade or {}).get('checks')
    require(type(grade.get('passed')) is bool and isinstance(checks, list) and checks
            and all(isinstance(check, dict) and type(check.get('passed')) is bool for check in checks)
            and all(check['passed'] for check in checks) == grade['passed'], 'invalid grader checks')
    return grade['passed']


def registered(plan, block, track, task, model, effort, count):
    require(not (plan or {}).get('read_error'), (plan or {}).get('read_error'))
    jobs = [j for j in (plan or {}).get('jobs', []) if j.get('id') == block]
    if not jobs:
        return False
    require(len(jobs) == 1 and [jobs[0].get(k) for k in ('track', 'task', 'model', 'level', 'cells')]
            == [track, task, model, effort, count], 'dispatcher registration differs from requested cell')
    return True


def read_plan(path, snapshot, sources):
    try:
        value = snapshot.read(path)
        sources[str(path)] = snapshot.sha(path)
        if value is not None:
            require(isinstance(value, dict), 'invalid plan object')
        return value
    except (OSError, ValueError) as exc:
        sources[str(path)] = digest_file(path) if path.is_file() else None
        return {'read_error': str(exc)}


def switch_block(runs, schedule, family, model, snap, plans, now):
    short, task = SWITCH[family]
    name = f'switch-{short}-{ROUTES[model]}-high-a'
    root = runs / name
    path = root / 'plan.json'
    plan = read_plan(path, snap, plans)
    incident = family == 'incident-research'
    for client, condition in product(PRODUCTS, ('serial', 'switch')):
        out = root / client / condition
        row = cell('switch', task, model, 1, condition, client, root, path, None)
        row.update(requested_effort='high', dispatched=out.is_dir())

        def read():
            require(not (plan or {}).get('read_error'), (plan or {}).get('read_error'))
            if incident:
                admitted = plan is not None
                expected_hash = INCIDENT_V2
            else:
                admitted = registered(schedule, name, 'switch', family, model, 'high', 6)
                expected_hash = (schedule or {}).get('suite_hashes', {}).get(family)
            if not admitted:
                row['reason'] = 'missing registered block or incident v2 plan'
                return
            if not plan:
                row['status'] = 'missing' if row['dispatched'] else 'planned'
                return
            require(plan['suite'] == 'work-switch-calibration' and plan['task'] == task
                    and plan['model'] == model and plan['reasoning_effort'] == 'high'
                    and plan['suite_sha256'] == expected_hash and plan['network'] == 'kiana-eval-actors'
                    and Counter((t['product'], t['condition']) for t in plan['trials'])
                    == Counter(product(PRODUCTS, ('serial', 'switch'))), 'switch plan identity mismatch')
            record = link(row, 'receipt', out/'receipt.json', snap)
            if record is None:
                row['status'] = 'started_unconfirmed' if row['dispatched'] else 'planned'
                return
            require(all(record[k] == row[k] for k in ('product', 'task', 'model', 'condition'))
                    and record['image'] == plan['image'] and record['wiretap_tag'] == f'{name}__{client}__{condition}',
                    'switch receipt identity mismatch')
            row.update(wiretap_tag=record['wiretap_tag'], actor_timeout_seconds=plan['timeout_seconds'])
            if record['status'] == 'running':
                in_progress(row, record.get('started_at'), plan['timeout_seconds'], now)
                return
            receipt_status(row, record)
            if row['status'] in ('passed', 'failed'):
                if record['status'] == 'checkpoint_failed':
                    require(record['reward'] == 0 and any(not verdict(t['checkpoint'])
                            for t in record['turns'] if t.get('checkpoint')), 'no rejected checkpoint')
                else:
                    if not record.get('final'):
                        row.update(status='missing', reason='terminal switch receipt lacks grader verdict')
                    else:
                        require(verdict(record['final']) == record['reward'], 'switch reward mismatch')
        guard(row, read)
        yield row


def usage(row, snap, trace_root, catalog):
    root, client, identity = Path(row['run']), row['product'], row['trial_id']
    trace = trace_root / (client + '__' + identity)
    report = link(row, 'usage', root/(identity + '.wiretap.json'), snap)
    requests = get_requests(trace)
    row.update(wiretap_trace=str(trace), request_count=len(requests), estimate_usd=None,
               observed_efforts=dict(Counter(str(r['effort']) for r in requests)))
    if requests:
        row['wire_profile_sha256'] = hashlib.sha256(json.dumps(requests, sort_keys=True).encode()).hexdigest()
        row['wire_effort_verified'] = all(r['model'] == row['model'] and r['effort'] == row['effective_effort']
                                          for r in requests)
        responses = [r for r in requests if 200 <= (r['http_status'] or 0) < 300]
        row['response_model_verified'] = bool(responses) and all(r['returned_model'] == row['model'] for r in responses)
    if not report:
        return
    require(Path(report['trial_dir']).resolve() == trace.resolve(), 'usage belongs to a different run')
    totals, coverage = report['totals'], report['usage_coverage']
    row.update(token_totals=totals, usage_coverage=coverage)
    if not (len(requests) > 0 and coverage['requests'] == coverage['complete'] == totals['turns'] == len(requests)
            and totals['unclassified_input_tokens'] == 0 and row.get('response_model_verified')
            and totals.get('logical_tokens') is not None):
        return
    tariff = catalog[row['model']]['tariffUsdPerMillion']
    components = [('input_tokens', 'input'), ('output_tokens', 'output'), ('cache_read_tokens', 'cacheRead'),
                  ('cache_write_tokens', 'cacheWrite')]
    if any(totals[t] and k not in tariff for t, k in components):
        return
    require(all(type(totals[t]) is int and totals[t] >= 0 for t, k in components), 'invalid usage counters')
    row['estimate_usd'] = round(sum(totals[t] * tariff.get(k, 0) for t, k in components) / 1e6, 9)


def queue_block(runs, schedule, model, effort, snap, plans, trace_root, catalog):
    name = f'queue-{ROUTES[model]}-{effort}-cal-a'
    root = runs / name
    path = root / 'manifest.json'
    manifest = read_plan(path, snap, plans)
    for client in PRODUCTS:
        trial = dict(suite='engineering-calibration', task=QUEUE, product=client, condition='product-work', repeat=1)
        identity = trial_id(name, trial)
        row = cell('engineering', QUEUE, model, 1, 'product-work', client, root, path, identity)
        out = root / identity
        row.update(requested_effort=effort, effective_effort=catalog[model]['ultraEffort'] if effort == 'ultra' else effort,
                   dispatched=out.is_dir() or (root/(identity + '.json')).is_file(), estimate_usd=None)

        def read():
            require(not (manifest or {}).get('read_error'), (manifest or {}).get('read_error'))
            if not registered(schedule, name, 'engineering', 'durable-queue', model, effort, 3):
                row['reason'] = 'missing durable-queue registration'
                return
            if not manifest:
                row['status'] = 'missing' if row['dispatched'] else 'planned'
                return
            plan = manifest['plan']
            require(manifest['model'] == model and manifest['reasoning_effort'] == effort
                    and manifest['effective_effort'] == row['effective_effort'] and plan['run_id'] == name
                    and manifest['suite_sha256'] == schedule['suite_hashes']['durable-queue']
                    and manifest['profile_sha256'] == snap.sha(CATALOG) and manifest['network'] == 'kiana-eval-actors'
                    and len(plan['trials']) == len(PRODUCTS)
                    and {**trial, 'trial_id': identity} in plan['trials'], 'durable-queue frozen identity mismatch')
            record = link(row, 'receipt', root/(identity + '.json'), snap)
            if not record:
                row['status'] = 'started_unconfirmed' if row['dispatched'] else 'planned'
                return
            require(record['trial_id'] == identity and record['attempt'] == 1, 'queue receipt identity mismatch')
            receipt_status(row, record)
            row['elapsed_seconds'] = record.get('elapsed_seconds')
            grade_path = out/'external_grade.json'
            grade = link(row, 'grade', grade_path, snap)
            if not grade and row['status'] in ('passed', 'failed'):
                row.update(status='missing', reason='terminal queue receipt lacks independent grade')
            if grade:
                require(record.get('evidence') == str(grade_path)
                        and verdict(grade) == record['reward'], 'queue independent grade mismatch')
                row['independent_grade_passed'] = grade['passed']
        guard(row, read)
        if manifest and row['dispatched']:
            try:
                usage(row, snap, trace_root, catalog)
                if row.get('wire_effort_verified') is False:
                    row.update(status='stale', reason='wire request model or effort differs from frozen trial')
            except (OSError, ValueError, KeyError, TypeError) as exc:
                row.update(usage_error=str(exc), estimate_usd=None)
        yield row


def summary(rows):
    counts = Counter(r['status'] for r in rows)
    return dict(cells=len(rows), dispatched=sum(r['dispatched'] for r in rows),
                planned_only=counts['planned'], passed=counts['passed'], failed=counts['failed'],
                timeout=counts['timeout'], awaiting_grade=counts['awaiting_grade'], missing=counts['missing'],
                by_status=dict(sorted(counts.items())))


def build(runs, trace_root):
    snap = Snapshot()
    selection, catalog = snap.read(SELECTION), snap.read(CATALOG)
    dispatch_path = runs / DISPATCH / 'plan.json'
    plans = {str(p): snap.sha(p) for p in (SELECTION, CATALOG)}
    schedule = read_plan(dispatch_path, snap, plans)
    now = time.time()
    swe_root = runs/SWE
    tasks = [t['id'] for t in selection['tasks'] if t['split'] == 'calibration']
    require(len(tasks) == len(set(tasks)) == 6, 'expected six unique SWE calibration instances')
    swe = supplied_rows(swe_rows(swe_root, snap, plans, suite='swe-pro-v2-calibration', wiretap_root=trace_root),
                        [cell('swe', t, m, 1, 'single', p, swe_root, swe_root/'protocol.json', None)
                         for t, m, p in product(tasks, MODELS, PRODUCTS)], swe_root/'protocol.json', snap)
    public_root = runs/PUBLIC
    public = supplied_rows(public_rows(public_root, snap, plans, now, stage='calibration', expected_instance=PYDANTIC),
                           [cell('engineering', PYDANTIC, m, 1, 'project', p, public_root, public_root/'plan.json', None)
                            for m, p in product(MODELS, PRODUCTS)], public_root/'plan.json', snap)
    for row in swe + public:
        row['requested_effort'] = 'high'
    switch = [r for family, model in product(SWITCH, MODELS)
              for r in switch_block(runs, schedule, family, model, snap, plans, now)]
    efforts = [r for level, model in product(LEVELS, MODELS)
               for r in queue_block(runs, schedule, model, level, snap, plans, trace_root, catalog)]
    high = swe + switch + public + [r for r in efforts if r['requested_effort'] == 'high']
    require(len(high) == len(matrix(high)) == 96 and len(efforts) == 18, 'invalid calibration dimensions')
    grouped = {t: summary([r for r in high if r['track'] == t]) for t in ('swe','switch','engineering')}
    require([g['cells'] for g in grouped.values()] == [36,48,12], 'incorrect track allocations')
    return {
        'schema_version': 1, 'generated_at': datetime.now(timezone.utc).isoformat(),
        'sources': plans, 'source_runs_root': str(runs), 'trace_root': str(trace_root),
        'incident_revision': {'selected': 'work-switch-incident-research-v2', 'suite_sha256': INCIDENT_V2,
                              'superseded': 'work-switch-incident-research-v1'},
        'high': {'summary': summary(high), 'by_track': grouped, 'cells': high, 'swe_preparation':preparation_summary(swe)},
        'durable_queue_efforts': {
            'shared_high_cells': 6, 'tariff_usd_per_million': {m: catalog[m]['tariffUsdPerMillion'] for m in MODELS},
            'summary': summary(efforts), 'cells': efforts},
    }


def high_comparison(cells):
    allocations = {'swe':6, 'switch':8, 'engineering':2}
    require(len(cells)==len(matrix(cells))==96, 'expected 96 distinct high calibration identities')
    rows = []
    names = {'kiana':'Kiana', 'codex':'Codex CLI', 'claude-code':'Claude Code'}
    for model, client in product(MODELS, PRODUCTS):
        group = [r for r in cells if r['model']==model and r['product']==client]
        require(Counter(r['track'] for r in group)==allocations, 'wrong per-product calibration allocation')
        passed = Counter(r['track'] for r in group if r['status']=='passed')
        incomplete = sum(r['status'] not in CLOSED for r in group)
        fractions = [f"{passed[k]}/{n}" for k,n in allocations.items()]
        rows.append('| '+' | '.join([model.split('/')[-1], names[client], *fractions,
                                      f"{sum(passed.values())}/{len(group)}", str(incomplete)])+' |')
    return rows


def md(result, json_path, markdown_path=None):
    high, effort = result['high'], result['durable_queue_efforts']
    lines = ['# High 校准对账', '', f"快照时间 {result['generated_at']}。校准共 96 格，每个产品和模型组合 16 格。"
             '切换使用 incident v2，旧版结果保留在原运行目录。', '',
             '| 轨道 | 计划总数 | 有派发证据 | 待派 | 通过 | 失败 | 超时 | 待验 | 缺证据 | 其余状态 |',
             '|---|---:|---:|---:|---:|---:|---:|---:|---:|---|']
    common = {'planned','passed','failed','timeout','awaiting_grade','missing'}
    for label, key in [('仓库编程','swe'),('工作切换','switch'),('工程','engineering'),('合计',None)]:
        s = high['by_track'][key] if key else high['summary']
        rest = '、'.join(f'{STATUS_LABELS.get(k,k)} {v}' for k,v in s['by_status'].items() if k not in common)
        lines.append(f"| {label} | {s['cells']} | {s['dispatched']} | {s['planned_only']} | {s['passed']} | "
                     f"{s['failed']} | {s['timeout']} | {s['awaiting_grade']} | {s['missing']} | {rest or '—'} |")
    logs = EVALS.parent/'target/kiana-eval-reports'
    target_dir = Path(markdown_path).resolve().parent if markdown_path else logs
    inference = os.path.relpath(logs/'three-way-calibration-inference-review.md',target_dir)
    lines.extend(['', '“有派发证据”是累积数，要求单格运行目录、提交或原始回执。各状态列互斥。'
                  '“待派”已有计划，“待验”已有提交，“缺证据”表示缺少对应登记、运行清单或终态所需的工件。', '',
                  '## 同一模型下的三方按时通过数', '',
                  '| 网关模型 | 产品 | SWE 通过/计划 | 切换通过/计划 | 工程通过/计划 | 合计通过/计划 | 未终态 |',
                  '|---|---|---:|---:|---:|---:|---:|', *high_comparison(high['cells']), '',
                  '按时通过取冻结校准账本中的 passed。每组固定 16 席，包含 6 个 SWE 仓库修复、'
                  '4 道切换题各两种顺序，以及持久队列和 Pydantic 升级各 1 席。'
                  '待验、执行中和缺证等席位保留在计划分母。待核实属于已收终态，尚无通过判定。'
                  f'[逐生成请求的独立模型与推理档位复核]({inference})', '',
                  '## 持久队列真实负载的推理档位与成本', '',
                  '共 18 格，其中 high 的 6 格已计入上表。模型有效档位以网关实际请求中的 effort 核验。'
                  '费率估算要求所有请求的用量分类完整、返回模型核实且有对应单价。实付金额仅取有计费依据的金额。', '',
                  '| 模型 | 产品 | 请求档位 | 实测档位（请求数） | 结果 | 已计量/请求 | 逻辑 tokens | 墙钟秒 | 估算 USD | 实付 USD |',
                  '|---|---|---|---|---|---:|---:|---:|---:|---:|'])
    for r in effort['cells']:
        observed = ', '.join(f'{k} ({n})' for k,n in r.get('observed_efforts', {}).items()) or '—'
        tokens = r.get('token_totals',{}).get('logical_tokens_observed')
        measured = (r.get('usage_coverage') or {}).get('complete', 0)
        covered = f"{measured}/{r['request_count']}" if r.get('request_count') else '—'
        elapsed, estimate, billed = r.get('elapsed_seconds'), r.get('estimate_usd'), r.get('actual_cost_usd')
        lines.append('| ' + ' | '.join([r['model'].split('/')[-1], r['product'], r['requested_effort'], observed,
                    STATUS_LABELS.get(r['status'],r['status']), covered, str(tokens) if tokens is not None else '—',
                    f'{elapsed:.1f}' if elapsed is not None else '—', f'{estimate:.6f}' if estimate is not None else '—',
                    f'{billed:.6f}' if billed is not None else '—']) + ' |')
    lines.extend(preparation_markdown(high.get('swe_preparation',[])))
    lines.extend(['', f'逐格证据路径、SHA-256、冻结配置、覆盖率与独立验收结果见[机器可读快照]({json_path})。', ''])
    return '\n'.join(lines)


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument('--runs', type=Path, default=Path('/data/kiana-evals/runs'))
    p.add_argument('--wiretap-root', type=Path, default=Path('/data/kiana-evals/wiretap/isolated-actors-dec01'))
    p.add_argument('--json', type=Path, required=True)
    p.add_argument('--markdown', type=Path, required=True)
    args = p.parse_args()
    runs, trace = args.runs.resolve(), args.wiretap_root.resolve()
    paths = (args.json.resolve(), args.markdown.resolve())
    require(len(set(paths)) == 2, 'separate JSON and Markdown output paths required')
    result = build(runs, trace)
    protected = {Path(r['run']).resolve() for r in result['high']['cells'] + result['durable_queue_efforts']['cells']}
    external_dirs = {Path(a['path']).resolve().parent for row in result['high']['cells']
                     for a in row['artifacts'].values()}
    protected.update([trace, runs/DISPATCH, EVALS/'suites', EVALS/'adapters', *external_dirs])
    require(all(not p.is_relative_to(directory) for p in paths for directory in protected), 'output overlaps input evidence')
    write(paths[0], json.dumps(result, indent=2, ensure_ascii=False) + '\n')
    write(paths[1], md(result, paths[0], paths[1]))
    print(json.dumps(result['high']['summary'], ensure_ascii=False))


if __name__ == '__main__':
    main()
