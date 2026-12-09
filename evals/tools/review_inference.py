"""Independent generation-profile sensitivity review of frozen formal and calibration results."""
import argparse
from collections import Counter, defaultdict
from decimal import Decimal
import json
from pathlib import Path
from urllib.parse import urlsplit

import formal_report
import formal_usage
import wiretap_cost as cost
from swe_native_outcome import FINAL_STOPS

GENERATION = {'/v1/messages':'messages','/v1/responses':'responses','/v1/chat/completions':'chat'}
COUNT = '/v1/messages/count_tokens'


def load_obj(path):
    return cost.load_object(path,[])


def metrics(rows, gap):
    n=len(rows)
    logical=[r['tokens'] for r in rows if r['tokens'] is not None]
    lower=[Decimal(r['priced_lower']) for r in rows if r['priced_lower'] is not None]
    full=sum(r['full_price'] is not None for r in rows)
    usage=sum(r['complete_usage'] for r in rows)
    return dict(requests=n,complete_usage_requests=usage,fully_priced_requests=full,
                downstream_disconnect_after_provider_terminal_requests=sum(r['downstream_disconnect_after_provider_terminal'] for r in rows),
                unresolved_transport_requests=sum('transport_failed_or_incomplete' in r['issues'] for r in rows),
                observed_logical_tokens_lower_bound=sum(logical) if logical else None,
                complete_logical_tokens=sum(logical) if n and usage==n and not gap else None,
                observed_tariff_lower_bound_usd=cost.decimal_text(sum(lower)) if lower else None,
                complete_tariff_usd=cost.decimal_text(sum(lower)) if n and full==n and not gap else None,
                actual_billed_usd=None)


def trace_review(directory, model, effort, profiles):
    files=defaultdict(set)
    for p in directory.iterdir():
        match=cost.TURN.fullmatch(p.name)
        if match and p.is_file():
            files[match.group(1)].add(match.group(2))
    rows=[]
    reasons=Counter()
    for index,turn in enumerate(sorted(files,key=lambda t:int(t[5:])),1):
        req=load_obj(directory/(turn+'.req.json'))
        meta=load_obj(directory/(turn+'.meta.json'))
        response=meta.get('response_summary') or load_obj(directory/(turn+'.resp.summary.json'))
        path=urlsplit(meta.get('path') or '')
        endpoint=path.path
        http=meta.get('status_code')
        valid_endpoint=(meta.get('method')=='POST' and not path.scheme and not path.netloc and not path.fragment)
        kind=('generation' if endpoint in GENERATION else 'count_tokens' if endpoint==COUNT else 'unknown') if valid_endpoint else 'unknown'
        issues=[]
        if turn!=f'turn-{index:04d}':
            issues.append('turn_sequence_gap')
        if not req or meta.get('turn')!=int(turn[5:]) or meta.get('trial_id')!=directory.name:
            issues.append('trace_identity_or_raw_request_missing')
        if req.get('model')!=model:
            issues.append('request_model_mismatch')
        downstream=(kind=='generation' and type(http) is int and 200<=http<300
                    and str(meta.get('error') or '').startswith('BrokenPipeError:')
                    and response.get('stop_reason') in FINAL_STOPS and response.get('usage_status')=='complete'
                    and not response.get('error') and response.get('model')==model)
        if type(http) is not int or not 200<=http<300 or (meta.get('error') and not downstream) or response.get('error'):
            issues.append('transport_failed_or_incomplete')
        legacy_effort=(req.get('reasoning') or req.get('output_config') or {}).get('effort')
        legacy_matches=req.get('model')==model and legacy_effort==effort
        wire_effort=None
        if kind=='generation':
            protocol=GENERATION[endpoint]
            if protocol=='messages':
                wire_effort=(req.get('output_config') or {}).get('effort')
            elif protocol=='responses':
                wire_effort=(req.get('reasoning') or {}).get('effort')
            else:
                wire_effort=req.get('reasoning_effort')
            if not effort or wire_effort!=effort:
                issues.append('generation_effort_missing_or_mismatch')
            if response.get('model')!=model:
                issues.append('returned_model_missing_or_mismatch')
            if response.get('stop_reason') not in FINAL_STOPS:
                issues.append('generation_terminal_missing_or_failed')
        elif kind=='count_tokens':
            if (meta.get('response_bytes',0)<=0 or response.get('tool_calls') or response.get('text_chars')
                    or response.get('thinking_chars') or response.get('stop_reason') or response.get('reported_usage')
                    or response.get('model') not in (None,model)):
                issues.append('unexpected_count_endpoint_response')
        else:
            issues.append('unknown_endpoint_or_method')
        prices=cost.analyze_request(directory,turn,files[turn],profiles)
        raw=response.get('reported_usage') or {}
        logical=response.get('logical_tokens_observed')
        status=prices['provider_usage_status']
        if (type(logical) is not int or logical<0 or status not in ('complete','partial') or
                not (any(x is not None for x in prices['tokens'].values()) or type(raw.get('total_tokens')) is int)):
            logical=None
        full=prices['complete_provider_usage_tariff_usd']
        lower=prices['observed_tariff_lower_bound_usd'] if full is not None or prices['priced_components_usd'] else None
        stop=response.get('stop_reason')
        rows.append(dict(turn=turn,kind=kind,endpoint=endpoint if kind!='unknown' else None,
                         http_status=http,effort=wire_effort if wire_effort in ('none','low','medium','high','max','xhigh') else None,
                         stop_reason=stop if kind=='generation' and stop in FINAL_STOPS else None,
                         downstream_disconnect_after_provider_terminal=downstream,
                         legacy_request_profile_match=legacy_matches,
                         request_model_match=req.get('model')==model,returned_model_match=response.get('model')==model,
                         issues=issues,tokens=logical,complete_usage=(logical is not None and status=='complete'),
                         priced_lower=lower,full_price=full))
        reasons.update(issues)
    generation=[r for r in rows if r['kind']=='generation']
    counter=[r for r in rows if r['kind']=='count_tokens']
    if not generation:
        reasons['no_generation_request']+=1
    gap=bool(reasons['turn_sequence_gap'])
    return dict(profile_verified=not reasons,review_issues=dict(reasons),
                count_only_profile_mismatches=sum(not r['legacy_request_profile_match'] for r in counter)
                if all(r['legacy_request_profile_match'] for r in generation) else 0,
                all_http=metrics(rows,gap),
                generation=metrics(generation,gap),count_tokens=metrics(counter,gap),unknown_endpoint_requests=len(rows)-len(generation)-len(counter),
                requests=rows)


def source_rows(report, appendix):
    if 'trials' in report:
        if appendix:
            raise ValueError('effort appendix is available only for the calibration ledger')
        return 'formal',report['trials']
    if appendix:
        return 'calibration_effort_appendix',report['durable_queue_efforts']['cells']
    return 'calibration_high',report['high']['cells']


def artifact(entry):
    if not entry:
        return None
    path=Path(entry['path'])
    if path.is_file():
        raw=path.read_bytes()
        if formal_usage.hash_bytes(raw)==entry['sha256']:
            return json.loads(raw)
    return None


def reviewed_outcome(row, receipt, review):
    if (not review['profile_verified'] or row['status'] not in ('unverified','stale')
            or not review['count_tokens']['requests'] or not review['count_only_profile_mismatches']):
        return None
    # Only a frozen profile check with an independently graded, completed submission qualifies.
    # Retain all other causes of uncertainty and every primary status.
    grade=artifact(row.get('artifacts',{}).get('grade'))
    if (row.get('reason')=='missing or mismatched wire model/effort' and receipt.get('wire_requests_match') is False
            and receipt.get('status')=='completed' and isinstance(grade,dict)
            and type(grade.get('passed')) is bool and grade.get('checks')
            and type(receipt.get('reward')) is int and receipt['reward']==int(grade['passed'])):
        return 'passed' if grade['passed'] else 'failed'
    if (row.get('status')=='stale' and row.get('reason')=='wire request model or effort differs from frozen trial'
            and receipt.get('status')=='completed' and isinstance(grade,dict) and type(grade.get('passed')) is bool
            and row.get('independent_grade_passed') is grade['passed'] and receipt.get('reward')==int(grade['passed'])):
        return 'passed' if grade['passed'] else 'failed'
    if (row['track']=='swe' and receipt.get('actor_status')=='completed' and receipt.get('profile_observed') is False
            and receipt.get('status')=='unclassified_error'):
        out=Path(row['artifacts']['receipt']['path']).parent
        patch=out/'candidate.patch'
        submission=load_obj(out/'submitted.json')
        official=load_obj(out/'grade'/'result.json')
        reward=official.get('reward')
        if (type(reward) is int and reward in (0,1) and reward==receipt.get('reward')
                and submission.get('status')=='completed' and submission.get('model')==row['model']
                and submission.get('product')==row['product'] and patch.is_file()
                and formal_report.digest_file(patch)==receipt.get('patch_sha256')==submission.get('patch_sha256')
                and type(official.get('required')) is int and official['required']>0
                and type(official.get('passed')) is int and 0<=official['passed']<=official['required']
                and (official['passed']==official['required'])==bool(reward)==(official.get('exit_code')==0)):
            return 'passed' if reward else 'failed'
    return None


def group_metrics(items):
    observed=[r for r in items if 'requests' in r]
    terminal=sum(r['profile_review']!='pending' for r in items)
    summary=dict(planned=len(items),terminal=terminal,traced=len(observed),
                 verified=sum(r['profile_review']=='verified' for r in items))
    for kind in ('all_http','generation','count_tokens'):
        scopes=[r[kind] for r in observed if r[kind]['requests']]
        measures={k:sum(r[k] for r in scopes) for k in ('requests','complete_usage_requests','fully_priced_requests',
                  'downstream_disconnect_after_provider_terminal_requests','unresolved_transport_requests')}
        measures['trials_with_requests']=len(scopes)
        measures['trials_with_post_completion_disconnect']=sum(r['downstream_disconnect_after_provider_terminal_requests']>0 for r in scopes)
        for key in ('observed_logical_tokens_lower_bound','complete_logical_tokens','observed_tariff_lower_bound_usd','complete_tariff_usd'):
            values=[r[key] for r in scopes if r[key] is not None]
            fully_covered=len(values)==len(scopes) and len(observed)==terminal and (kind=='count_tokens' or len(scopes)==terminal)
            if not values or key.startswith('complete_') and not fully_covered:
                measures[key]=None
            else:
                measures[key]=cost.decimal_text(sum(map(Decimal,values))) if key.endswith('_usd') else sum(values)
        summary[kind]=measures
    return summary


def build(report, trace_root, tariff, cache, appendix=False):
    section, rows=source_rows(report,appendix)
    data=tariff.read_bytes()
    profiles=json.loads(data,parse_float=Decimal,parse_int=Decimal)
    version=formal_usage.hash_bytes(data+Path(cost.__file__).read_bytes()+Path(__file__).read_bytes())
    results=[]
    tags=set()
    for row in rows:
        item={k:row.get(k) for k in ('track','task','model','product','repeat','condition','trial_id')}
        item.update(primary_status=row['status'],profile_review='pending',reviewed_delivery=None)
        results.append(item)
        if row['status'] not in formal_report.CLOSED:
            continue
        item['profile_review']='unverified'
        receipt_ref=row.get('artifacts',{}).get('receipt')
        record=artifact(receipt_ref)
        if not record:
            item['evidence_issue']='no matching receipt'
            continue
        scope_fields=('task','product','model','repeat')
        if (any(k in record and record[k]!=row.get(k) for k in scope_fields)
                or row['track']=='switch' and record.get('condition')!=row['condition']
                or 'trial_id' in record and record['trial_id']!=(row.get('local_trial_id') or row['trial_id'])
                or record.get('status') in (None,'running','preparing','not_started')):
            item['evidence_issue']='receipt identity or terminal state mismatch'
            continue
        tag=record.get('wiretap_tag')
        if not tag and row.get('wiretap_trace') and row.get('trial_id'):
            expected=row['product']+'__'+row['trial_id']
            if Path(row['wiretap_trace']).resolve()==(trace_root/expected).resolve():
                tag=expected
        if not isinstance(tag,str) or Path(tag).name!=tag or tag in ('','.','..'):
            item['evidence_issue']='no matching trace identity'
            continue
        if tag in tags:
            raise ValueError('duplicate receipt-to-trace assignment')
        tags.add(tag)
        directory=trace_root/tag
        item.update(receipt=receipt_ref,trace=str(directory))
        model=row['model']
        effort=row.get('effective_effort') or row.get('requested_effort') or 'high'
        item['expected_effort']=effort
        if not directory.is_dir() or model not in profiles or effort not in profiles[model].get('reasoningLevels',[]):
            item['evidence_issue']='missing trace or unregistered model/effort'
            continue
        try:
            fingerprint=formal_usage.fingerprint(directory,version+model+effort)
            key=str(directory)
            hit=cache.get(key,{})
            if hit.get('key')!=fingerprint:
                review=trace_review(directory,model,effort,profiles)
                if fingerprint!=formal_usage.fingerprint(directory,version+model+effort):
                    raise ValueError('trace changed during review')
                hit={'key':fingerprint,'data':review}
                cache[key]=hit
            review=hit['data']
            result=reviewed_outcome(row,record,review)
            item.update(**review,profile_review='verified' if review['profile_verified'] else 'unverified',
                        reviewed_delivery=result)
        except (OSError,ValueError,TypeError,KeyError,AttributeError) as error:
            item['evidence_issue']='invalid or changing source: '+type(error).__name__
    return dict(schema=1,scope=section,planned=len(rows),tariff=str(tariff),tariff_sha256=formal_usage.hash_bytes(data),
                snapshot_time=report.get('read_finished_utc') or report.get('generated_at'),
                review_counts=dict(Counter(r['profile_review'] for r in results)),
                totals=group_metrics(results),
                products={p:group_metrics([r for r in results if r['product']==p]) for p in formal_report.PRODUCTS},
                reviewed_deliveries=dict(Counter(r['reviewed_delivery'] for r in results if r['reviewed_delivery'])),
                trials=results)


def markdown(result):
    seen=[r for r in result['trials'] if 'requests' in r]
    counts=Counter(r['kind'] for t in seen for r in t['requests'])
    lines=['# 原生推理档位独立复核','',f"冻结快照 {result['snapshot_time']}，范围 `{result['scope']}`，计划 {result['planned']} 格。"
           f"可查原始请求的终态为 {len(seen)} 个，档位复核通过 {result['review_counts'].get('verified',0)} 个。"
           f"生成请求 {counts['generation']} 个，token 计数 HTTP 请求 {counts['count_tokens']} 个，其他端点 {counts['unknown']} 个。",'',
           '下表列出调用计数端点的试次。生成档位、网关结束状态和返回模型逐请求核对。'
           '独立交付列另要求原始验收可验证且原判的唯一障碍可追溯到计数端点。冻结主结果继续作为主口径。','',
           '| 题 / 产品 / 模型 | 主结果 | 生成 / 计数 | 推理档位 | 独立交付 |','|---|---|---:|---|---|']
    for r in seen:
        if r['count_tokens']['requests']:
            lines.append(f"| {r['task']} / {r['product']} / {r['model']}（r{r['repeat']}，{r['condition']}） | "
                         f"{r['primary_status']} | {r['generation']['requests']} / {r['count_tokens']['requests']} | "
                         f"{r['profile_review']} | {r['reviewed_delivery'] or '—'} |")
    lines+=['','| 产品 | 终态 / 已见请求试次 | 生成用量完整 / 生成请求 | 计数请求 | 上游完成后断开 / 传输未确认 | 生成网关价下界 / 完整（美元） |',
            '|---|---:|---:|---:|---:|---:|']
    def usd(value):
        return f'{Decimal(value):.5f}' if value is not None else '—'
    for product,g in result['products'].items():
        gen=g['generation']
        lines.append(f"| {product} | {g['terminal']} / {g['traced']} | {gen['complete_usage_requests']} / {gen['requests']} | "
                     f"{g['count_tokens']['requests']} | {gen['downstream_disconnect_after_provider_terminal_requests']} / "
                     f"{gen['unresolved_transport_requests']} | {usd(gen['observed_tariff_lower_bound_usd'])} / {usd(gen['complete_tariff_usd'])} |")
    lines+=['','机器可读文件逐格保存原始 HTTP、生成、计数三种口径的逻辑 token 和网关价估价下界、完整值与缺测状态。'
            '连接关闭时，只有上游已经返回正确模型、成功结束标记和完整用量，才确认生成档位。客户端是否接收完整响应仍以其原生交付回执判断。'
            '计数服务缺少账单或 usage 时，金额和用量保持未知。','',f"[逐格结构证据与计量]({result['output']}) · [原始快照]({result['source']})",'']
    return '\n'.join(lines)


def main():
    p=argparse.ArgumentParser(description=__doc__)
    p.add_argument('--report',type=Path,required=True)
    p.add_argument('--wiretap-root',type=Path,default=Path('/data/kiana-evals/wiretap/isolated-actors-dec01'))
    p.add_argument('--tariff',type=Path,default=cost.DEFAULT_TARIFF)
    p.add_argument('--cache',type=Path)
    p.add_argument('--json',type=Path,required=True)
    p.add_argument('--markdown',type=Path)
    p.add_argument('--calibration-effort-appendix',action='store_true')
    args=p.parse_args()
    raw=args.report.read_bytes()
    report=json.loads(raw)
    outputs=[path.resolve() for path in (args.cache,args.json,args.markdown) if path]
    protected=[args.wiretap_root.resolve(),*(Path(r['run']).resolve() for r in source_rows(report,args.calibration_effort_appendix)[1] if r.get('run'))]
    if (len(outputs)!=len(set(outputs)) or any(x in (args.report.resolve(),args.tariff.resolve())
            or any(x.is_relative_to(source) for source in protected) for x in outputs)):
        p.error('outputs must be distinct from evidence and one another')
    cache=json.loads(args.cache.read_bytes()) if args.cache and args.cache.is_file() else {}
    out=build(report,args.wiretap_root.resolve(),args.tariff.resolve(),cache,args.calibration_effort_appendix)
    out.update(source=str(args.report.resolve()),source_sha256=formal_usage.hash_bytes(raw),output=str(args.json.resolve()))
    for path,value in [(args.cache,cache),(args.json,out)]:
        if path:
            formal_report.write(path,json.dumps(value,ensure_ascii=False,indent=2,allow_nan=False)+'\n')
    if args.markdown:
        formal_report.write(args.markdown,markdown(out))
    print(json.dumps({k:out[k] for k in ('scope','planned','review_counts','reviewed_deliveries')}))


if __name__=='__main__':
    main()
