"""Publish a short Chinese Markdown guide to one verified formal evaluation snapshot."""
import argparse
from collections import Counter
from datetime import datetime, timezone
from decimal import Decimal, ROUND_FLOOR
from hashlib import sha256
from itertools import combinations, product
import json
import os
from pathlib import Path
import time

import campaign_usage
from compare_formal import DESIGN, validate
from formal_report import CLOSED, DASK, DECIDED, DVC, LABELS, MODELS, PRODUCTS, write
from seal_formal import primary_gate

ROOT = Path(__file__).resolve().parents[2]
LOGS = ROOT / 'target/kiana-eval-reports'
REPORTS = Path('/data/kiana-evals/reports')
EVALS = ROOT / 'reports/evaluations'
NAMES = {'kiana':'Kiana', 'codex':'Codex CLI', 'claude-code':'Claude Code'}
MODEL_NAMES = {'workbuddy/deepseek-v4.1-flash':'DeepSeek V4.1 Flash', 'workbuddy/glm-5.3-flash':'GLM 5.3 Flash'}
PAIRS = tuple(combinations(NAMES, 2))


class SnapshotMismatch(ValueError):
    pass


def require(condition, why):
    if not condition:
        raise SnapshotMismatch(why)


def load_publication(args):
    marker_bytes = args.marker.read_bytes()
    marker = json.loads(marker_bytes)
    source = marker['source']
    ledger_path = Path(source['ledger']).resolve()
    ledger_bytes = ledger_path.read_bytes()
    digest = sha256(ledger_bytes).hexdigest()
    require(digest == source['ledger_sha256'], 'live ledger and last publication differ')
    data = {}
    for name in ('paired_json', 'usage_json', 'paired_markdown', 'usage_markdown'):
        path = getattr(args, name).resolve()
        raw = path.read_bytes()
        require(marker['outputs'].get(str(path)) == sha256(raw).hexdigest(),
                f'{name} is not from the indicated publication')
        if name.endswith('json'):
            data[name] = json.loads(raw)
    ledger = json.loads(ledger_bytes)
    paired, usage = data['paired_json'], data['usage_json']
    require(paired['source'] == {'path':str(ledger_path), 'sha256':digest}
            and usage['source_report'] == str(ledger_path) and usage['source_report_sha256'] == digest,
            'different source ledger in paired or usage analysis')
    require(ledger['read_finished_utc'] == paired['snapshot_utc'] == usage['snapshot_utc']
            and marker['planned'] == paired['planned'] == usage['total']['planned'] == ledger['total']['planned'] == 900
            and marker['terminal'] == usage['total']['terminal'] == ledger['total']['terminal'],
            'inconsistent formal snapshot time or denominator')
    require(args.marker.read_bytes() == marker_bytes, 'publication changed during read')
    return ledger_path, digest, ledger, paired, usage


def keyed(rows, fields):
    result = {}
    for row in rows:
        key = tuple(row[f] for f in fields)
        require(key not in result, f'duplicate summary group {key}')
        result[key] = row
    return result


def measured(lower, complete, *, money=False):
    if complete is None and lower is None:
        return '未知'
    value = Decimal(str(complete if complete is not None else lower))
    require(value.is_finite() and value >= 0, 'invalid usage amount')
    if money:
        number = value.quantize(Decimal('0.0001'), rounding=ROUND_FLOOR if complete is None else None)
        rendered = format(value, 'f') if value > 0 and number == 0 else f'{number:.4f}'
    else:
        require(value == int(value), 'fractional logical token')
        rendered = f'{int(value):,}'
    return rendered if complete is not None else '≥' + rendered


def link(label, path, destination):
    path = path.resolve()
    target = os.path.relpath(path, destination.resolve().parent) if path.is_relative_to(ROOT) else str(path)
    return f'[{label}](<{target}>)'


def comparison_cells(stratum, planned):
    by_pair = keyed(stratum['comparisons'], ('left', 'right'))
    require(set(by_pair) == set(PAIRS), 'missing or reversed product pairs')
    cells = []
    for pair in PAIRS:
        row = by_pair[pair]
        n, delta = row['complete_tasks'], row['mean_difference']
        require(row['planned_tasks'] == planned and 0 <= n <= planned
                and ((delta is None) == (n == 0)), 'unbound pair denominator or effect')
        cells.append(f'{n}/{planned}' + (f' ({delta * 100:+.1f})' if n else ''))
    return ' | '.join(cells)


def formal_seal(reports, ledger):
    """Bind the publisher's immutable package to the outcomes shown in the rolling table."""
    path = reports/'formal-900-sealed/seal.json'
    if not path.is_file():
        return None
    files = campaign_usage.Inputs()
    seal, ref = files.get(path)
    require(seal.get('schema') == 1 and seal.get('status') == 'sealed'
            and seal['ledger']['path'] == 'ledger.json', 'invalid original formal seal')
    archive, _ = files.get(path.parent/'ledger.json', seal['ledger']['sha256'])
    sealed_at = primary_gate.timestamp(seal['sealed_at'])
    require(primary_gate.timestamp(archive['read_finished_utc']) <= sealed_at <= datetime.now(timezone.utc),
            'invalid original formal seal time')
    saved, current = primary_gate.indexed(archive), primary_gate.indexed(ledger)
    require(saved.keys() == current.keys() and archive['plans'] == ledger['plans'],
            'sealed formal plan differs from the live table')
    excluded = set()
    for entry in seal['exclusions']:
        require(entry['path'] == 'exclusion-' + entry['sha256'] + '.json', 'unbound exclusion path')
        decision, _ = files.get(path.parent/entry['path'], entry['sha256'])
        require(primary_gate.timestamp(decision['reviewed_at']) <= sealed_at, 'technical decision postdates seal')
        for trial_id in decision['trial_ids']:
            require(trial_id in saved and trial_id not in excluded, 'invalid excluded trial identity')
            primary_gate.exclusion(decision, current[trial_id], path.parent)
            excluded.add(trial_id)
    for trial_id, row in saved.items():
        require(all(row.get(key) == current[trial_id].get(key)
                    for key in (*primary_gate.COORDS,'local_trial_id','status','raw_status','artifacts')),
                'sealed trial differs from the current publication')
        require(trial_id in excluded or (row['status'] in CLOSED - {'stale'} and row['artifacts'].get('receipt')),
                'formal seal includes an unresolved trial')
    require(set(seal['public_matrices']) == {DVC, DASK}, 'public engineering closures missing')
    for entry in seal['public_matrices'].values():
        require(Path(entry['path']).name == entry['path'], 'unbound public matrix path')
        files.get(path.parent/entry['path'], entry['sha256'])
    return {'path':path, 'sha256':ref['sha256'], 'excluded':len(excluded)}


def closure_text(terminal, decided, passed, seal):
    if seal:
        closure = f"正式主账已封存 900/900 个席位，其中 {seal['excluded']} 个有技术排除决定。"
    elif terminal == 900:
        closure = '900/900 个正式席位均已收到终态。'
    else:
        closure = f'900 个正式席位中，{terminal} 个已收到终态，{900-terminal} 个待终结。'
    return closure + f'已终结席位中，{decided} 个可判按时交付，{passed} 个按时通过，{terminal-decided} 个交付结果不可判。'


def ablation_progress(data, seal):
    if not (data/'counterfactuals').is_dir():
        return None
    files = campaign_usage.Inputs()
    cells = list(campaign_usage.ablation(data, files))
    started = {c['cell_id']:c for c in cells if c['trace'] is not None}
    done = {key:c['receipt_sha256'] for key,c in started.items() if 'receipt_sha256' in c}
    allowed = {'completed','checkpoint_failed','agent_timeout','unclassified_error','infra_error'}
    require(all(started[k]['status'] in allowed for k in done), 'invalid ablation terminal disposition')
    reg, _ = files.get(campaign_usage.REG, campaign_usage.REG_HASH)
    protocol = data/reg['result_root']/'execution-protocol.json'
    identity = None
    if started or protocol.is_file():
        proto, identity = files.get(protocol)
        require(seal and proto.get('primary',{}).get('seal_sha256') == seal['sha256'],
                'ablation is not bound to this formal seal')
    dispatches = {key:next(ref['sha256'] for ref in cell['sources'] if Path(ref['path']).name == 'dispatch.json')
                  for key,cell in started.items()}
    return {'planned':len(cells), 'dispatches':dispatches, 'done':done, 'protocol':identity,
            'ids':{c['cell_id'] for c in cells}, 'registration':campaign_usage.REG}


def ablation_analysis_matches(report_path, markdown, progress):
    if not report_path.is_file() or not markdown.is_file() or not progress['protocol']:
        return False
    report = json.loads(report_path.read_bytes())
    rows = report['trials']
    dispatches = {c['trial_id']:c['sources']['dispatch']['sha256'] for c in rows if 'dispatch' in c['sources']}
    receipts = {c['trial_id']:c['sources']['receipt']['sha256'] for c in rows if 'receipt' in c['sources']}
    return (report['registration']['sha256'] == campaign_usage.REG_HASH
            and report['execution_protocol']['ref'] == progress['protocol']
            and report['planned'] == len(rows) == progress['planned']
            and {c['trial_id'] for c in rows} == progress['ids']
            and len(dispatches) == report['claimed'] and receipts.keys() <= dispatches.keys()
            and all(progress['dispatches'].get(k) == h for k,h in dispatches.items())
            and len(receipts) == report['terminal_receipts']
            and all(progress['done'].get(k) == h for k,h in receipts.items())
            and bool(report['snapshot_utc']) and report['snapshot_utc'] in markdown.read_text())


def final_report(reports, seal, progress):
    path = reports/'three-way-final-1260/report.md'
    marker = path.with_name('seal.json')
    if not seal or not progress or len(progress['done']) != 360 or not marker.is_file():
        return None
    record, _ = campaign_usage.Inputs().get(marker)
    require(record.get('schema') == 'kiana-three-way-final-v1' and record.get('primary_trials') == 900
            and record.get('ablation_trials') == 360 and path.is_file() and path.resolve() == path
            and record.get('report_sha256') == sha256(path.read_bytes()).hexdigest(), 'invalid final report package')
    return path


def verified_optional(check, *args):
    # Independent evidence can still be in publication while the formal table is already consistent.
    try:
        return check(*args)
    except (ValueError, KeyError, TypeError, OSError):
        return None


def render(args, ledger_path, digest, ledger, paired, usage, details):
    statuses, _ = validate(ledger)
    totals = Counter(statuses.values())
    terminal = sum(totals[s] for s in CLOSED)
    decided = sum(totals[s] for s in DECIDED)
    require(ledger['total']['terminal'] == terminal and ledger['total']['passed'] == totals['passed'],
            'published totals do not match formal trial identities')
    groups = keyed(usage['groups'], ('track', 'model', 'product'))
    strata = keyed(paired['strata'], ('track', 'model', 'condition'))
    require(set(groups) == set(product(DESIGN, MODELS, PRODUCTS)), 'wrong formal usage groups')
    require(set(strata) == {(t,m,c) for t,(_,_,cs) in DESIGN.items() for m in MODELS for c in cs},
            'wrong formal paired strata')
    href = lambda label, path: link(label, path, args.markdown)
    reports = args.marker.resolve().parent
    seal = verified_optional(formal_seal,reports,ledger)
    progress = verified_optional(ablation_progress,reports.parent,seal)
    lines = ['# Kiana、Codex CLI 与 Claude Code 三方评测', '',
        f"正式快照 {ledger['read_finished_utc']}。" + closure_text(terminal,decided,totals['passed'],seal)
        + '三条轨道分别衡量仓库修复、任务切换和跨阶段工程交付，未预设跨轨总榜权重。'
        + (' ' + href('原始 900 席封存',seal['path']) if seal else ''), '',
        '三款产品均使用其原生 CLI，在相同的网关模型及主控 high 档位下比较。'
        '结果反映产品、工具、会话管理与指定模型的组合。', '',
        '| 轨道 | 同一网关模型 | 产品 | 按时通过 / 可判 / 计划 | 终态 | 网关估价（美元） | 逻辑 token |',
        '|---|---|---|---:|---:|---:|---:|']
    for track, (_, _, conditions) in DESIGN.items():
        for model, cli in product(MODELS, NAMES):
            row = groups[track, model, cli]
            observed = Counter()
            for condition in conditions:
                counts = Counter(s for (t,m,c,_,p,_r),s in statuses.items()
                                 if (t,m,c,p) == (track,model,condition,cli))
                coverage = strata[track, model, condition]['products'][cli]
                require(coverage['by_status'] == dict(counts)
                        and coverage['decidable'] == sum(counts[s] for s in DECIDED),
                        'paired product coverage differs from its ledger cells')
                observed.update(counts)
            closed = {s:n for s,n in observed.items() if s in CLOSED}
            require(row['statuses'] == closed and row['terminal'] == sum(closed.values())
                    and row['passed'] == observed['passed'] and row['planned'] == observed.total(),
                    'usage outcome group differs from its ledger cells')
            cost = measured(row['tariff_lower_bound_usd'], row['complete_tariff_usd'], money=True)
            tokens = measured(row['logical_tokens_lower_bound'], row['logical_tokens_complete'])
            lines.append(f"| {LABELS[track]} | {MODEL_NAMES[model]} | {NAMES[cli]} | {row['passed']} / "
                         f"{sum(observed[s] for s in DECIDED)} / {row['planned']} | {row['terminal']} | {cost} | {tokens} |")
    formal_link = (href('正式快照原表',args.formal_markdown) + ' · '
                   if args.formal_markdown.is_file() and ledger['read_finished_utc'] in args.formal_markdown.read_text() else '')
    lines += ['', '可判包括通过、失败、超时、产品错误及预算耗尽。未核实配置和基础设施错误另列终态。'
              '计量仅覆盖已有终态，含失败尝试。完整金额按已录请求的网关价估算。≥ 表示只有下界，'
              '现有证据无法给出上界。逻辑 token 的缓存与推理均只计一次。'
              f"有实付凭据的席位为 {usage['total']['trials_with_actual_billed']}/{terminal}。 "
              + formal_link + href('逐格账本',ledger_path) + ' · ' + href('用量原表',args.usage_markdown) + ' · '
              + href('用量 JSON',args.usage_json)]
    prep = ledger.get('swe_preparation', [])
    blocked = sum(i['blocked_cells'] for i in prep)
    swe_status = Counter(s for (t,*_),s in statuses.items() if t == 'swe')
    if swe_status['missing'] or blocked or swe_status['control_invalid']:
        lines += ['', f"仓库修复有 {swe_status['missing']} 个席位暂缺回执，"
                  f"另有 {swe_status['control_invalid']} 个席位因评分器对照未通过而未派发。"
                  f"镜像下载超时当前影响 {blocked} 个席位。准备阶段故障单独对账。"]
    lines += ['', '## 同题配对', '',
              '各格给出完整配对题数 / 计划题数，括号内为左列产品减右列产品的按题等权通过率差（百分点）。'
              '仓库每题一轮，切换与工程每题三轮，双方规定轮次均可判才入样。切换分别比较串行和交错。', '',
              '| 轨道及条件 | 模型 | Kiana − Codex CLI | Kiana − Claude Code | Codex CLI − Claude Code |',
              '|---|---|---:|---:|---:|']
    for track,(n,_,conditions) in DESIGN.items():
        for model,condition in product(MODELS,conditions):
            label = {'serial':' · 串行', 'switch':' · 交错'}.get(condition,'')
            lines.append(f'| {LABELS[track]}{label} | {MODEL_NAMES[model]} | '
                         + comparison_cells(strata[track,model,condition], n) + ' |')
    lines += ['', '不同产品对可能有不同的完整题集。小样本差值易受单题影响。配对原表列出各家同题三轮全过的题数、'
              '含不可判轮次的任务、逐题胜平负、任务级配对 bootstrap 区间与串行减交错的差之差。 '
              + href('配对原表',args.paired_markdown) + ' · ' + href('逐题 JSON',args.paired_json), '',
              '## 阶段、工件与校准', '']
    for key, label in (('engineering','工程工件'), ('switch','切换阶段'), ('calibration','校准')):
        detail = details[key]
        if detail is None:
            lines.append(f'- **{label}**　尚无可核对的独立快照。')
            continue
        if key == 'engineering':
            eng = detail['total']
            note = (f"独立分项快照 {detail['snapshot_utc']}。已评分的 {eng['graded_artifacts']} 件中，"
                    f"{eng['full_artifacts']} 件完整通过。可逐项比较四个保留工程的 24 项功能、"
                    "DVC/Dask 的目标与回归测试，以及超时工件。")
        elif key == 'switch':
            sw = detail['totals']['status']
            note = (f"独立阶段快照 {detail['read_finished_at']}。{sw.get('completed',0)} 格进入并完成"
                    f"独立终验，{sw.get('checkpoint_failed',0)} 格在中间检查失败后停止。")
        else:
            high = detail['high']['summary']
            note = (f"独立校准快照 {detail['generated_at']}。high 校准已派发 {high['dispatched']}/{high['cells']} 格，"
                    f"通过 {high['passed']}，失败 {high['failed']}，超时 {high['timeout']}，待核实 {high['by_status'].get('unverified',0)}，"
                    f"对照无效 {high['by_status'].get('control_invalid',0)}。校准用于检验题目和运行环境，单独统计。")
        lines.append(f'- **{label}**　{note} ' + href('原表',getattr(args,key+'_markdown')) + ' · '
                     + href('逐试次证据',getattr(args,key+'_json')))
    delegation = args.markdown.parent/'three-way-engineering-delegation.md'
    if delegation.is_file():
        lines.append('- **大型工程委派**　逐席核对原生创建工具、调用返回、子会话及能归属的模型请求。'
                     + href('工程委派证据',delegation))
    claims = args.markdown.parent/'three-way-heldout-delivery-claims.md'
    if claims.is_file():
        note = '- **工程交付声明**　将用户可见终答与原席独立验收逐一对照。' + href('四个保留工程的 72 席', claims)
        public_claims = args.markdown.parent/'three-way-public-delivery-claims.md'
        final_public_claims = args.markdown.parent/'three-way-public-delivery-final.md'
        if final_public_claims.is_file():
            note += ' · ' + href('DVC 与 Dask 的 36 席最终对照', final_public_claims)
        elif public_claims.is_file():
            note += ' · ' + href('DVC 与 Dask 的 36 个计划席位（首批）', public_claims)
        lines.append(note)
    swe_artifacts = args.markdown.parent/'three-way-swe-results.md'
    if swe_artifacts.is_file():
        lines += ['- **仓库补丁**　逐题列出金补丁、空补丁和六个候选的官方验收，另列按时交付与生成档位复核。'
                  + href('360 格 SWE 工件成绩',swe_artifacts)]
    effort_report = args.markdown.parent/'three-way-pydantic-effort.md'
    if effort_report.is_file():
        note = ('- **思考强度**　Pydantic 版本升级逐格列出 low、high、Ultra 的目标与回归分、'
                '交付期限、实际请求档位与费用。每种配置一轮。' + href('Pydantic 18 格', effort_report))
        if details['calibration'] and args.calibration_markdown.is_file():
            note += ' · ' + href('持久队列三档的 18 格交付、耗时与费用', args.calibration_markdown)
        lines.append(note)
    campaign_usage = args.markdown.parent/'three-way-campaign-usage.md'
    if campaign_usage.is_file():
        lines += ['- **全轮用量**　正式运行、校准、推理档位和历史试跑按实际请求录制去重，'
                  '列出已观测 token、网关估价下界和计量缺口。' + href('全轮用量与计费覆盖',campaign_usage)]
    budget = args.markdown.parent/'three-way-calibration-budget.md'
    if budget.is_file():
        lines.append('- **预算校准**　按产品、模型和轨道列出 96 席实耗，再按 900 席的计划构成折算排期情景。'
                     + href('校准实耗与正式规模情景', budget))
    engineering_final = args.markdown.parent/'three-way-engineering-final.md'
    if engineering_final.is_file() and sum(s in CLOSED for (t,*_),s in statuses.items() if t == 'engineering') == 108:
        lines += ['', '六个大型工程的 108 席已封存。公开版本升级与四个保留工程分别列出按时交付、'
                  '工件完整和同题三轮通过情况。' + href('大型工程正式对照', engineering_final)]
    sealed_switch = args.markdown.parent/'three-way-work-final.md'
    if sealed_switch.is_file() and sum(s in CLOSED for (t,*_),s in statuses.items() if t == 'switch') == 432:
        lines += ['', '全部 432 格切换结果已封存，含各产品串行减交错的差值、置信区间、'
                  '切回原 A 的身份核验与 B 交付后的回退。' + href('Work 正式对照',sealed_switch)]
        families = args.markdown.parent/'three-way-work-families.md'
        if families.is_file():
            lines[-1] += ' · ' + href('四类切换场景与逐题三轮结果', families)
    if progress:
        ablation = args.markdown.parent/'three-way-work-ablation.md'
        note = (f"Kiana Work 消融另有 {progress['planned']} 个登记席位，已有 {len(progress['dispatches'])} 个原始派发记录，"
                f"{len(progress['done'])} 个收到可核对身份的终态回执。 " + href('消融登记',progress['registration']))
        if verified_optional(ablation_analysis_matches,reports/'kiana-work-ablation-v1.json',ablation,progress):
            note += ' · ' + href('Work 模式与委派的独立对照',ablation)
        lines += ['', note]
    else:
        lines += ['', 'Kiana Work 消融的派发和终态数量尚无可核对的原始记录。']
    final = verified_optional(final_report,reports,seal,progress)
    if final:
        lines += ['', href('900 席正式对比与 360 席消融的最终综合报告',final)]
    lines += ['', f'正式账本 SHA-256 为 `{digest}`。配对和用量由同次发布核验，链接的文件会随后续运行滚动更新。 '
              + href('发布记录',args.marker), '']
    return '\n'.join(lines)


def read_details(args):
    details = {}
    for key, timestamp in (('engineering','snapshot_utc'), ('switch','read_finished_at'), ('calibration','generated_at')):
        data_path = getattr(args, key+'_json')
        md_path = getattr(args, key+'_markdown')
        if data_path.is_file() and md_path.is_file():
            record = json.loads(data_path.read_bytes())
            require(record[timestamp] in md_path.read_text(), f'{key} Markdown and JSON are from different snapshots')
            details[key] = record
        else:
            details[key] = None
    return details


def publish(args):
    ledger_path, digest, ledger, paired, usage = load_publication(args)
    destination = args.markdown.resolve()
    inputs = {v.resolve() for k,v in vars(args).items() if isinstance(v,Path) and k != 'markdown'}
    inputs.add(ledger_path)
    require(destination.suffix == '.md' and destination not in inputs
            and not any(destination.is_relative_to(Path(r['run']).resolve()) for r in ledger['trials'] if r.get('run')),
            'choose a separate Markdown destination outside the original evidence')
    write(destination, render(args,ledger_path,digest,ledger,paired,usage,read_details(args)))


def arguments(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    paths = {
        'marker': REPORTS/'formal-900-usage.refresh.json',
        'formal-markdown': LOGS/'three-way-formal-live.md',
        'paired-json': EVALS/'formal-900-paired-2026-12-01.json',
        'paired-markdown': EVALS/'formal-900-paired-2026-12-01.md',
        'usage-json': REPORTS/'formal-900-usage.json', 'usage-markdown': LOGS/'three-way-formal-usage.md',
        'engineering-json': EVALS/'formal-engineering-deliverables-2026-12-01.json',
        'engineering-markdown': EVALS/'formal-engineering-deliverables-2026-12-01.md',
        'switch-json': REPORTS/'work-switch-formal-stages.json', 'switch-markdown': LOGS/'three-way-work-stages.md',
        'calibration-json': REPORTS/'calibration-96-live.json', 'calibration-markdown': LOGS/'three-way-calibration-live.md',
        'markdown': LOGS/'three-way-summary.md',
    }
    for name, default in paths.items():
        parser.add_argument('--'+name, type=Path, default=default)
    parser.add_argument('--wait-seconds',type=int,default=60,
                        help='Wait this long for the concurrent publisher to catch up to the current ledger.')
    return parser.parse_args(argv)


if __name__ == '__main__':
    args = arguments()
    deadline = time.monotonic() + args.wait_seconds
    while True:
        try:
            publish(args)
            break
        except SnapshotMismatch as error:
            if time.monotonic() >= deadline:
                raise SystemExit(str(error)) from error
            time.sleep(1)
