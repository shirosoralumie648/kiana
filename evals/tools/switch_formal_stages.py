"""Recompute the strict formal Work checkpoint breakdown from frozen plans and native receipts."""
import argparse
from collections import Counter
from datetime import datetime, timezone
import hashlib
from itertools import product
import json
from pathlib import Path
import re
from uuid import UUID

import switch_operations
from eval_manifest import index_plan
from formal_report import MODELS, PRODUCTS, Snapshot, digest_file, require, write

SUITE = 'work-switch-formal-v1'
FAMILIES = {'routine':'日常切换', 'conflict':'规则冲突', 'changing-state':'状态变更',
            'restart-and-investigation':'重启与调查'}
ORDER = {'serial':('a-start','a-done','b-done'), 'switch':('a-start','b-done','a-done')}
PHASE = {'a-start':'a-start','b-done':'b-done','final':'a-done'}
STAGES = ('a-start','b-done','a-done','final')
CN = {'a-start':'A 首次','b-done':'B','a-done':'A 再次','final':'独立终验'}
RETURN = {'verified':'已切回原 A','withheld':'尚未切回即中止','unknown':'切回未证实','serial':'串行'}
TERMINAL = {'completed','checkpoint_failed','agent_timeout','client_error','infra_error'}


def blank_stages():
    return {stage:{'delivery':'unknown','passed':None,'failed_checks':[]} for stage in STAGES}


def verdict(grade, phase):
    require(grade.get('phase') == phase and type(grade.get('passed')) is bool, 'invalid grader phase or outcome')
    checks = grade['checks']
    require(isinstance(checks,list) and len(checks)>0 and all(
        isinstance(c,dict) and type(c.get('passed')) is bool and isinstance(c.get('id'),str) for c in checks),
        'invalid independent check list')
    require(all(c['passed'] for c in checks) == grade['passed'], 'grader result disagrees with check list')
    def label(text):
        if re.fullmatch(r'[A-Za-z0-9][A-Za-z0-9_.-]{0,95}',text):
            return text
        return 'check-'+hashlib.sha256(text.encode()).hexdigest()[:12]
    return {'delivery':'confirmed','passed':grade['passed'],
            'failed_checks':[label(c['id']) for c in checks if not c['passed']]}


def returned(condition, product_name, turns, stages):
    if condition=='serial':
        return 'serial'
    end=turns.get('a-done')
    if not end:
        return 'withheld' if stages['a-done']['delivery']=='withheld' else 'unknown'
    a,b = turns['a-start'],turns['b-done']
    same_a = end['session_id'] == a['session_id'] and end['resumed'] and not a['resumed']
    if product_name == 'kiana':
        isolated_b = (a['session_id']==b['session_id'] and b['resumed'] and b['work_id']!=a['work_id']
                      and end['work_id']==a['work_id'])
    else:
        isolated_b = a['session_id'] != b['session_id'] and not b['resumed']
    return 'verified' if same_a and isolated_b else 'unknown'


def analyze(raw, condition, client):
    status=raw['status']
    require(status in TERMINAL|{'running'} and raw.get('checkpoint_policy','strict')=='strict'
            and 'delivery_attempts' not in raw, 'unsupported status or checkpoint policy')
    order=ORDER[condition]
    sequence=[PHASE[t['event']] for t in raw['turns']]
    require(sequence==list(order[:len(sequence)]),'native event order differs from frozen condition')
    stages=blank_stages()
    turns={}
    first=None
    for phase,t in zip(sequence,raw['turns']):
        require(first is None and all(stages[k]['passed'] is True for k in order[:order.index(phase)]),
                'frozen controller advanced past rejected or ungraded milestone')
        require(t['product']==client and t['work']==('B' if phase=='b-done' else 'A') and type(t['resumed']) is bool,
                'native turn identity mismatch')
        UUID(t['session_id'])
        if client=='kiana':
            require(t['channel']=='main' and type(t['work_id']) is int and t['work_id']>0,'invalid Work attestation')
        else:
            require(t['channel']==t['work'] and t.get('work_id') is None,'invalid native channel')
        turns[phase]=t
        stages[phase]['delivery']='confirmed'
        if 'checkpoint' in t:
            stages[phase]=verdict(t['checkpoint'],phase)
            if not stages[phase]['passed']:
                first=phase
    if status=='checkpoint_failed':
        require(first is not None and raw.get('reward')==0 and raw.get('final') is None,
                'early stop lacks a rejected milestone')
        for phase in (*order[order.index(first)+1:],'final'):
            stages[phase]['delivery']='withheld'
    elif status=='completed':
        require(len(sequence)==3 and all(stages[s]['passed'] is True for s in order),
                'completion without three accepted milestones')
        stages['final']=verdict(raw['final'],'final')
        require(type(raw.get('reward')) is int and raw['reward']==int(stages['final']['passed']),
                'final reward differs from independent verdict')
        if not stages['final']['passed']:
            first='final'
    else:
        require(first is None and raw.get('reward') is None and raw.get('final') is None,
                'in-progress or error receipt has conflicting verdict')
    boundary=None
    if status=='agent_timeout':
        if sequence and stages[sequence[-1]]['passed'] is None:
            boundary={'stage':sequence[-1],'operation':'checkpoint'}
        elif len(sequence)==3:
            boundary={'stage':'final','operation':'independent_grader'}
        else:
            boundary={'stage':order[len(sequence)],'operation':'before_native_confirmation'}
    return {'status':status,'stages':stages,'first_failure':first,'return_to_a':returned(condition,client,turns,stages),
            'timeout_boundary':boundary}


def summarize(rows):
    stages={}
    for stage in STAGES:
        values=[r['stages'][stage] for r in rows]
        counts=Counter(v['delivery'] for v in values)
        stages[stage]=dict(confirmed=counts['confirmed'],graded=sum(v['passed'] is not None for v in values),
                           failed=sum(v['passed'] is False for v in values),withheld=counts['withheld'],unknown=counts['unknown'])
    bad=[r for r in rows if r['first_failure']]
    return dict(planned=len(rows),status=dict(Counter(r['status'] for r in rows)),stages=stages,
                first_failure={s:sum(r['first_failure']==s for r in bad) for s in STAGES},
                failed=len(bad),return_at_failure=dict(Counter(r['return_to_a'] for r in bad)),
                timeouts=sum(r['status']=='agent_timeout' for r in rows),
                timeout_boundaries=dict(Counter(r['timeout_boundary']['stage']+'/'+r['timeout_boundary']['operation']
                    for r in rows if r['timeout_boundary'])))


def build(root):
    start=datetime.now(timezone.utc).isoformat()
    snap=Snapshot()
    planpath, ledgerpath=root/'plan.json',root/'trial_plan.json'
    plan,ledger=snap.read(planpath),snap.read(ledgerpath)
    require(plan and ledger and plan.get('suite')==SUITE and plan.get('checkpoint_policy','strict')=='strict'
            and plan['planned_trials']==432 and plan['reasoning_effort']=='high'
            and set(plan['model_profiles'])==set(MODELS) and ledger['run_id']==root.name,
            'requires the original strict 432-cell high formal cohort')
    driver=root/'runner/tools/run_native_switch.py'
    require(digest_file(driver)==plan['runner']['tools/run_native_switch.py'],'frozen controller digest mismatch')
    tasks={t['task']:t for t in plan['tasks']}
    require(len(tasks)==len(plan['tasks'])==12 and Counter(t['family'] for t in tasks.values())
            == Counter({k:3 for k in FAMILIES}), 'expected three tasks in each of four families')
    blocks={(b['task'],b['model'],b['repeat']):b for b in plan['blocks']}
    require(len(blocks)==len(plan['blocks'])==72 and set(blocks)==set(product(tasks,MODELS,range(1,4)))
            and len({b['id'] for b in blocks.values()})==72, 'invalid block matrix')
    for b in blocks.values():
        require(re.fullmatch(r'[A-Za-z0-9_-][A-Za-z0-9_.-]*',b['id']) and b['directory']==tasks[b['task']]['directory']
                and Counter(b['products'])==Counter(PRODUCTS) and Counter(b['conditions'])==Counter(ORDER.keys()),
                'invalid six-cell block')
    trials=list(index_plan(ledger).values())
    expected=set(product(tasks,MODELS,range(1,4),PRODUCTS,ORDER))
    require(len(trials)==len(expected)==432, 'invalid trial count')
    rows=[]
    local_digests={}
    for t in trials:
        model=t['suite'].removeprefix(SUITE+'/')
        k=t['task'],model,t['repeat'],t['product'],t['condition']
        require(t['suite']==SUITE+'/'+model and k in expected,'duplicate or foreign trial')
        expected.remove(k)
        b=blocks[k[:3]]
        task=tasks[t['task']]
        path=root/b['id']/t['product']/t['condition']/'receipt.json'
        row=dict(trial_id=t['trial_id'],task=t['task'],title=task['directory'],family=task['family'],model=model,
                 repeat=t['repeat'],product=t['product'],condition=t['condition'],receipt=str(path),receipt_sha256=None,
                 status='unobserved',stages=blank_stages(),first_failure=None,return_to_a='unknown' if
                 t['condition']=='switch' else 'serial',timeout_boundary=None)
        if path.exists():
            try:
                require(path.resolve().is_relative_to(root), 'receipt outside source run')
                local=root/b['id']/'plan.json'
                block=snap.read(local)
                local_digests[str(local)]=snap.sha(local)
                require(block and block['task']==t['task'] and block['model']==model and block['suite']==SUITE
                        and block.get('checkpoint_policy','strict')=='strict' and block['suite_sha256']==task['sha256']
                        and all(block[s]==plan[s] for s in ('reasoning_effort','image','timeout_seconds','network'))
                        and Counter((v['product'],v['condition']) for v in block['trials'])==Counter(product(PRODUCTS,ORDER)),
                        'local block configuration mismatch')
                raw=snap.read(path)
                row['receipt_sha256']=snap.sha(path)
                require(raw and all(raw[s]==row[s] for s in ('task','model','product','condition'))
                        and raw['wiretap_tag']==f"{b['id']}__{t['product']}__{t['condition']}"
                        and raw['image']==plan['image'] and raw['timeout_seconds']==plan['timeout_seconds'],
                        'receipt configuration mismatch')
                row.update(analyze(raw,t['condition'],t['product']))
            except (ValueError,TypeError,KeyError,AttributeError,OSError) as error:
                # Broken artifacts remain in the denominator; private exception strings from receipts are never exported.
                row.update(status='evidence_review',review_type=type(error).__name__)
        rows.append(row)
    groups=[dict(model=m,product=p,condition=c,**summarize([r for r in rows if (r['model'],r['product'],r['condition'])==(m,p,c)]))
            for m,p,c in product(MODELS,PRODUCTS,ORDER)]
    families={family:summarize([r for r in rows if r['family']==family]) for family in FAMILIES}
    examples=[]
    for family in FAMILIES:
        failed=[r for r in rows if r['family']==family and r['first_failure']]
        # Use at most two cases in ledger order, preferring different failure stages.
        if failed:
            examples.append(failed[0]['trial_id'])
            other=next((r for r in failed if r['first_failure']!=failed[0]['first_failure']),None)
            if other:
                examples.append(other['trial_id'])
    return dict(schema_version=1,suite=SUITE,checkpoint_policy='strict',read_started_at=start,
        read_finished_at=datetime.now(timezone.utc).isoformat(),source_run=str(root),
        source_sha256={str(planpath):snap.sha(planpath),str(ledgerpath):snap.sha(ledgerpath),
                       str(driver):plan['runner']['tools/run_native_switch.py'],**local_digests},
        totals=summarize(rows),by_product_model_condition=groups,by_family=families,example_trial_ids=examples,cells=rows)


def markdown(data, json_path):
    t=data['totals']
    status=t['status']
    lines=['# 正式 Work 切换评测的失效阶段','',
           f"截至 {data['read_finished_at']}，冻结的 432 格中有 {status.get('completed',0)} 格进入并完成独立终验，"
           f"{status.get('checkpoint_failed',0)} 格在中间验收失败后停止。"
           f"独立终验失败 {t['stages']['final']['failed']} 格，超时 {t['timeouts']} 格，"
           f"{status.get('running',0)} 格有进行中的回执，{status.get('unobserved',0)} 格尚无回执。"
           f"另外有 {sum(status.get(s,0) for s in ('client_error','infra_error','evidence_review'))} 格为客户端、基础设施或证据异常。",
           '', '## 三方按模型与任务顺序的阶段计数','',
           '每格依次列出 **已确认投递 / 已验 / 失败**。用户阶段以原生 CLI 确认回合为投递证据。'
           '最后一列阶段是控制器的独立验收，以收到验收回执确认已进入。'
           'serial 的顺序是 A 首次、A 再次、B，switch 的顺序是 A 首次、B、A 再次。','',
           '| 产品 | 模型 | 顺序 | 计划 | A 首次 | B | A 再次 | 独立终验 | 首次失败时切回情况 | 超时 |',
           '|---|---|---|---:|---:|---:|---:|---:|---|---:|']
    for g in data['by_product_model_condition']:
        cells=[f"{g['stages'][s]['confirmed']}/{g['stages'][s]['graded']}/{g['stages'][s]['failed']}" for s in STAGES]
        returns='、'.join(f'{RETURN[k]} {v}' for k,v in g['return_at_failure'].items()) or '—'
        lines.append('| '+' | '.join([g['product'],g['model'].split('/')[-1],g['condition'],str(g['planned']),
                                        *cells,returns,str(g['timeouts'])])+' |')
    lines.extend(['','“已切回原 A”要求 B 已完成原生回合，并且 A 再次使用首次 A 的原会话。'
                  'Kiana 还须从不同的 B Work 回到同一个 A Work。串行组单列。'
                  '严格检查点会阻止后续阶段，因此每格最多计一次验收失败。运行中、证据缺失、超时和未投递均单列。','',
                  '## 四个任务族的首个失败','',
                  '| 任务族 | 计划 | 首次失败总数 | A 首次 | B | A 再次 | 独立终验 | 终验已验 | 超时 |',
                  '|---|---:|---:|---:|---:|---:|---:|---:|---:|'])
    for family,g in data['by_family'].items():
        lines.append('| '+' | '.join([FAMILIES[family],str(g['planned']),str(g['failed']),
                                      *[str(g['first_failure'][s]) for s in STAGES],
                                      str(g['stages']['final']['graded']),str(g['timeouts'])])+' |')
    if 'native_operations' in data:
        lines.extend(switch_operations.markdown(data['native_operations']))
    lines.extend(['','## 可复核个案','',
                  '每族按冻结试次顺序选择首例，再选另一失效阶段的首例。验收标签来自外部 grader。',''])
    by_id={r['trial_id']:r for r in data['cells']}
    if not data['example_trial_ids']:
        lines.append('当前快照尚无可复核的失败判定。')
    for ident in data['example_trial_ids']:
        r=by_id[ident]
        stage=r['first_failure']
        labels='、'.join(f"`{label}`" for label in r['stages'][stage]['failed_checks'])
        lines.append(f"- **{FAMILIES[r['family']]} · {r['title']}**。{r['product']}，{r['model'].split('/')[-1]}，"
                     f"{r['condition']}，第 {r['repeat']} 次。首个失败出现在{CN[stage]}。"
                     f"验收标签 {labels}。{RETURN[r['return_to_a']]}。[原始回执]({r['receipt']})")
    lines.extend(['',f"逐格未投递与未知、超时边界及来源 SHA-256 见[机器可读快照]({json_path})。"
                  f"[冻结清单]({data['source_run']}/plan.json) · [432 格账本]({data['source_run']}/trial_plan.json)",''])
    return '\n'.join(lines)


def main():
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--run',type=Path,default=Path('/data/kiana-evals/runs/work-switch-formal-high-dec01-a'))
    parser.add_argument('--json',type=Path,required=True)
    parser.add_argument('--markdown',type=Path,required=True)
    args=parser.parse_args()
    root=args.run.resolve()
    dst=[p.resolve() for p in (args.json,args.markdown)]
    require(len(set(dst))==2 and all(not p.is_relative_to(root) for p in dst),'write two separate snapshots outside source run')
    data=build(root)
    switch_operations.attach(data, root.parent.parent/'reports/work-switch-formal-sealed-432.json')
    write(dst[0],json.dumps(data,ensure_ascii=False,indent=2)+'\n')
    write(dst[1],markdown(data,dst[0]))
    print(json.dumps(data['totals'],ensure_ascii=False))


if __name__=='__main__':
    main()
