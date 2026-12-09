"""Measure wire usage and comparable actor time for receipted formal trials."""
import argparse
from collections import Counter
from decimal import Decimal, ROUND_FLOOR
import hashlib
import json
import math
from pathlib import Path
import statistics
from urllib.parse import urlsplit

import formal_report
import swe_trace_binding
import swe_grader_timing
import wiretap_cost as cost


COMPONENTS=('uncached_input','cache_read_input','cache_write_input','unclassified_input','total_input',
            'output','reasoning_included_in_output')
GENERATION_PATHS={'/v1'+suffix:protocol for suffix,protocol in cost.ROUTES.items()}
BREAKDOWN_SCHEMA=1
HELDOUT_PROJECTS = {'click', 'diskcache', 'networkx', 'tinydb'}
TIMING_FIELDS = ('native_actor_seconds', 'runner_actor_envelope_seconds', 'run_with_evaluation_seconds',
                 'independent_evaluation_envelope_seconds')
TIMING_SCOPES = {'swe': 'SWE 原补丁', 'serial': 'Work 串行', 'switch': 'Work 交错',
                 'heldout': '四个保留工程', formal_report.DVC: 'DVC 升级', formal_report.DASK: 'Dask 升级'}
# A long-running worker keeps the modules it loaded when a source file changes on disk.
ANALYZER_SOURCE_DIGEST=hashlib.sha256(Path(cost.__file__).read_bytes()+Path(__file__).read_bytes()).digest()


def counter(value):
    return value if type(value) is int and value>=0 else None


def breakdown():
    return dict(schema=BREAKDOWN_SCHEMA,generation_requests=0,generation_requests_by_protocol={},
        count_tokens_requests=0,unknown_endpoint_requests=0,components={
        key:dict(tokens=None,observed_requests=0,final_usage_requests=0) for key in COMPONENTS},
        peak_input=None,cache_rate_requests=0,cache_rate_read_tokens=None,cache_rate_input_tokens=None,
        cache_hit_rate=None,counter_issues={})


def record_tokens(out,request,meta,raw):
    parsed=urlsplit(meta.get('path') or '')
    valid=meta.get('method')=='POST' and not (parsed.scheme or parsed.netloc or parsed.fragment)
    protocol=GENERATION_PATHS.get(parsed.path) if valid else None
    if not protocol:
        key='count_tokens_requests' if valid and parsed.path=='/v1/messages/count_tokens' else 'unknown_endpoint_requests'
        out[key]+=1
        return
    out['generation_requests']+=1
    out['generation_requests_by_protocol'][protocol]=out['generation_requests_by_protocol'].get(protocol,0)+1
    if not isinstance(raw,dict) or protocol!=request.get('protocol'):
        return
    tokens=request['tokens']
    reported={name:counter(tokens.get(source)) for name,source in (
        ('uncached_input','input'),('cache_read_input','cacheRead'),('cache_write_input','cacheWrite'),
        ('unclassified_input','unclassifiedInput'),('output','output'))}
    issues=set(request.get('issues',())) & {'inconsistent_total_tokens','inconsistent_input_counters',
                                           'invalid_token_counter','invalid_input_details'}
    if protocol=='messages':
        parts=[reported[name] for name in ('uncached_input','cache_read_input','cache_write_input')]
        total=sum(parts) if all(v is not None for v in parts) else None
        detail_key,reason_key='output_tokens_details','thinking_tokens'
    else:
        chat=protocol=='chat'
        total=counter(raw.get('prompt_tokens' if chat else 'input_tokens'))
        detail_key,reason_key=('completion_tokens_details' if chat else 'output_tokens_details'),'reasoning_tokens'
    output=reported['output']
    details=raw.get(detail_key)
    if details is not None and not isinstance(details,dict):
        issues.add('invalid_output_details')
    reason=counter(details.get(reason_key)) if isinstance(details,dict) else None
    if isinstance(details,dict) and details.get(reason_key) is not None and reason is None:
        issues.add('invalid_reasoning_counter')
    if reason is not None and output is not None and reason>output:
        issues.add('reasoning_exceeds_output')
        reason=None
    total_reported=counter(raw.get('total_tokens'))
    if total is not None and output is not None and total_reported is not None and total+output!=total_reported:
        issues.add('inconsistent_total_tokens')
    if 'inconsistent_total_tokens' in issues:
        reported={}
        total=reason=None
    reported['total_input']=total
    reported['reasoning_included_in_output']=reason if output is not None else None
    for problem in issues:
        out['counter_issues'][problem]=out['counter_issues'].get(problem,0)+1
    for key,value in reported.items():
        if value is None:
            continue
        component=out['components'][key]
        component['tokens']=(component['tokens'] or 0)+value
        component['observed_requests']+=1
        component['final_usage_requests']+=int(request.get('provider_usage_status')=='complete')
    if total is not None and (out['peak_input'] is None or out['peak_input']['tokens']<total):
        out['peak_input']={'tokens':total,'turn':request['turn']}
    hit=reported.get('cache_read_input')
    if total is not None and hit is not None and hit<=total:
        out['cache_rate_requests']+=1
        out['cache_rate_read_tokens']=(out['cache_rate_read_tokens'] or 0)+hit
        out['cache_rate_input_tokens']=(out['cache_rate_input_tokens'] or 0)+total


def finish_breakdown(out):
    if out['cache_rate_input_tokens']:
        out['cache_hit_rate']=out['cache_rate_read_tokens']/out['cache_rate_input_tokens']
    return out


def merge_breakdowns(rows):
    out=breakdown()
    issues=Counter()
    protocols=Counter()
    for row in rows:
        src=row.get('token_breakdown')
        if not src:
            continue
        for key in ('generation_requests','count_tokens_requests','unknown_endpoint_requests','cache_rate_requests'):
            out[key]+=src[key]
        for key in ('cache_rate_read_tokens','cache_rate_input_tokens'):
            if src[key] is not None:
                out[key]=(out[key] or 0)+src[key]
        for name,component in src['components'].items():
            dest=out['components'][name]
            if component['tokens'] is not None:
                dest['tokens']=(dest['tokens'] or 0)+component['tokens']
            dest['observed_requests']+=component['observed_requests']
            dest['final_usage_requests']+=component['final_usage_requests']
        peak=src['peak_input']
        if peak and (out['peak_input'] is None or peak['tokens']>out['peak_input']['tokens']):
            out['peak_input']={**peak,'trial_id':row.get('trial_id'),'trace':row.get('trace')}
        issues.update(src['counter_issues'])
        protocols.update(src['generation_requests_by_protocol'])
    out['counter_issues']=dict(issues)
    out['generation_requests_by_protocol']=dict(protocols)
    return finish_breakdown(out)


def hash_bytes(content):
    return hashlib.sha256(content).hexdigest()


def seconds(value):
    return type(value) in (int, float) and math.isfinite(value) and value >= 0


def actor_timing(row, receipt, directory):
    """Read clocks whose start and end are defined by this track's original runner."""
    source = receipt
    qualifier = 'receipt'
    if row['track'] == 'swe':
        path = directory/'submitted.json'
        expected_tag = row['product'] + '__' + str(row.get('local_trial_id'))
        if (not path.is_file() or receipt.get('trial_id') != row.get('local_trial_id')
                or receipt.get('wiretap_tag') != expected_tag):
            return {}
        try:
            raw = path.read_bytes()
            source = json.loads(raw)
        except (OSError, ValueError):
            return {}
        if (not isinstance(source,dict) or not receipt.get('patch_sha256') or source.get('patch_sha256') != receipt['patch_sha256']
                or source.get('model') != row['model'] or source.get('product') != row['product']
                or source.get('tag') != expected_tag
                or ('actor_status' in receipt and receipt['actor_status'] != source.get('status'))):
            return {}
        qualifier = str(path)
    result = {}
    if qualifier != 'receipt':
        result['submission'] = {'path':qualifier,'sha256':hash_bytes(raw)}
        result.update(swe_grader_timing.timing(row,receipt,directory))
    task = row.get('task')
    if row['track'] == 'switch':
        start, end = source.get('started_at'), source.get('finished_at')
        if (source.get('status') in ('completed','checkpoint_failed','agent_timeout','client_error','infra_error')
                and seconds(start) and seconds(end) and end >= start):
            result['run_with_evaluation_seconds'] = end - start
    elif row['track'] == 'swe' or task in HELDOUT_PROJECTS or task in (formal_report.DVC, formal_report.DASK):
        key = 'agent_seconds' if task in (formal_report.DVC, formal_report.DASK) else 'actor_seconds'
        actor, elapsed = source.get(key), source.get('elapsed_seconds')
        inverted = task in HELDOUT_PROJECTS and seconds(elapsed) and seconds(actor) and elapsed < actor
        if (source.get('status') in ('submitted','completed','agent_timeout','product_error','unclassified_error','client_error')
                and seconds(actor) and not inverted):
            result.update(runner_actor_envelope_seconds=actor, runner_actor_envelope_field=key)
        if task in HELDOUT_PROJECTS and seconds(elapsed) and not inverted:
            grade = row.get('artifacts', {}).get('grade') or {}
            path = directory / 'external_grade.json'
            if grade.get('path') == str(path) and source.get('evidence') == str(path):
                try:
                    grade_matches = hash_bytes(path.read_bytes()) == grade.get('sha256')
                except OSError:
                    grade_matches = False
                if grade_matches:
                    result['run_with_evaluation_seconds'] = elapsed
                    if 'runner_actor_envelope_seconds' in result:
                        result['independent_evaluation_envelope_seconds'] = elapsed - actor
    turns = source.get('turns') if row['track'] == 'switch' else [source.get('turn')]
    if not turns:
        return result
    if (all(isinstance(t,dict) and seconds(t.get('elapsed_seconds')) for t in turns)
            and source.get('status') in ('completed','submitted','checkpoint_failed')):
        result['native_actor_seconds'] = sum(t['elapsed_seconds'] for t in turns)
    return result


def fingerprint(directory, pricing):
    h = hashlib.sha256(pricing.encode())
    files = []
    for f in directory.iterdir():
        if cost.TURN.fullmatch(f.name) and f.is_file():
            s = f.stat()
            files.append((f.name,s.st_ino,s.st_size,s.st_mtime_ns,s.st_ctime_ns))
    h.update(json.dumps(sorted(files),separators=(',',':')).encode())
    return h.hexdigest()


def analyze_trace(directory, profiles):
    priced = cost.analyze_trial(directory, profiles)
    provider = Counter()
    logical = []
    count_complete = 0
    measured_tokens=breakdown()
    for req in priced['requests']:
        turn = req['turn']
        # Standalone summary and metadata fallback are both native wiretap outputs.
        f = directory/(turn+'.meta.json')
        meta = cost.load_object(f,[]) if f.exists() else {}
        summary = meta.get('response_summary')
        if not isinstance(summary,dict) or not summary:
            summary = cost.load_object(directory/(turn+'.resp.summary.json'),[])
        status = req.get('provider_usage_status')
        provider[status or 'missing'] += 1
        value = summary.get('logical_tokens_observed')
        raw=summary.get('reported_usage') or {}
        record_tokens(measured_tokens,req,meta,raw)
        if not isinstance(raw,dict):
            raw={}
        grounded_tokens=any(v is not None for v in req['tokens'].values()) or type(raw.get('total_tokens')) is int
        if type(value) is int and value >= 0 and status in ('complete','partial') and grounded_tokens:
            logical.append(value)
            count_complete += int(status=='complete')
    requests = priced['request_count']
    turns = [int(r['turn'].split('-')[1]) for r in priced['requests']]
    missing_turns = max(turns,default=0) - requests
    complete_tokens = requests > 0 and count_complete == requests and not missing_turns
    grounded = any(req['priced_components_usd'] or req['complete_provider_usage_tariff_usd'] is not None
                   for req in priced['requests'])
    return dict(requests=requests,missing_request_sequence_numbers=missing_turns,
                token_breakdown=finish_breakdown(measured_tokens),
                usage_requests_complete=count_complete,usage_requests_observed=len(logical),
                provider_usage_statuses=dict(provider),issues=priced['issue_counts'],
                requests_fully_priced=priced['complete_provider_usage_priced_requests'],
                logical_tokens_lower_bound=sum(logical) if logical else None,
                logical_tokens_complete=sum(logical) if complete_tokens else None,
                tariff_lower_bound_usd=priced['observed_tariff_lower_bound_usd'] if grounded else None,
                complete_tariff_usd=priced['complete_provider_usage_tariff_usd'] if not missing_turns else None,
                request_models=sorted({r['request_model'] for r in priced['requests'] if r['request_model']}))


def measured(row, wiretap_root, profiles, pricing, cache, used, plans=None, *, trace_meter=None):
    item = {k:row.get(k) for k in ('track','model','product','task','repeat','condition','trial_id','status')}
    item['actual_billed_usd'] = None
    art = row['artifacts'].get('receipt')
    if not art or row['status']=='stale':
        item['evidence_issue']='missing or stale source receipt'
        return item
    path = Path(art['path'])
    item['receipt']=art
    if not path.is_file():
        item['evidence_issue']='source receipt missing since snapshot'
        return item
    raw = path.read_bytes()
    if hash_bytes(raw) != art.get('sha256'):
        item['evidence_issue']='source receipt changed since snapshot'
        return item
    receipt = json.loads(raw)
    item.update(actor_timing(row, receipt, path.parent))
    item['actual_billed_usd'] = row.get('actual_cost_usd')
    tag = receipt.get('wiretap_tag')
    if row['track']=='swe' and 'wiretap_tag' not in receipt and plans:
        try:
            proof=swe_trace_binding.original(row,wiretap_root,plans.get(row['manifest']),fingerprint,receipt)
            item['original_swe_usage_binding']=proof
            tag=Path(proof['trace']).name
        except (OSError,ValueError,KeyError,TypeError) as exc:
            item['evidence_issue']='unconfirmed original interrupted SWE trace: '+str(exc)
            return item
    if not isinstance(tag,str) or Path(tag).name != tag or tag in ('','.','..'):
        item['evidence_issue']='missing or invalid trace tag'
        return item
    if row['track']=='swe' and (receipt.get('trial_id')!=row.get('local_trial_id') or
                                tag!=row['product']+'__'+str(row.get('local_trial_id'))):
        item['evidence_issue']='SWE receipt trace conflicts with its original native trial'
        return item
    trace = wiretap_root/tag
    if trace in used:
        raise ValueError('duplicate formal trace assignment: '+str(trace))
    used.add(trace)
    item['trace'] = str(trace)
    if not trace.is_dir():
        item['evidence_issue']='missing wiretap directory'
        return item
    try:
        key = fingerprint(trace, pricing)
        binding=item.get('original_swe_usage_binding')
        if binding and fingerprint(trace,swe_trace_binding.EPOCH)!=binding['trace_fingerprint']:
            item['evidence_issue']='original SWE capture changed since attribution'
            return item
        hit = cache.get(str(trace),{})
        cached_breakdown=(hit.get('value') or {}).get('token_breakdown') or {}
        if hit.get('key')!=key or cached_breakdown.get('schema')!=BREAKDOWN_SCHEMA:
            data=(trace_meter or analyze_trace)(trace,profiles)
            if fingerprint(trace,pricing)!=key:
                item['evidence_issue']='trace changed during read'
                return item
            hit = {'key':key,'value':data}
            cache[str(trace)] = hit
    except (OSError, ValueError, TypeError, KeyError) as exc:
        item['evidence_issue']='malformed or inconsistent trace: '+type(exc).__name__
        return item
    item.update(hit['value'])
    if item['request_models'] and set(item['request_models'])!={row['model']}:
        item['trace_profile_issue']='request model differs from scheduled model'
    return item


def count_sum(rows, key):
    values = [r[key] for r in rows if r.get(key) is not None]
    return sum(values) if values else None


def money(rows, key, *, complete=False):
    vals = [Decimal(str(r[key])) for r in rows if r.get(key) is not None]
    if not vals or complete and len(vals)!=len(rows):
        return None
    return cost.decimal_text(sum(vals))


def per_success(amount, successes):
    return cost.decimal_text(Decimal(amount)/successes) if amount is not None and successes else None


def timing_groups(rows, measured_trials):
    def key(row):
        scope = row['track']
        if scope == 'switch':
            scope = row['condition']
        elif scope == 'engineering':
            scope = 'heldout' if row['task'] in HELDOUT_PROJECTS else row['task']
        return scope, row['model'], row['product']

    planned = Counter(map(key, rows))
    observed = {group: [] for group in planned}
    for trial in measured_trials:
        observed[key(trial)].append(trial)
    groups = []
    for (scope, model, cli), count in planned.items():
        terminal = observed[scope, model, cli]
        group = dict(scope=scope, model=model, product=cli, planned=count, terminal=len(terminal))
        for label, subset in [('all_terminal', terminal), ('on_time_passed', [r for r in terminal if r['status']=='passed'])]:
            stats = {'count': len(subset)}
            for field in TIMING_FIELDS:
                values = [r[field] for r in subset if seconds(r.get(field))]
                stats[field] = dict(observed=len(values), median=statistics.median(values) if values else None)
            group[label] = stats
        groups.append(group)
    order = {scope: i for i, scope in enumerate(TIMING_SCOPES)}
    return sorted(groups, key=lambda g: (order.get(g['scope'], len(order)), g['model'], formal_report.PRODUCTS.index(g['product'])))


def aggregate(rows, planned):
    passed = sum(r['status']=='passed' for r in rows)
    times = sorted(r['native_actor_seconds'] for r in rows if r.get('native_actor_seconds') is not None)
    lower = money(rows,'tariff_lower_bound_usd')
    full = money(rows,'complete_tariff_usd',complete=True)
    billed = money(rows,'actual_billed_usd',complete=True)
    n = len(rows)
    complete_tokens=sum(r.get('logical_tokens_complete') is not None for r in rows)
    return dict(planned=planned,terminal=n,passed=passed,statuses=dict(Counter(r['status'] for r in rows)),
                token_breakdown=merge_breakdowns(rows),
                trials_with_trace=sum(bool(r.get('requests')) for r in rows),
                requests=sum(r.get('requests',0) for r in rows),
                missing_request_sequence_numbers=sum(r.get('missing_request_sequence_numbers',0) for r in rows),
                requests_with_usage=sum(r.get('usage_requests_observed',0) for r in rows),
                requests_with_complete_usage=sum(r.get('usage_requests_complete',0) for r in rows),
                requests_with_complete_tariff=sum(r.get('requests_fully_priced',0) for r in rows),
                trials_with_complete_usage=complete_tokens,
                logical_tokens_lower_bound=count_sum(rows,'logical_tokens_lower_bound'),
                logical_tokens_complete=count_sum(rows,'logical_tokens_complete') if n==complete_tokens else None,
                trials_with_complete_tariff=sum(r.get('complete_tariff_usd') is not None for r in rows),
                tariff_lower_bound_usd=lower,complete_tariff_usd=full,
                tariff_lower_bound_per_success_usd=per_success(lower,passed),
                complete_tariff_per_success_usd=per_success(full,passed),
                actual_billed_usd=billed,actual_billed_per_success_usd=per_success(billed,passed),
                trials_with_actual_billed=sum(r.get('actual_billed_usd') is not None for r in rows),
                timed_trials=len(times),missing_actor_time=n-len(times),
                actor_seconds_median=statistics.median(times) if times else None,
                actor_seconds_p90=times[math.ceil(0.9*len(times))-1] if times else None)


def build(report, wiretap_root, tariff, cache, *, trace_meter=None):
    data=tariff.read_bytes()
    profiles=json.loads(data,parse_int=Decimal,parse_float=Decimal)
    for profile in profiles.values():
        if not all(isinstance(r,Decimal) and r.is_finite() and r>=0
                   for r in profile.get('tariffUsdPerMillion',{}).values()):
            raise ValueError('invalid price')
    pricing=hash_bytes(data+ANALYZER_SOURCE_DIGEST)
    rows=report['trials']
    if len(rows)!=900 or report['total']['planned']!=len(rows):
        raise ValueError('expected frozen 900-cell report')
    used=set()
    trials=[measured(r,wiretap_root,profiles,pricing,cache,used,report.get('plans'),trace_meter=trace_meter)
            for r in rows if r['status'] in formal_report.CLOSED]
    groups=[]
    dimensions=('track','model','product')
    planned=Counter(tuple(r[k] for k in dimensions) for r in rows)
    for key,n in sorted(planned.items()):
        sub=[r for r in trials if tuple(r[k] for k in dimensions)==key]
        groups.append(dict(zip(dimensions,key),**aggregate(sub,n),
                           by_terminal_status={status:aggregate([r for r in sub if r['status']==status],None)
                                               for status in sorted({r['status'] for r in sub})}))
    return dict(schema=1,snapshot_utc=report['read_finished_utc'],tariff_file=str(tariff),
                tariff_sha256=hash_bytes(data),total=aggregate(trials,len(rows)),groups=groups,trials=trials,
                timing_groups=timing_groups(rows,trials))


def markdown(report):
    total=report['total']
    def n(value,digits=2):
        return '—' if value is None else f'{float(value):,.{digits}f}'
    def lower_usd(value):
        if value is None:
            return '—'
        return format(Decimal(value).quantize(Decimal('0.0001'),rounding=ROUND_FLOOR),',.4f')
    lines=['# 正式评测的用量、成本与耗时','',
           f"正式快照 {report['snapshot_utc']}，{total['planned']} 个计划席位中已收 {total['terminal']} 个终态。"
           f"其中 {total['passed']} 个按时交付，{total['trials_with_trace']} 个终态具有关联请求。"
           f"已定价请求的累计估价下界为 {lower_usd(total['tariff_lower_bound_usd'])} 美元。",'',
           '| 任务轨 | 模型 | 产品 | 已收 / 计划 | 请求用量完整 / 观察请求 | 逻辑 token 下界 | 估价下界 / 完整（美元） | 每成功下界 / 完整（美元） | 原生交互中位 / P90（秒） | 缺计时 |',
           '|---|---|---|---:|---:|---:|---:|---:|---:|---:|']
    for g in report['groups']:
        lines.append(f"| {formal_report.LABELS[g['track']]} | {g['model'].split('/')[-1]} | {g['product']} | "
                     f"{g['terminal']} / {g['planned']} | {g['requests_with_complete_usage']} / {g['requests']} | "
                     f"{n(g['logical_tokens_lower_bound'],0)} | {lower_usd(g['tariff_lower_bound_usd'])} / {n(g['complete_tariff_usd'],4)} | "
                     f"{lower_usd(g['tariff_lower_bound_per_success_usd'])} / {n(g['complete_tariff_per_success_usd'],4)} | "
                     f"{n(g['actor_seconds_median'])} / {n(g['actor_seconds_p90'])} | {g['missing_actor_time']} |")
    recovered=[r for r in report.get('trials',[]) if r.get('original_swe_usage_binding') and r.get('requests')]
    if recovered:
        lines+=['',f"有 {len(recovered)} 个 SWE 原试次在提交前中断。核对冻结主清单、本题清单、原生客户端和逐请求证据后，"
                f"补计 {sum(r['requests'] for r in recovered)} 个既有请求。该项核算保留各试次原交付判定和缺失计时。"]
    lines+=['','仅汇总已有正式终态，含失败、超时及需复核的终态。每次成功的成本以该组全部终态的费用除以按时成功数。'
            '网关价完整值要求组内每个终态都有非空录制，且全部观察到的请求均能完整定价。代理录制以外的流量覆盖未知。'
            f"实付金额有凭据的终态为 {total['trials_with_actual_billed']} / {total['terminal']}。横线表示缺少证据或分母为零。",'',
            '逻辑 token 采用网关的已观测计数，缓存和推理各只计一次。上表的原生交互时间合计每次 CLI 回合的单调时钟计时，'
            '覆盖模型与工具交互，排除独立评分和 Work 创建。中断回合缺少完整计时的试次单列。P90 取第 ⌈0.9n⌉ 个观测值。'
            '机器可读文件另含每个终态类别、原始回执与可取得的运行器时长。','']
    if report.get('timing_groups'):
        lines += ['## 原生交互、实际运行与独立验收耗时', '',
                  '每个时间格先给全部终态的中位秒数和有计时的席数，再给正式按时通过子集的同一统计。'
                  '前两列计数给出各自分母。横线表示无观测，不适用表示该协议没有单独记录该时段。'
                  '各列按试次分别计算中位数。', '',
                  '| 任务及计时协议 | 模型 | 产品 | 终态 / 计划 | 按时通过 | 原生交互 | 运行器候选阶段 | 含检查的运行时段 | 外部验收阶段 |',
                  '|---|---|---|---:|---:|---:|---:|---:|---:|']
        for group in report['timing_groups']:
            scope = group['scope']
            cells = []
            for field in TIMING_FIELDS:
                if ((field=='runner_actor_envelope_seconds' and scope in ('serial','switch')) or
                    (field=='run_with_evaluation_seconds' and scope not in ('heldout','serial','switch')) or
                    (field=='independent_evaluation_envelope_seconds' and scope not in ('heldout','swe'))):
                    cells.append('不适用')
                    continue
                values = [group[subset][field] for subset in ('all_terminal', 'on_time_passed')]
                cells.append(' / '.join(f"{n(v['median'])} ({v['observed']})" for v in values))
            lines.append(f"| {TIMING_SCOPES.get(scope, scope)} | {group['model'].split('/')[-1]} | {group['product']} | "
                         f"{group['terminal']} / {group['planned']} | {group['on_time_passed']['count']} | " + ' | '.join(cells) + ' |')
        lines += ['', '切换从容器就绪后首次阶段开始计时，到最后实际执行的检查或错误返回为止，包含 Work 创建、'
                  '切换和检查点。中间检查失败可能提前结束，达到终验的席位包含终验。'
                  '四个保留工程从容器准备开始计时，分别记录候选运行结束与外部验收返回。'
                  '只有原回执可对应独立成绩时才列含验收时长，逐席两次读数之差给出外部验收及其回执处理耗时。', '',
                  'SWE 候选阶段从容器准备开始，到原补丁导出为止。DVC 与 Dask 的候选阶段从容器就绪后开始，'
                  '到原生回合结束，包含 Kiana 创建 Work。两套公开协议都在候选阶段之后运行官方验收。'
                  'SWE 的外部验收栏从 element-web 首题起另行观测原补丁评分容器，以 Docker 的 start 和 die 事件计算容器运行时长。'
                  '逐席绑定官方镜像、原补丁、日志及评分。未取得完整事件的试次留空。原有回执无法单独量化 Work 创建、返工或 DVC 与 Dask 官方验收时长。', '']
    lines+=['## 输入、缓存与输出','',
            '分项列展示原供应方显式计数或能从同次响应推导的互斥计数。括号内为该项有计数的生成请求数，'
            '各行共用「生成请求」分母。总输入涵盖全部缓存状态。只有缓存读取数和完整输入同次可得的请求才进入命中率，'
            '按输入 token 加权。单请求峰值从可取得完整输入计数的请求中取最大值。推理明细已包含在总输出中。','',
            '| 任务轨 | 模型 | 产品 | 生成请求 | 未缓存输入 | 缓存读 | 缓存写 | 未分类输入 | 累计总输入 | 总输出 | 其中推理 | 缓存命中率 | 单请求峰值输入 |',
            '|---|---|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|']
    data=[('全体','全部','全部',total)]+[(formal_report.LABELS[g['track']],g['model'].split('/')[-1],g['product'],g)
                                      for g in report['groups']]
    for track,model,product,group in data:
        b=group['token_breakdown']
        comp=b['components']
        cells=[f"{n(comp[k]['tokens'],0)} ({comp[k]['observed_requests']})" for k in COMPONENTS]
        rate='—' if b['cache_hit_rate'] is None else f"{b['cache_hit_rate']:.1%}"
        peak=(b['peak_input'] or {}).get('tokens')
        lines.append(f"| {track} | {model} | {product} | {b['generation_requests']} | "+' | '.join(cells)+
                     f" | {rate} ({b['cache_rate_requests']}) | {n(peak,0)} ({comp['total_input']['observed_requests']}) |")
    b=total['token_breakdown']
    lines+=['',f"已识别 {b['generation_requests']} 个生成请求、{b['count_tokens_requests']} 个 token 计数请求，"
            f"{b['unknown_endpoint_requests']} 个请求的端点或方法无法确认；另有 {total['missing_request_sequence_numbers']} 个旁路序号缺失。"
            '字段缺失保留未知，显式报告的零保留为零。机器可读文件含每项覆盖、供应方最终用量覆盖、命中率分子分母及峰值所在试次与请求序号。','']
    if report.get('usage_report'):
        lines.append(f"[逐格计量]({report['usage_report']}) · [正式快照]({report['source_report']}) · "
                     f"[网关费率]({report['tariff_file']})")
    return '\n'.join(lines)


def main():
    p=argparse.ArgumentParser(description=__doc__)
    p.add_argument('--report',type=Path,default=Path('/data/kiana-evals/reports/formal-900-live.json'))
    p.add_argument('--wiretap-root',type=Path,default=Path('/data/kiana-evals/wiretap/isolated-actors-dec01'))
    p.add_argument('--tariff',type=Path,default=cost.DEFAULT_TARIFF)
    p.add_argument('--cache',type=Path)
    p.add_argument('--json',type=Path,required=True)
    p.add_argument('--markdown',type=Path)
    args=p.parse_args()
    outputs=[x.resolve() for x in (args.cache,args.json,args.markdown) if x]
    if (len(set(outputs))!=len(outputs) or any(
            x in (args.report.resolve(),args.tariff.resolve()) or x.is_relative_to(args.wiretap_root.resolve())
            for x in outputs)):
        p.error('report, tariff, trace inputs and output paths must be distinct')
    cache=json.loads(args.cache.read_bytes()) if args.cache and args.cache.is_file() else {}
    content=args.report.read_bytes()
    formal=json.loads(content)
    for row in formal['trials']:
        if row.get('run') and any(x.is_relative_to(Path(row['run']).resolve()) for x in outputs):
            p.error('output overlaps a source run')
    result=build(formal,args.wiretap_root.resolve(),args.tariff.resolve(),cache)
    result.update(source_report=str(args.report.resolve()),source_report_sha256=hash_bytes(content),
                  usage_report=str(args.json.resolve()))
    for path,obj in [(args.cache,cache),(args.json,result)]:
        if path:
            formal_report.write(path,json.dumps(obj,ensure_ascii=False,allow_nan=False,indent=2)+'\n')
    if args.markdown:
        formal_report.write(args.markdown,markdown(result))
    print(json.dumps(result['total'],ensure_ascii=False,allow_nan=False))


if __name__=='__main__':
    main()
