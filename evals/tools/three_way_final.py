"""Publish the sealed 900-cell product comparison and the separate 360-cell Kiana Work study."""
import argparse
import ast
from collections import Counter
import ctypes
import errno
import hashlib
import io
import json
import os
from pathlib import Path
import sys
from tempfile import TemporaryDirectory
import zipfile

import compare_formal
import formal_report
import formal_usage
import seal_formal
from three_way_summary import measured

import analyze as ablation  # seal_formal adds the registered ablation suite to the import path

SCHEMA = 'kiana-three-way-final-v1'
REGISTRATION = seal_formal.ABLATION / 'registration.json'
LOGS = Path(__file__).resolve().parents[2] / 'target/kiana-eval-reports'
SUPPLEMENTS = {
    '三方联通、配置与评测日志': '2026-12-01-three-way-eval.md',
    '校准任务与独立分母': 'three-way-calibration-live.md',
    'DeepSeek、GLM 的 low / high / Ultra 请求档位与实测映射': 'three-way-effort-inference-review.md',
    '分档同题结果与推理用量': 'three-way-pydantic-effort.md',
    '切换任务逐题三轮和场景解释': 'three-way-work-families.md',
    '六个工程的交付终点': 'three-way-engineering-final.md',
    '四个保留工程的逐项验收': 'three-way-heldout-delivery-claims.md',
    '两个公开工程的逐项验收': 'three-way-public-delivery-final.md',
    'SWE 原始逐题结果与评分证据': 'three-way-swe-results.md',
}


def require(condition, message):
    if not condition:
        raise ValueError(message)


def encoded(obj):
    return (json.dumps(obj, ensure_ascii=False, allow_nan=False, sort_keys=True, indent=2) + '\n').encode()


def sha(raw):
    return hashlib.sha256(raw).hexdigest()


def source(path):
    require(path.is_file() and not path.is_symlink(), f'missing or linked original: {path}')
    return dict(path=str(path), sha256=seal_formal.primary_gate.sha(path))


def checked_sources(refs):
    seen = {}
    for ref in refs:
        path = Path(ref['path'])
        if path not in seen:
            seen[path] = source(path)['sha256']
        require(seen[path] == ref['sha256'], f'original evidence digest changed: {path}')


def pending(stage, **counts):
    return dict(status='pending', awaiting=stage, **counts)


def check_registration(registration, primary, analysis, validated):
    registered = registration['ledger']['trials']
    primary_ids = seal_formal.primary_gate.indexed(primary)
    rows = {r['trial_id']:r for r in analysis['trials']}
    require(len(registered) == len(rows) == len(analysis['trials']) == 360 and
            len({c['trial_id'] for c in registered}) == 360 and
            Counter(c['track'] for c in registered) == {'switch':288, 'engineering':72},
            'missing or duplicate Work identities')
    require(set(rows).isdisjoint(primary_ids), 'original and counterfactual identities overlap')
    protocol = analysis['execution_protocol']
    require(analysis['registration']['sha256'] == ablation.PIN and protocol and
            protocol['primary_seal_sha256'] == validated['seal_sha256'] and
            protocol['sealed_primary'] == dict(path=validated['ledger_path'], sha256=validated['ledger_sha256']),
            'Work execution belongs to a different primary seal')
    frozen, _ = ablation.doc(Path(protocol['ref']['path']),protocol['ref']['sha256'])
    require(all(frozen['primary'].get(k)==v for k,v in validated.items()),
            'frozen execution differs from verified primary dispositions or ledger')
    refs = [analysis['registration'], protocol['ref'], protocol['sealed_primary']]
    for cell in registered:
        row = rows.get(cell['trial_id'])
        paired = primary_ids.get(cell['primary_trial_id'])
        require(row and ablation.same_cell(row, cell) and paired and
                all(paired[k] == cell[k] for k in ('track','task','model','product','repeat'))
                and paired['condition'] == (cell['condition'] if cell['track']=='switch' else 'project'),
                'Work identity differs from its original registration or paired primary')
        require(not row['issues'] and row['claimed'] and {'dispatch','receipt','observation'} <= row['sources'].keys(),
                f"Work receipt or evidence failed verification: {cell['trial_id']}")
        require(all(row[k] is None or type(row[k]) is bool for k in ablation.ENDPOINTS),
                'unexpected Work endpoint')
        tokens = row['complete_generation_tokens']
        require(tokens is None or type(tokens) is int and tokens >= 0, 'invalid Work generation token observation')
        refs.extend(row['sources'].values())
    require(analysis['claimed'] == analysis['terminal_receipts'] == analysis['planned'] == 360,
            'Work terminal denominator differs')
    checked_sources(refs)


def bound_usage(ledger, usage):
    fields = ('track','task','model','product','condition','repeat','status')
    expected = {r['trial_id']:r for r in ledger['trials'] if r['status'] in formal_report.CLOSED}
    meters = usage['trials']
    require(len(meters) == len(expected) and {r['trial_id'] for r in meters} == expected.keys(),
            'metered terminal identities differ from sealed primary')
    for item in meters:
        row = expected[item['trial_id']]
        issue = item.get('evidence_issue','')
        require('changed' not in issue and not issue.startswith('source receipt missing since snapshot'),
                'metering original changed during verification')
        require(all(item[k] == row[k] for k in fields) and item.get('receipt') ==
                (None if row['status']=='stale' else row['artifacts'].get('receipt')),
                'metered identity, status or receipt differs')
    require(usage['total']['terminal'] == len(meters) and usage['total']['planned'] == len(ledger['trials']) == 900,
            'wrong metering denominator')


def capture_hashes(directory):
    require(directory.is_dir() and not directory.is_symlink(), 'missing or redirected physical capture')
    return {p.name:source(p)['sha256'] for p in sorted(directory.iterdir()) if formal_usage.cost.TURN.fullmatch(p.name)}


def capture_summary(files):
    return dict(capture_files=len(files),capture_manifest_sha256=sha(encoded(sorted(files.items()))))


class CheckedFile:
    def __init__(self, path, digest):
        self.path = path
        self.name = path.name
        self.digest = digest

    def exists(self):
        return self.digest is not None

    def is_file(self):
        return self.exists()

    def read_bytes(self):
        if self.digest is None:
            raise FileNotFoundError(self.path)
        try:
            if self.path.is_symlink():
                raise RuntimeError('metered source was redirected')
            raw = self.path.read_bytes()
        except OSError as exc:
            raise RuntimeError('metered source disappeared during read') from exc
        if sha(raw) != self.digest:
            # The wire JSON parser handles malformed payloads. Integrity failures must reach the publisher.
            raise RuntimeError('capture bytes changed during metering')
        return raw


class CheckedCapture:
    """File membership is frozen for one trial. Every byte string passed to the tariff parser is hash-checked."""
    def __init__(self, directory, files):
        self.directory = directory
        self.name = directory.name
        self.files = files

    def iterdir(self):
        return (self / name for name in self.files)

    def is_dir(self):
        return True

    def resolve(self):
        return self.directory

    def __truediv__(self, name):
        return CheckedFile(self.directory/name, self.files.get(name))


class FinalMeter:
    def __init__(self):
        self.originals = {}

    def __call__(self, directory, profiles):
        files = capture_hashes(directory)
        self.originals[directory] = capture_summary(files)
        return formal_usage.analyze_trace(CheckedCapture(directory,files),profiles)


def trace_index(usage, wire_root, meter):
    result = []
    for row in usage['trials']:
        entry = dict(trial_id=row['trial_id'], receipt_sha256=(row.get('receipt') or {}).get('sha256'),
                     trace=row.get('trace'), evidence_issue=row.get('evidence_issue'))
        result.append(entry)
        if not entry['trace']:
            continue
        path = Path(entry['trace'])
        require(path.parent == wire_root and not path.is_symlink(), 'metered capture outside frozen wiretap')
        if path in meter.originals:
            expected = meter.originals[path]
            require(capture_summary(capture_hashes(path)) == expected, 'capture bytes changed after metering')
            entry.update(expected)
        else:
            require(not path.exists() and row.get('evidence_issue'), 'bound capture lacks original measurement')
    return result


def summarize_cost(total):
    # Aggregate completeness from formal_usage concerns the terminal rows it could include.
    # A technically excluded seat can have no terminal meter at all.
    complete = total['terminal'] == total['planned']
    return {k:total[k] if complete or k not in ('logical_tokens_complete','complete_tariff_usd','actual_billed_usd') else None
            for k in ('planned','terminal','trials_with_trace','trials_with_complete_usage','trials_with_complete_tariff',
                      'trials_with_actual_billed','logical_tokens_lower_bound','logical_tokens_complete',
                      'tariff_lower_bound_usd','complete_tariff_usd','actual_billed_usd')}


def analysis_bundle():
    # Include nested/conditional imports too, e.g. public-grader exception handling and
    # engineering_results.DIMENSIONS in the registered Work analyzer. Never enumerate run directories.
    repo = Path(__file__).resolve().parents[2]
    evals = repo/'evals'
    roots = (evals/'tools',seal_formal.ABLATION,evals/'suites/swe-pro')
    todo = [Path(__file__).resolve(),evals/'suites/engineering/swe-evo/verify.py']
    code = {}
    while todo:
        path = todo.pop()
        name = path.relative_to(repo).as_posix()
        if name in code:
            continue
        require(path.is_file() and not path.is_symlink(), f'invalid local analysis source: {name}')
        raw = path.read_bytes()
        code[name] = raw
        for node in ast.walk(ast.parse(raw,filename=name)):
            imports = []
            if isinstance(node,ast.Import):
                imports = [alias.name for alias in node.names]
            elif isinstance(node,ast.ImportFrom) and node.module:
                imports = [node.module]
            for module in imports:
                filename = module.replace('.','/')+'.py'
                local = next((d/filename for d in (path.parent,*roots) if (d/filename).is_file()),None)
                if local:
                    todo.append(local)
    # On Python 3.10 the official public verifier imports the external toml package.
    # Retain the exact implementation selected by the running verifier, including its license header.
    try:
        import tomllib as toml
    except ImportError:
        import toml
    toml_info = dict(module=toml.__name__,version=getattr(toml,'__version__',None))
    if toml.__name__=='toml':
        package = Path(toml.__file__).resolve().parent
        for path in sorted(package.glob('*.py')):
            code['vendor/toml/'+path.name] = path.read_bytes()
        license_file = package/'COPYRIGHT'
        if not license_file.is_file():
            license_file = Path('/usr/share/doc/python3-toml/copyright')
        if license_file.is_file():
            code['vendor/toml/COPYRIGHT'] = license_file.read_bytes()
    manifest = dict(python=sys.version,external_toml=toml_info,files={name:sha(raw) for name,raw in sorted(code.items())})
    code['sources.json'] = encoded(manifest)
    code['README.txt'] = (
        'This archive contains the analysis import closure and SWE-EVO verifier referenced by hash. '
        'sources.json lists SHA-256 over exact source bytes. ZIP timestamps and order are fixed.\n'
        'To recompute, restore the evals/ tree at the original checkout path, copy the separate '
        'work-registration.json to evals/suites/engineering/heldout/ablation/registration.json and '
        'tariff.json to evals/adapters/harbor/gateway_models.json. Keep the original data-root, '
        'registered datasets, sealed 900 ledger, protocol, receipts, traces and any other external paths '
        'named by the seals available at their original paths. On Python 3.10 place the included vendor/ '
        'directory on PYTHONPATH for the recorded toml parser. Use the Python version in sources.json.\n'
        'Run python3 -B evals/tools/three_way_final.py --data-root /data/kiana-evals. This verifies an existing '
        'package, or checks readiness. To publish an absent package, add --publish. No model or actor is called.\n'
    ).encode()
    buffer = io.BytesIO()
    with zipfile.ZipFile(buffer,'w') as archive:
        for name, raw in sorted(code.items()):
            info = zipfile.ZipInfo(name,date_time=(1980,1,1,0,0,0))
            info.create_system=3
            info.external_attr=0o100400 << 16
            archive.writestr(info,raw,compress_type=zipfile.ZIP_DEFLATED,compresslevel=6)
    return manifest,buffer.getvalue()


def collect(data):
    reports = data/'reports'
    folder = reports/'formal-900-sealed'
    seal = folder/'seal.json'
    if not seal.is_file():
        require(not os.path.lexists(folder), 'existing primary seal directory has no valid seal')
        return pending('formal-900-sealed/seal.json'), None
    registered, reg_ref = ablation.doc(REGISTRATION, ablation.PIN)
    work_root = data/registered['result_root']
    receipts = [work_root/c['result_dir']/'receipt.json' for c in registered['ledger']['trials']]
    count = sum(p.is_file() for p in receipts)
    if count < 360:
        return pending('registered_work_receipts', primary_seal_present=True, ablation_receipts_present=count,
                       ablation_trials=360), None

    code_manifest, code_archive = analysis_bundle()
    seal_ref = source(seal)
    validated = seal_formal.verify(folder, seal_formal.rebuild(data))
    require(seal_ref['sha256'] == validated['seal_sha256'], 'primary seal changed during verification')
    ledger_path = Path(validated['ledger_path'])
    ledger, ledger_ref = ablation.doc(ledger_path, validated['ledger_sha256'])
    paired = compare_formal.compare(ledger)
    work = ablation.build(data, REGISTRATION)
    check_registration(registered, ledger, work, validated)

    wire = data/'wiretap/isolated-actors-dec01'
    tariff = formal_usage.cost.DEFAULT_TARIFF
    tariff_bytes = tariff.read_bytes()
    cache = {}  # Recompute once from original captures, independent of the rolling report and cache.
    meter = FinalMeter()
    usage = formal_usage.build(ledger, wire, tariff, cache, trace_meter=meter)
    bound_usage(ledger, usage)
    require(usage['tariff_sha256'] == sha(tariff_bytes), 'tariff changed during final metering')
    trace_sources = trace_index(usage, wire, meter)
    check_registration(registered, ledger, work, validated)
    checked_sources([seal_ref, ledger_ref, reg_ref, work['execution_protocol']['ref']])
    refs = dict(primary_seal=seal_ref, primary_ledger=ledger_ref, work_registration=reg_ref,
                work_execution=work['execution_protocol']['ref'],
                analysis_archive=dict(path='analysis-source.zip',sha256=sha(code_archive)), tariff=dict(path=str(tariff),sha256=sha(tariff_bytes)))
    # Keep stable derived results. The analyzer's wall clock measures the read, not a change to the study.
    del work['snapshot_utc']
    work_rows = work['trials']
    work['verified_generation_tokens'] = {
        'trials_with_complete_generation_tokens':sum(type(r['complete_generation_tokens']) is int for r in work_rows),
        'known_tokens_lower_bound':formal_usage.count_sum(work_rows,'complete_generation_tokens'),
        'planned':360, 'actual_billed_usd':work['actual_billed_usd']}
    paired['source'] = ledger_ref
    usage.update(source_report=ledger_ref['path'], source_report_sha256=ledger_ref['sha256'])
    usage['complete_over_all_planned'] = summarize_cost(usage['total'])
    for group in usage['groups']:
        group['complete_over_all_planned'] = summarize_cost(group)
    total = ledger['total']
    statuses = Counter(r['status'] for r in ledger['trials'])
    require(total['by_status'] == dict(statuses) and total['passed'] == statuses['passed'],
            'sealed primary totals differ from rows')
    # A technical exclusion is a reviewed disposition, separate from the raw status in the ledger.
    seal_doc, _ = ablation.doc(seal,seal_ref['sha256'])
    exclusions = {}
    for ref in seal_doc['exclusions']:
        decision, path = seal_formal.primary_gate.read_ref(ref,folder)
        for tid in decision['trial_ids']:
            exclusions[tid] = dict(path=str(path),sha256=ref['sha256'])
    require(len(exclusions)==validated['dispositions'].get('technically_excluded',0),'technical exclusion count changed')
    summary = dict(schema=SCHEMA, primary_trials=900, ablation_trials=360, primary_dispositions=validated['dispositions'],
                   undecidable_primary_trials=sum(v for k,v in statuses.items() if k not in formal_report.DECIDED),
                   technical_exclusions=exclusions, primary_sealed_at=validated['sealed_at'], primary_meter=summarize_cost(usage['total']),
                   work_meter=work['verified_generation_tokens'], sources=refs)
    require(analysis_bundle()[0]==code_manifest, 'analysis source changed during final computation')
    registration_bytes = REGISTRATION.read_bytes()
    require(sha(registration_bytes)==reg_ref['sha256'], 'registered Work plan changed during final computation')
    artifacts = {'analysis-source.zip':code_archive,'work-registration.json':registration_bytes,
                 'summary.json':encoded(summary), 'primary-paired.json':encoded(paired), 'primary-usage.json':encoded(usage),
                 'primary-paired.md':paired_detail(ledger,paired,exclusions).encode(),
                 'primary-usage.md':usage_detail(ledger,usage,exclusions).encode(),
                 'primary-capture-index.json':encoded(trace_sources), 'tariff.json':tariff_bytes,
                 'work-analysis.json':encoded(work), 'report.md':render(summary, paired, work).encode()}
    return summary, artifacts


def pct(value):
    return '未知' if value is None else f'{value*100:+.1f}'


def interval(row):
    bounds = row['paired_bootstrap_95']
    return '未知' if bounds is None else ' 至 '.join(pct(v) for v in bounds)


def task_ledger(ledger):
    grouped = {}
    for row in ledger['trials']:
        key = row['track'],row['model'],row['condition'],row['task']
        grouped.setdefault(key,{}).setdefault(row['product'],[]).append(row)
    for products in grouped.values():
        for rows in products.values():
            rows.sort(key=lambda r:r['repeat'])
    return grouped


def task_label(task):
    return task.replace('|',r'\|')


def paired_detail(ledger, paired, exclusions):
    states = {'passed':'通过','failed':'未通过','timeout':'超时','product_error':'产品错误',
              'budget_exhausted':'预算耗尽','infra_error':'基础设施错误','unverified':'不可判'}
    groups = task_ledger(ledger)
    lines = [compare_formal.markdown(paired).rstrip(),'', '## 全部任务逐轮对照', '',
             f'下表覆盖全部 900 个原始席位。按封存复核决定标记技术排除 {len(exclusions)} 席。'
             '每家按原始重复编号依次列出状态。每个配对格表示左侧相对右侧在本题的结果。'
             '只有双方预定轮次全部可判时才判胜、平、负。技术排除和其他不可判席位均保留在原计划分母内。', '',
             '[封存配对数据](primary-paired.json) · [技术排除决定的原件与摘要](summary.json)']
    for s in paired['strata']:
        dimensions = s['track'],s['model'],s['condition']
        lines += ['', f"### {formal_report.LABELS[s['track']]} · {s['model'].split('/')[-1]} · {s['condition']}", '',
                  '| 任务 | Kiana | Codex CLI | Claude Code | Kiana / Codex | Kiana / Claude | Codex / Claude |',
                  '|---|---|---|---|---|---|---|']
        pairs = {(p['left'],p['right']):{r['task']:r for r in p['task_rows']} for p in s['comparisons']}
        for task in sorted(k[3] for k in groups if k[:3]==dimensions):
            products = groups[(*dimensions,task)]
            outcomes = ['、'.join('技术排除' if r['trial_id'] in exclusions else states.get(r['status'],'不可判')
                                 for r in products[name]) for name in formal_report.PRODUCTS]
            results = []
            for pair in (('kiana','codex'),('kiana','claude-code'),('codex','claude-code')):
                r = pairs[pair][task]
                results.append({1:'胜',0:'平',-1:'负'}[r['direction']] if r['complete'] else '不可判')
            lines.append('| '+' | '.join([task_label(task),*outcomes,*results])+' |')
    return '\n'.join(lines)+'\n'


def usage_detail(ledger, usage, exclusions):
    # The reusable renderer reports complete values among measured terminal rows. Suppress those
    # columns where a technical exclusion leaves any planned seat without a terminal meter.
    rows = []
    for g in usage['groups']:
        scope = g['complete_over_all_planned']
        rows.append({**g,'complete_tariff_usd':scope['complete_tariff_usd'],
                     'complete_tariff_per_success_usd':formal_usage.per_success(scope['complete_tariff_usd'],g['passed'])})
    rendered = formal_usage.markdown({**usage,'groups':rows,'usage_report':'primary-usage.json','tariff_file':'tariff.json'})
    total = usage['complete_over_all_planned']
    lines = [rendered.rstrip(),'', '## 全计划成本与逐题用量', '',
             f"主评测登记 900 席，技术排除 {len(exclusions)} 席。全计划累计网关估价为 "
             f"{measured(total['tariff_lower_bound_usd'],total['complete_tariff_usd'],money=True)} 美元，"
             f"有账户实付凭据 {total['trials_with_actual_billed']}/900 席。全部 900 席账户实付为 "
             f"{measured(None,total['actual_billed_usd'],money=True)} 美元。",
             '逐题按产品、模型和条件合并预定重复轮次，计入失败及超时。每成功估价以本组累计网关估价除以按时通过数。'
             '≥ 表示有证据的下界。完整估价要求组内全部计划席位均有完整计量。'
             '原生交互时长只汇总有计时的席位，P90 取按耗时排序后第 ⌈0.9n⌉ 个观测值。',
             '', '[逐席用量、各时间字段和原始回执](primary-usage.json) · [冻结价表](tariff.json) · '
             '[已计量旁路摘要](primary-capture-index.json)']
    meters = {r['trial_id']:r for r in usage['trials']}
    groups = task_ledger(ledger)
    for track in formal_report.TRACKS:
        for model in formal_report.MODELS:
            for condition in compare_formal.DESIGN[track][2]:
                lines += ['',f"### {formal_report.LABELS[track]} · {model.split('/')[-1]} · {condition}",'',
                          '| 任务 | 产品 | 通过 / 超时 / 技术排除 / 计划 | 逻辑 token | 网关估价（美元） | 每成功估价（美元） | 实付（美元） | 原生中位 / P90（秒） | 有计时 / 计划 |',
                          '|---|---|---:|---:|---:|---:|---:|---:|---:|']
                dims = track,model,condition
                for task in sorted(k[3] for k in groups if k[:3]==dims):
                    for cli in formal_report.PRODUCTS:
                        trials = groups[(*dims,task)][cli]
                        observed = [meters[r['trial_id']] for r in trials if r['trial_id'] in meters]
                        g = formal_usage.aggregate(observed,len(trials))
                        cost = summarize_cost(g)
                        passed = sum(r['status']=='passed' for r in trials)
                        timeouts = sum(r['status']=='timeout' for r in trials)
                        excluded = sum(r['trial_id'] in exclusions for r in trials)
                        per = measured(formal_usage.per_success(cost['tariff_lower_bound_usd'],passed),
                                       formal_usage.per_success(cost['complete_tariff_usd'],passed),money=True) if passed else '无成功交付'
                        times = '未知' if not g['timed_trials'] else f"{g['actor_seconds_median']:.2f} / {g['actor_seconds_p90']:.2f}"
                        lines.append(f"| {task_label(task)} | {cli} | {passed} / {timeouts} / {excluded} / {len(trials)} | "
                                     f"{measured(cost['logical_tokens_lower_bound'],cost['logical_tokens_complete'])} | "
                                     f"{measured(cost['tariff_lower_bound_usd'],cost['complete_tariff_usd'],money=True)} | {per} | "
                                     f"{measured(None,cost['actual_billed_usd'],money=True)} | {times} | {g['timed_trials']} / {len(trials)} |")
    return '\n'.join(lines)+'\n'


def render(summary, paired, work):
    lines = ['# Kiana、Codex CLI 与 Claude Code 最终评测', '',
             '三方正式对照覆盖 900 个登记席位，使用同一网关的 DeepSeek V4.1 Flash 和 GLM 5.3 Flash，均登记为 high。'
             '另有 360 个 Kiana 专属席位，在已匹配的任务上估计 Work 模式和委派的贡献。', '',
             f"900 个原始身份均有终结处置，其中 {summary['undecidable_primary_trials']} 席无法判定产品交付。"
             f"技术排除 {summary['primary_dispositions'].get('technically_excluded',0)} 席。"
             '6 个大型工程含 2 个公开升级和 4 个保留项目。通过数除以计划数给出成功率下界。超时、产品错误和预算耗尽在交付终点计为未通过。', '',
             '## 三方同题比较', '', '表中每个产品依次给出通过数、可判数和计划数。', '',
             '| 轨道 | 模型 | 条件 | Kiana | Codex CLI | Claude Code |',
             '|---|---|---|---:|---:|---:|']
    for s in paired['strata']:
        cells = [f"{c['passed']} / {c['decidable']} / {c['planned']}" for c in (s['products'][p] for p in formal_report.PRODUCTS)]
        lines.append('| '+' | '.join([formal_report.LABELS[s['track']],s['model'].split('/')[-1],s['condition'],*cells])+' |')
    lines += ['', '每对产品在同模型、同条件下比较。仓库题每题一轮，切换和工程每题三轮。'
              '预定轮次对双方均可判的题等权。差值为左减右，单位为百分点。95% 区间按题重抽，完整题少于两道时区间未知。',
              '', '| 轨道 / 条件 | 模型 | 左 / 右 | 完整题 / 计划题 | 题胜 / 平 / 负 | 差值 | 95% 区间 |',
              '|---|---|---|---:|---:|---:|---|']
    for s in paired['strata']:
        for p in s['comparisons']:
            hits = p['task_wins_ties_losses']
            lines.append(f"| {formal_report.LABELS[s['track']]} / {s['condition']} | {s['model'].split('/')[-1]} | "
                         f"{p['left']} / {p['right']} | {p['complete_tasks']} / {p['planned_tasks']} | "
                         f"{hits['wins']} / {hits['ties']} / {hits['losses']} | {pct(p['mean_difference'])} | {interval(p)} |")
    lines += ['', '[逐题三家配对、重复稳定性与切换顺序差值](primary-paired.md) · [机器可读配对数据](primary-paired.json)', '',
              '## Kiana Work 的独立贡献', '',
              '切换 288 席覆盖串行与交错，工程 72 席覆盖四个保留项目。两个模型各按预登记顺序比较普通会话禁委派、'
              'Work 禁委派，以及工程中的 Work 开放委派。登记时已知部分三方主测结果。下表采用按时完整交付终点。', '',
              '| 轨道 / 条件 | 模型 | 左侧减右侧 | 完整题 / 计划题 | 差值（百分点） | 95% 区间 |',
              '|---|---|---|---:|---:|---|']
    names = {'work_minus_plain':'Work 禁委派减普通禁委派','delegation_available_minus_disabled':'Work 开放委派减 Work 禁委派',
             'serial_minus_switch':'串行减交错','switch_loss_work_minus_plain':'Work 与普通的切换损失之差'}
    for p in work['comparisons']:
        if p['endpoint'] == 'on_time_full':
            condition = ablation.ARM_NAMES[p['arm']] if p['arm'] else '、'.join(p['conditions'])
            lines.append(f"| {formal_report.LABELS[p['track']]} / {condition} | {p['model'].split('/')[-1]} | {names[p['kind']]} | "
                         f"{p['complete_tasks']} / {p['planned_tasks']} | {pct(p['mean_difference'])} | {interval(p)} |")
    lines += ['', '独立终验工件、协议核验后按时交付、各终点未知数、阶段回执和工程分项见 [Work 登记臂分析](work-analysis.json)。',
              '', '## 计量与成本', '']
    cost = summary['primary_meter']
    lines += [f"主评测 900 席中，{cost['trials_with_trace']} 席有请求，{cost['trials_with_complete_usage']} 席有完整逻辑用量，"
              f"{cost['trials_with_complete_tariff']} 席有完整网关估价。逻辑 token 为 "
              f"{measured(cost['logical_tokens_lower_bound'],cost['logical_tokens_complete'])}，按冻结价表估算 "
              f"{measured(cost['tariff_lower_bound_usd'],cost['complete_tariff_usd'],money=True)} 美元。"
              f"全体账户实付（美元）为 {measured(None,cost['actual_billed_usd'],money=True)}。"
              ' ≥ 表示有证据的下界，完整值和未知值在机器表中分别保存。[逐题成本、耗时中位数与 P90](primary-usage.md) · [逐席计量](primary-usage.json) · [冻结价表](tariff.json)',
              '']
    w = summary['work_meter']
    tok = w['known_tokens_lower_bound']
    lines.append(f"360 个 Work 席中，{w['trials_with_complete_generation_tokens']} 席有完整生成请求 token。"
                 f"这些请求共计 {measured(tok,tok if w['trials_with_complete_generation_tokens']==360 else None)} token。"
                 '该值使用 Work 原观察中的生成请求口径。360 席的网关总估价与账户实付未知。')
    lines += ['', '## 结论适用范围', '',
              '三方比较覆盖 Linux 上的原生 CLI、指定网关和登记的 high 条件。原请求可核对路由与显式思考参数。'
              '下游模型权重、运行期间的服务端更新以及其他模型组合仍有不确定性。分档校准结果另列。',
              '',
              'SWE 从六个公开仓库各选十题。公开题可能进入过模型训练，本轮无法量化题目记忆的影响。'
              '候选统一使用 2 CPU 和 2 GiB 内存，独立评分采用 1 CPU 和 4 GiB 内存。'
              '满分确认冻结测试全部通过，交付时限、空补丁已通过的标签和补丁所含文件需分别核对。',
              '',
              '切换对照来自 12 组通过命令行验收的任务和预写的阶段提示，覆盖串行与交错两种顺序。'
              '图形界面、文档协作和多日停顿未纳入本轮。'
              '大型工程的六道题均为 Python 项目，每题三次重复。重复运行可观察稳定性，跨语言和其他工程需求的表现仍待实测。']
    lines += ['', '## 来源', '', '[封存索引与文件摘要](seal.json) · [原计划、登记和执行协议来源](summary.json) · '
              '[主评测逐席旁路指纹](primary-capture-index.json) · [分析源码与复算说明](analysis-source.zip) · '
              '[Work 完整预登记](work-registration.json)', '',
              '下列补充入口随独立报告维护。校准、联通及档位敏感性保留各自分母和采集时间。这些文档只提供导航。', '']
    lines.extend(f'- [{name}](<{LOGS/filename}>)' for name,filename in SUPPLEMENTS.items())
    return '\n'.join(lines)+'\n'


def rename_new(directory, target):
    # POSIX rename can replace an existing empty directory. The evaluation host is Linux.
    libc = ctypes.CDLL(None, use_errno=True)
    rename = libc.renameat2
    rename.argtypes = (ctypes.c_int, ctypes.c_char_p, ctypes.c_int, ctypes.c_char_p, ctypes.c_uint)
    rename.restype = ctypes.c_int
    if rename(-100,os.fsencode(directory),-100,os.fsencode(target),1):
        code = ctypes.get_errno()
        if code == errno.EEXIST:
            return False
        raise OSError(code, os.strerror(code), str(target))
    return True


def verify_package(dest, expected):
    require(dest.is_dir() and not dest.is_symlink() and
            {p.name for p in dest.iterdir()} == set(expected), 'existing publication has conflicting inventory')
    for name, raw in expected.items():
        p = dest/name
        require(p.is_file() and not p.is_symlink() and p.read_bytes() == raw,
                f'existing publication conflicts with verified sources: {name}')


def sync_dir(path):
    fd = os.open(path, os.O_RDONLY | os.O_DIRECTORY)
    try:
        os.fsync(fd)
    finally:
        os.close(fd)


def publish(data, issue=False):
    data = Path(data).resolve()
    dest = data/'reports/three-way-final-1260'
    summary, files = collect(data)
    if files is None:
        require(not os.path.lexists(dest), 'existing final publication lost required sources')
        return summary
    require(dest.parent.is_dir() and not dest.parent.is_symlink(), 'invalid reports directory')
    hashes = {name:sha(raw) for name,raw in files.items()}
    seal = dict(schema=SCHEMA, primary_trials=900, ablation_trials=360, report_sha256=hashes['report.md'],
                sources=summary['sources'], files=hashes)
    files['seal.json'] = encoded(seal)
    if not os.path.lexists(dest):
        if not issue:
            return dict(status='ready', primary_trials=900, ablation_trials=360)
        with TemporaryDirectory(prefix='.three-way-final-', dir=dest.parent) as tmp:
            stage = Path(tmp)/'package'
            stage.mkdir(mode=0o700)
            for name, raw in files.items():
                with (stage/name).open('xb') as stream:
                    stream.write(raw)
                    stream.flush()
                    os.fchmod(stream.fileno(), 0o400)
                    os.fsync(stream.fileno())
            sync_dir(stage)
            if rename_new(stage,dest):
                dest.chmod(0o500)
                sync_dir(dest)
            sync_dir(dest.parent)
    verify_package(dest,files)
    return dict(status='published', primary_trials=900, ablation_trials=360, schema=SCHEMA,
                report=str(dest/'report.md'), report_sha256=seal['report_sha256'], seal_sha256=sha(files['seal.json']))


def main(argv=None):
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument('--data-root', type=Path, default=Path('/data/kiana-evals'))
    cli.add_argument('--publish', action='store_true')
    args = cli.parse_args(argv)
    try:
        result = publish(args.data_root, args.publish)
    except (OSError, ValueError, RuntimeError, KeyError, TypeError) as exc:
        print(json.dumps(dict(status='invalid',reason=str(exc)), ensure_ascii=False))
        return 2
    print(json.dumps(result, ensure_ascii=False))
    return 3 if result['status']=='pending' else 0


if __name__ == '__main__':
    sys.exit(main())
