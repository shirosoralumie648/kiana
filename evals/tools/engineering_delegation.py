"""Audit native delegation in the original 108 engineering seats without calling a model."""
import argparse
from collections import Counter, defaultdict
from datetime import datetime, timezone
import hashlib
import json
import os
from pathlib import Path
import re
import sys

import formal_report as formal
from eval_manifest import trial_id

ROOT=Path(__file__).resolve().parents[2]
sys.path.insert(0,str(ROOT/'evals/suites/engineering/heldout/ablation'))
import observation

CREATE={'kiana':{'task'},'codex':{'spawn_agent','multi_agent_v1.spawn_agent','spawn_agents_on_csv'},
        'claude-code':{'Agent','Task'}}
RUNS={'heldout-engineering-high-a','evo-dvc-high-formal-dec01-a','evo-dask-high-formal-dec01-a'}
PATTERNS={'kiana':'.kiana/agent/sessions/**/*.jsonl','codex':'.codex/sessions/**/*.jsonl',
          'claude-code':'.claude/projects/-workspace/**/*.jsonl'}


def require(ok,message):
    if not ok:
        raise ValueError(message)


def digest(raw):
    return hashlib.sha256(raw).hexdigest()


def evidence(path,*,expected=None):
    require(path.resolve()==path and path.is_file(),'missing or redirected evidence')
    raw=path.read_bytes();ref={'path':str(path),'sha256':digest(raw),'bytes':len(raw)}
    require(expected is None or expected==ref['sha256'],'original evidence changed since source snapshot')
    return raw,ref


def records(raw):
    for line in raw.splitlines():
        event=json.loads(line)
        require(isinstance(event,dict),'invalid native event')
        yield event


def offers(tools,product):
    if not isinstance(tools,list):
        return False
    for tool in tools:
        if not isinstance(tool,dict):continue
        if (tool.get('name') or (tool.get('function') or {}).get('name')) in CREATE[product]:return True
        if product=='codex' and tool.get('type')=='namespace' and tool.get('name')=='multi_agent_v1':
            if offers(tool.get('tools'),product):return True
    return False


def native(trial,product,main,notes):
    home=trial/'actor/home';sources=[];calls={};results={};links=set();sids=set();paths={};responses=defaultdict(set)
    owners=defaultdict(set);stats=None;claude_sidechains=set();claude_created=set()
    def tool(owner,key,name):
        if isinstance(key,str) and isinstance(name,str):
            owners[(key,name)].add(owner)
            if name in CREATE[product]:calls[(owner,key)]=name
    for path in sorted(home.glob(PATTERNS[product])):
        if not observation.safe_tree(trial,path):notes.add('unsafe_native_transcript');continue
        raw,ref=evidence(path);sources.append(ref);sid=None
        try:
            for j in records(raw):
                typ=j.get('type');q=j.get('payload') or {};m=j.get('message') or {};blocks=m.get('content') if isinstance(m,dict) else None
                if product=='kiana':
                    if typ=='session':
                        sid=observation.session_id(j.get('id'));sids.add(sid);paths['/eval-home/'+path.relative_to(home).as_posix()]=sid
                    if typ=='custom' and j.get('customType') in {'kiana.subagent.spawned','kiana.subagent.link'}:
                        d=j.get('data') or {};parent=observation.session_id(d.get('parentSessionId'));child=observation.session_id(d.get('childSessionId'))
                        if parent and child and child!=parent and sid==(parent if j['customType'].endswith('spawned') else child):links.add((parent,child))
                    if typ=='message' and m.get('role')=='assistant':
                        if m.get('responseId') and m.get('model'):responses[(m['responseId'],m['model'])].add(sid)
                        for x in blocks if isinstance(blocks,list) else []:
                            if isinstance(x,dict) and x.get('type')=='toolCall':tool(sid,x.get('id'),x.get('name'))
                    if typ=='message' and m.get('role')=='toolResult' and m.get('toolName') in CREATE[product]:
                        d=m.get('details') if isinstance(m.get('details'),dict) else {};err=m.get('isError')
                        results[(sid,m.get('toolCallId'))]={'status':('error' if err else 'success') if type(err) is bool else 'unknown',
                             'run_id':d.get('runId'),'terminal':d.get('status') if d.get('status') in ('completed','failed','cancelled') else None}
                elif product=='codex':
                    k=q.get('type')
                    if typ=='session_meta':
                        sid=observation.session_id(q.get('id'));sids.add(sid)
                        source=q.get('source');sub=source.get('subagent') if isinstance(source,dict) else None
                        spawn=sub.get('thread_spawn') if isinstance(sub,dict) else None
                        parent=observation.session_id(spawn.get('parent_thread_id')) if isinstance(spawn,dict) else None
                        if parent and sid and parent!=sid:links.add((parent,sid))
                    if typ=='response_item' and k in ('function_call','custom_tool_call'):tool(sid,q.get('call_id'),q.get('name'))
                    if typ=='response_item' and k in ('function_call_output','custom_tool_call_output') and (sid,q.get('call_id')) in calls:
                        results.setdefault((sid,q['call_id']),{'status':'unknown'})
                    if typ=='event_msg' and k=='collab_agent_spawn_end' and q.get('sender_thread_id')==sid:
                        child=observation.session_id(q.get('new_thread_id'))
                        if child and child!=sid:
                            links.add((sid,child))
                            results.setdefault((sid,q.get('call_id')),{'status':'unknown'})
                    item=q.get('item')
                    if (typ=='event_msg' and k=='item_completed' and isinstance(item,dict)
                            and item.get('type')=='CollabAgentToolCall' and item.get('tool')=='spawn_agent'
                            and item.get('sender_thread_id')==sid and item.get('status') in ('completed','failed','interrupted')):
                        results[(sid,item.get('id'))]={'status':'success' if item['status']=='completed' else 'error'}
                        for value in item.get('receiver_thread_ids',[]):
                            child=observation.session_id(value)
                            if child and sid!=child:links.add((sid,child))
                else:
                    sid=observation.session_id(j.get('sessionId'));sids.add(sid)
                    # A sidechain can reuse its parent's sessionId. A parent ID alone cannot identify its model calls.
                    agent=j.get('agentId') if j.get('isSidechain') is True else None
                    agent=agent if isinstance(agent,str) and re.fullmatch(r'[a-fA-F0-9-]{7,64}',agent) else None
                    if agent and sid and agent!=sid:claude_sidechains.add((sid,agent))
                    owner=agent if j.get('isSidechain') is True else sid
                    for x in blocks if isinstance(blocks,list) else []:
                        if not isinstance(x,dict):continue
                        if typ=='assistant' and x.get('type')=='tool_use':tool(owner,x.get('id'),x.get('name'))
                        if typ=='user' and x.get('type')=='tool_result' and (owner,x.get('tool_use_id')) in calls:
                            results[(owner,x['tool_use_id'])]={'status':'error' if x.get('is_error') is True else 'success'}
                            outcome=j.get('toolUseResult') or {}
                            if isinstance(outcome,dict) and isinstance(outcome.get('agentId'),str) and owner:
                                claude_created.add((owner,outcome['agentId']))
        except (ValueError,TypeError,AttributeError):notes.add('incomplete_native_transcript')
    if product=='claude-code' and main:
        for path in sorted((trial/'actor').glob('turn-*.stdout')):
            if not observation.safe_tree(trial,path):continue
            raw,ref=evidence(path)
            try:
                for j in records(raw):
                    a=j.get('subagent_stats')
                    if j.get('type')=='result' and j.get('session_id')==main and isinstance(a,dict) and type(a.get('spawned')) is int and a['spawned']>=0:
                        require(stats is None,'duplicate final subagent summary');stats={k:a[k] for k in ('spawned','completed','failed','max_depth') if type(a.get(k)) is int};sources.append(ref)
            except (ValueError,TypeError):notes.add('incomplete_cli_summary');stats=None
    links.update(claude_created & claude_sidechains)
    if not sources:notes.add('no_native_transcript')
    if not main or main not in sids:notes.add('main_session_unconfirmed')
    reach={main} if main and main in sids else set()
    while children:=(set(c for p,c in links if p in reach)-reach):reach.update(children)
    children=reach-{main};linked=sorted((p,c) for p,c in links if p in reach)
    accepted={k:v for k,v in results.items() if k in calls and k[0] in reach}
    details={'native_sources':sources,'receipt_main_session_bound':bool(main and main in sids),
             'observed_native_call_ids':sorted({k for _,k in calls}),'native_create_calls':len(calls) if sources else None,
             'matched_results':[{'call_id':k[1],**v} for k,v in sorted(accepted.items())],
             'child_session_links':linked,'native_final_spawn_stats':stats,'worker_intervals':[],'work_run_envelopes':[]}
    # Zero is exact when the original CLI explicitly reported zero spawned workers for the attested session.
    exact_peak=0 if stats and stats['spawned']==0 and not children and not calls and not notes else None
    if product=='kiana' and children and accepted:
        runs,hashes=observation.work_records(trial,{'root':home/'.kiana/agent','reachable':reach,'paths':paths,'children':linked},notes)
        run_ids={v.get('run_id') for v in accepted.values() if v.get('run_id')}
        bound=[r for key,r in runs.items() if key in run_ids and r['parent_session_id'] in reach]
        details['work_journal_sha256']=hashes
        details['work_run_envelopes']=[{k:r[k] for k in ('run_id','work_run_started_at_ms','work_run_finished_at_ms')} for r in bound]
        intervals=[r for r in bound if r['child_session_id'] in children and r['started_at_ms'] and r['finished_at_ms']]
        details['worker_intervals']=intervals
        if len(intervals)==len(bound)==len(children) and {r['child_session_id'] for r in intervals}==children and not notes:
            exact_peak=peak([(x['started_at_ms'],x['finished_at_ms']) for x in intervals])
    details['verified_worker_peak']=exact_peak
    return details,owners,responses,reach,children


def peak(ranges):
    events=sorted((point,delta) for left,right in ranges if left<right for point,delta in ((left,1),(right,-1)))
    n=high=0
    for _,delta in events:n+=delta;high=max(high,n)
    return high


def wire(folder,tag,product,model,owners,responses,reach,children):
    require(folder.resolve()==folder and folder.is_dir(),'missing or redirected capture')
    count=0;offered=None;calls=[];spawn_requests=[];unowned=0;starts=[];idx=hashlib.sha256()
    for meta in sorted(folder.glob('turn-*.meta.json')):
        m=re.fullmatch(r'(turn-\d+)\.meta\.json',meta.name)
        if not m:continue
        turn=m[1];raw,ref=evidence(meta);v=json.loads(raw)
        require(v.get('trial_id')==tag and v.get('turn')==int(turn[5:]),'recorder identity differs')
        if v.get('method')!='POST' or str(v.get('path','')).split('?')[0] not in ('/v1/messages','/v1/responses','/v1/chat/completions'):continue
        count+=1;idx.update((meta.name+':'+ref['sha256']+'\n').encode());summary=v.get('response_summary') or {}
        end=v.get('timestamp_unix');ms=v.get('duration_ms')
        if type(end) in (float,int) and type(ms) is int and ms>0:starts.append((end-ms/1000,end))
        used=summary.get('tool_calls');matches=[]
        if isinstance(used,list):
            for x in used:
                if not isinstance(x,dict):continue
                name=x.get('name');key=x.get('id');matches.append(owners.get((key,name),set()))
                if name in CREATE[product]:calls.append({'turn':turn,'id':key,'meta_sha256':ref['sha256']})
        ids=[summary.get('id'),summary.get('response_id')]
        header=v.get('response_headers') or {};ids.extend(i for k,i in header.items() if k.lower() in ('request-id','x-request-id'))
        exact=set().union(*(responses.get((key,summary.get('model')),set()) for key in ids if isinstance(key,str)))
        if matches and all(len(it)==1 for it in matches):exact.update(set.union(*matches))
        if len(exact)==1 and exact<=reach:
            if exact<=children and summary.get('model')==model:spawn_requests.append({'turn':turn,'session':next(iter(exact)),'meta_sha256':ref['sha256']})
        else:unowned+=1
        if offered is None:
            req=meta.with_name(turn+'.req.json')
            if req.is_file():
                body,reqref=evidence(req);request=json.loads(body)
                if request.get('model')==model and offers(request.get('tools'),product):offered={'turn':turn,**reqref}
    return {'directory':str(folder),'generation_metadata_sha256':idx.hexdigest(),'generation_requests':count,
            'tool_offer_evidence':offered,'wire_creation_events':calls,'exact_child_requests':spawn_requests,
            'requests_without_unique_session':unowned,'observed_http_request_peak':peak(starts) if starts else None,
            'requests_with_recorded_interval':len(starts)}


def inspect(row,plan,data):
    root=Path(row['run']);tag=row['trial_id'];p=row['product'];model=row['model'];private='ledger' in plan
    require(root==data/'runs'/root.name and root.name in RUNS,'foreign engineering run')
    if private:
        matches=[j for j in plan['ledger']['trials'] if j['trial_id']==tag and j['task']==row['task'] and j['condition']==model and j['product']==p and j['repeat']==row['repeat']]
        require(len(matches)==1 and trial_id(root.name,matches[0])==tag,'wrong private engineering trial')
        trial=root/'trials'/tag; wire_tag=p+'__'+tag
    else:
        trial=root/tag;wire_tag=tag
        require(plan['instance']==row['task'] and [j for j in plan['jobs'] if j['trial_id']==tag]==[dict(trial_id=tag,repeat=row['repeat'],product=p,model=model)]
                and tag==f"{root.name}__{model.split('/')[-1]}__{p}__r{row['repeat']}",'wrong public engineering trial')
    art=row['artifacts'].get('receipt');result={k:row[k] for k in ('trial_id','product','model','task','repeat','status')}
    result.update(run=str(root),analyzed=False)
    if not art:return result
    path=trial/'receipt.json';require(str(path)==art['path'],'foreign actor receipt');raw,ref=evidence(path,expected=art['sha256']);rec=json.loads(raw)
    require(rec.get('wiretap_tag')==wire_tag and rec.get('product')==p and rec.get('model')==model and rec.get('task')==row['task'],'actor original identity differs')
    if private:require(rec.get('trial_id')==tag and rec.get('attempt')==1,'wrong private receipt')
    turn=rec.get('turn') or {};main=observation.session_id(turn.get('session_id')) if turn.get('product')==p and turn.get('channel')=='main' else None
    notes=set();detail,owners,responses,reach,child=native(trial,p,main,notes)
    w=wire(data/'wiretap/isolated-actors-dec01'/wire_tag,wire_tag,p,model,owners,responses,reach,child)
    result.update(analyzed=True,receipt=ref,notes=sorted(notes),native=detail,wire=w)
    return result


def cache_key(row,plan_hash,epoch,data):
    art=row['artifacts'].get('receipt')
    if not art or row['status'] in ('running','overdue','missing','awaiting_grade'):return None
    trial=Path(art['path']).parent;p=row['product'];tag=row['trial_id']
    private=Path(row['run']).name=='heldout-engineering-high-a'
    require(trial==(Path(row['run'])/'trials'/tag if private else Path(row['run'])/tag),'unexpected cache receipt path')
    home=trial/'actor/home';capture=data/'wiretap/isolated-actors-dec01'/(p+'__'+tag if private else tag)
    paths=[trial,home,Path(art['path']),*home.glob(PATTERNS[p]),*(trial/'actor').glob('turn-*.stdout')]
    if p=='kiana':
        ledger=home/'.kiana/agent/continuity/work'
        paths.extend(ledger.glob('*/main.jsonl'));paths.extend(ledger.glob('*/doc-*.jsonl'))
    entries=[]
    for path in paths:
        require(path.resolve()==path,'redirected native cache evidence')
        s=path.lstat();entries.append((str(path),s.st_mode,s.st_dev,s.st_ino,s.st_size,s.st_mtime_ns,s.st_ctime_ns))
    require(capture.is_dir() and capture.resolve()==capture,'redirected or absent cache capture')
    s=capture.lstat();entries.append((str(capture),s.st_dev,s.st_ino))
    with os.scandir(capture) as files:
        for f in files:
            if not re.fullmatch(r'turn-\d+\.(?:meta\.json|req\.json|req\.raw|resp\.summary\.json)',f.name):continue
            s=f.stat(follow_symlinks=False);entries.append((f.name,s.st_mode,s.st_dev,s.st_ino,s.st_size,s.st_mtime_ns,s.st_ctime_ns))
    return digest(json.dumps([epoch,plan_hash,row,sorted(entries)],sort_keys=True,separators=(',',':')).encode())


def build(source,data,cache):
    raw,src=evidence(source);d=json.loads(raw);rows=[r for r in d['trials'] if r['track']=='engineering']
    require(len(rows)==len({r['trial_id'] for r in rows})==108 and Counter((r['product'],r['model']) for r in rows)=={(p,m):18 for p in formal.PRODUCTS for m in formal.MODELS},'wrong original engineering population')
    plans={};out=[];hits=0
    epoch=digest(Path(__file__).read_bytes()+Path(observation.__file__).read_bytes()+Path(formal.__file__).read_bytes())
    for r in rows:
        path=Path(r['manifest']);require(path==Path(r['run'])/'plan.json','foreign engineering plan')
        if path not in plans:
            b,ref=evidence(path,expected=d['plans'][str(path)]);plans[path]=json.loads(b)
        try:
            key=cache_key(r,d['plans'][str(path)],epoch,data)
            hit=cache.get(r['trial_id'],{})
            if key and hit.get('key')==key and hit.get('value',{}).get('trial_id')==r['trial_id']:
                result=hit['value'];hits+=1
            else:
                result=inspect(r,plans[path],data)
                if key and result.get('analyzed') and key==cache_key(r,d['plans'][str(path)],epoch,data):
                    cache[r['trial_id']]={'key':key,'value':result}
            out.append(result)
        except (ValueError,OSError,KeyError,TypeError,AttributeError) as err:
            out.append({k:r[k] for k in ('trial_id','product','model','task','repeat','status')}|{'analyzed':False,'evidence_issue':str(err)[:230]})
    return dict(schema=1,source=src,source_utc=d['read_finished_utc'],generated_utc=datetime.now(timezone.utc).isoformat(),verified_cache_hits=hits,
                plan_sha256={str(p):d['plans'][str(p)] for p in plans},trials=out)


def aggregate(rows):
    read=[r for r in rows if r['analyzed']];ns=[r['native'] for r in read];ws=[r['wire'] for r in read]
    known_peaks=[v['verified_worker_peak'] for v in ns if v['verified_worker_peak'] is not None]
    results=Counter(x['status'] for n in ns for x in n['matched_results'])
    return dict(planned=len(rows),analyzed=len(read),main_sessions=sum(v['receipt_main_session_bound'] for v in ns),
        offered_trials=sum(bool(w['tool_offer_evidence']) for w in ws),wire_creation_events=sum(len(w['wire_creation_events']) for w in ws),
        wire_creation_trials=sum(bool(w['wire_creation_events']) for w in ws),native_calls=sum((v['native_create_calls'] or 0) for v in ns),
        native_results=dict(results),started_child_sessions=sum(len({c for _,c in n['child_session_links']}) for n in ns),
        seen_spawned_trials=sum(bool(v['child_session_links']) or bool((v['native_final_spawn_stats'] or {}).get('spawned')) for v in ns),
        declared_zero=sum((v['native_final_spawn_stats'] or {}).get('spawned')==0 for v in ns),
        observed_generations=sum(w['generation_requests'] for w in ws),exact_child_generations=sum(len(w['exact_child_requests']) for w in ws),
        unassigned_generations=sum(w['requests_without_unique_session'] for w in ws),known_worker_peaks=len(known_peaks),
        peak_distribution=dict(Counter(known_peaks)),http_overlap_trials=sum((w['observed_http_request_peak'] or 0)>1 for w in ws))


def markdown(report,path):
    rows=report['trials'];counts=report['by_product'];total=sum(v['analyzed'] for v in counts.values());names={'kiana':'Kiana','codex':'Codex CLI','claude-code':'Claude Code'}
    lines=['# 大型工程中的原生委派','',f"正式账本采样于 {report['source_utc']}。六个工程、两个模型、三款 CLI 各跑三轮，共 108 席。已有 {total} 席核对原生回执、会话和网关记录。其余席位的状态和缺证原因见逐席账。",'',
        '| 产品 | 已核席 / 计划 | 至少一次提供委派工具 | 响应请求创建次数 / 涉及席 | 原生工具返回成功 / 错误 | 观察到启动的席 | 客户端终态明确零启动的席 | 可核 worker 并发峰值的席 |',
        '|---|---:|---:|---:|---:|---:|---:|---:|']
    for p in formal.PRODUCTS:
        v=counts[p];results=v['native_results'];lines.append(f"| {names[p]} | {v['analyzed']} / {v['planned']} | {v['offered_trials']} | {v['wire_creation_events']} / {v['wire_creation_trials']} | {results.get('success',0)} / {results.get('error',0)} | {v['seen_spawned_trials']} | {v['declared_zero']} | {v['known_worker_peaks']} |")
    lines+=['','工具提供以真实生成请求的工具定义为据。创建请求来自该次模型响应；原生返回须匹配已确认会话中的调用 ID。启动以父子会话事件或原生终态统计为据。表中零表示该列没有观察到相应事件，零启动有专列记录。一个工程试次可以多次请求创建。','',
        '| 已观察到启动的原试次 | 工程原判定 | 创建请求 / 原生返回 | 父子链接数 | 已绑定运行的终态与历时 | 精确归属子请求数 | 实际 worker 并发峰值 |','|---|---|---:|---:|---|---:|---:|']
    for r in rows:
        if not r['analyzed']:continue
        n,w=r['native'],r['wire'];children={c for _,c in n['child_session_links']}
        if not children and not (n['native_final_spawn_stats'] or {}).get('spawned'):continue
        result=Counter(i['status'] for i in n['matched_results'])
        terminal={item['run_id']:item.get('terminal') for item in n['matched_results'] if item.get('run_id')}
        durations=[]
        for e in n['work_run_envelopes']:
            if e['work_run_started_at_ms'] is not None and e['work_run_finished_at_ms'] is not None:
                elapsed=(e['work_run_finished_at_ms']-e['work_run_started_at_ms'])/1000
                state={'failed':'失败','completed':'完成','cancelled':'取消'}.get(terminal.get(e['run_id']),'未知')
                durations.append(f'{state}，{elapsed:.3f} 秒')
        dur='、'.join(durations) or '未知';k=n['verified_worker_peak'];branch=r['model'].split('/')[-1]
        name='Dask' if r['task']==formal.DASK else r['task']
        outcome={'failed':'未通过','passed':'通过','unverified':'未核实','timeout':'超时'}.get(r['status'],r['status'])
        lines.append(f"| [{name} · {names[r['product']]} · {branch} · 第 {r['repeat']} 轮](<{r['receipt']['path']}>) | {outcome} | {len(w['wire_creation_events'])} / {result.get('success',0)} 成功、{result.get('error',0)} 错误 | {len(children)} | {dur} | {len(w['exact_child_requests'])} | {k if k is not None else '未知'} |")
    lines+=['','Work 历时取自已提交的运行账，需要匹配原生工具返回的运行 ID。缺少可绑定的子会话文件、起止记录或唯一的请求标识时，分别保留未知。只有能唯一对应已确认子会话的响应 ID 或工具调用 ID 才计入子请求。工具集合相似或 HTTP 时间窗重合均不足以证明归属。','',
        '逐席账另列同一试次内已记录的生成 HTTP 请求并发、未能唯一绑定会话的请求数、独立证据摘要及原始试次状态。耗时和并发仅描述本机这组模型与工具配置。正式主成绩沿用各工程独立验收。', '',
        f"[108 席逐项观察](<{path}>) · [正式账本](<{report['source']['path']}>)"]
    return '\n'.join(lines)+'\n'


def main():
    p=argparse.ArgumentParser(description=__doc__);p.add_argument('--data-root',type=Path,default=Path('/data/kiana-evals'))
    p.add_argument('--source',type=Path);p.add_argument('--json',type=Path);p.add_argument('--cache',type=Path);p.add_argument('--markdown',type=Path,default=ROOT/'target/kiana-eval-reports/three-way-engineering-delegation.md');a=p.parse_args()
    data=a.data_root.resolve();source=(a.source or data/'reports/formal-900-live.json').resolve();dest=(a.json or data/'reports/engineering-delegation-108.json').resolve();md=a.markdown.resolve()
    cached=(a.cache or data/'reports/engineering-delegation-cache.json').resolve()
    require(len({source,dest,md,cached})==4 and all(not x.is_relative_to(data/d) for x in (dest,md,cached) for d in ('runs','wiretap','datasets')),'report would overwrite evidence')
    prior=json.loads(cached.read_bytes()) if cached.is_file() else {}
    result=build(source,data,prior);rows=result['trials'];result['by_product']={p:aggregate([r for r in rows if r['product']==p]) for p in formal.PRODUCTS};result['by_model_product']={m:{p:aggregate([r for r in rows if (r['model'],r['product'])==(m,p)]) for p in formal.PRODUCTS} for m in formal.MODELS}
    formal.write(cached,json.dumps(prior,separators=(',',':'),allow_nan=False)+'\n')
    formal.write(dest,json.dumps(result,ensure_ascii=False,indent=2,allow_nan=False)+'\n');formal.write(md,markdown(result,dest))
    print(json.dumps({p:r['analyzed'] for p,r in result['by_product'].items()}))


if __name__=='__main__':main()
