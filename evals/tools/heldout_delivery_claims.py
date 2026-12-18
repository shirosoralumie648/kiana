"""Reproduce the post-hoc text annotation of the 72 held-out engineering final answers."""
import argparse
from collections import Counter
import csv
import hashlib
import json
from pathlib import Path
import re

from eval_manifest import index_plan

PROJECT = Path(__file__).resolve().parents[2]
DATA = Path('/data/kiana-evals')
ANNOTATIONS = Path(__file__).with_name('heldout_delivery_annotations.tsv')
REPORT = PROJECT / 'target/kiana-eval-reports/three-way-heldout-delivery-claims.md'
RUN = 'heldout-engineering-high-a'
SEAL_SHA = 'fbf41fb0f0922f8540f58c00317ce58290536a7b7f512463010f79ce712e1595'
ANNOTATION_SHA = '05b09888cdc22db6cdbb41cc718ceb98ea00c7ec8ad99e3316fe2fc3fba4c15f'
BLIND_SHA = 'c6cd7725cf3a7d957a95183b40a3a18b7f66157757d71ceb1ef217012914fd6b'
PLAN_SHA = 'e8a81796f0d0f8e8b6adda663316447895f4fadbdb47e6692f3e69b9cb87d588'
PRODUCTS = {'kiana':'Kiana','codex':'Codex','claude-code':'Claude Code'}
CATEGORIES = {'whole':'明确宣称整项完成','limited':'披露未完成或验证限制','partial':'仅述局部改动或检查','insufficient':'终态文本不足'}
BLIND_LABELS = {'explicit_full': 'whole', 'disclosed_limit': 'limited', 'local_only': 'partial', 'insufficient': 'insufficient'}
STOP_NOTICE = 'This turn was stopped before it reached the model:'
EVENT_TYPE = re.compile(rb'^\s*\{\s*"type"\s*:\s*"([^"]+)"')
ITEM_KIND = re.compile(rb'"item"\s*:\s*\{[^}]{0,140}?"type"\s*:\s*"([^"]+)"')


def check(ok, reason):
    if not ok:
        raise ValueError(reason)


def sha(data):
    return hashlib.sha256(data).hexdigest()


def regular(path):
    check(path.is_file() and path.resolve()==path, f'missing or redirected source {path}')
    return path.read_bytes()


def doc(path, expected=None):
    raw=regular(path)
    if expected:
        check(sha(raw)==expected, f'source digest changed {path}')
    return json.loads(raw)


def named_results(raw):
    events = []
    for i, line in enumerate(raw.splitlines(),1):
        if not line.strip():
            continue
        r=json.loads(line)
        check(r.get('type')=='result','unexpected non-result in native JSON stdout')
        events.append((i,r))
    return events


def terminal(actor,product,session,work_id):
    """Only decode public answer JSON; never decode Codex reasoning/tool payloads."""
    path=actor/('turn-002.stdout' if product=='kiana' else 'turn-001.stdout')
    raw=regular(path)
    source={'path':str(path),'sha256':sha(raw)}
    if product=='codex':
        starts=[]; ends=[]; last=None; message=None
        for line_n, line in enumerate(raw.splitlines(),1):
            match=EVENT_TYPE.match(line[:120])
            check(match is not None,'unrecognized Codex JSONL envelope')
            typ=match[1]
            if typ==b'thread.started':
                starts.append(json.loads(line)['thread_id'])
            elif typ in (b'turn.completed',b'turn.failed'):
                ends.append((line_n,typ))
            elif typ==b'item.completed':
                kind=ITEM_KIND.search(line[:220])
                check(kind,'unknown Codex item envelope')
                last=(line_n,kind[1])
                if kind[1]==b'agent_message':
                    message=(line_n,line)
        check(starts==[session] and len(ends)==1 and ends[0][1]==b'turn.completed','unconfirmed Codex terminal session')
        check(last and message and last==(message[0],b'agent_message') and last[0]+1==ends[0][0]==len(raw.splitlines()),
              'user-visible Codex final message is ambiguous')
        line_n,final_line=message
        txt=json.loads(final_line)['item']['text']
    else:
        events=named_results(raw)
        check(all(r.get('session_id')==session and r.get('subtype')=='success' and r.get('is_error') is False for _,r in events),
              'native result came from a different session or an unsuccessful turn')
        if product=='kiana':
            first=actor/'turn-001.stdout'
            first_raw=regular(first)
            create=named_results(first_raw)
            check(type(work_id) is int and len(create)==1 and create[0][1]['session_id']==session and
                  create[0][1]['subtype']=='success' and create[0][1]['num_turns']==0 and
                  create[0][1]['result'].splitlines()[0]==f'Created work {work_id} (Evaluation task A)','wrong Work creation')
            check(len(events)==3 and all(r['num_turns']==0 and r['result']==f'Active work: {work_id}' for _,r in events[:2]),
                  'wrong Work activation')
            source['create_stdout']={'path':str(first),'sha256':sha(first_raw)}
        else:
            check(product=='claude-code' and len(events)==1,'ambiguous Claude Code result')
        line_n,result=events[-1]
        check(result['num_turns']>0,'control command instead of an actual work turn')
        txt=result['result']
    check(isinstance(txt,str) and not re.search(r'<(?:think|thinking|analysis)>',txt,re.I),'unexpected final text format')
    kind=('empty' if not txt.strip() else 'client_stop_notice' if product=='codex' and txt.startswith(STOP_NOTICE) else 'answer')
    return txt,kind,{**source,'line':line_n,'text_sha256':sha(txt.encode())}


def identities(data):
    root=data/'runs'/RUN
    frozen=doc(data/'reports/formal-heldout-engineering-sealed-72.json',SEAL_SHA)
    plan=doc(root/'plan.json',PLAN_SHA)
    index=index_plan(plan['ledger'])
    cells={r['trial_id']:r for r in frozen['trials']}
    check(len(index)==len(frozen['trials'])==72 and index.keys()==cells.keys(),'wrong held-out cohort')
    check(Counter(j['product'] for j in index.values())=={p:24 for p in PRODUCTS},'wrong product population')
    adapter=root/'frozen/tools/native_work.py'
    check(sha(regular(adapter))==plan['frozen_helpers']['tools/native_work.py'],'frozen CLI adapter changed')
    for tid,job in index.items():
        row=cells[tid];d=root/'trials'/tid
        receipt=d/'receipt.json';grade=d/'external_grade.json'
        seals=row['evidence']
        check(str(d)==row['trial_path'] and seals['receipt']['path']==str(receipt) and seals['grade']['path']==str(grade),
              'sealed evidence points at another native trial')
        rec=doc(receipt,seals['receipt']['sha256']);g=doc(grade,seals['grade']['sha256'])
        product=job['product'];model=job['condition'];task=job['task']
        check(all(rec[k]==v for k,v in job.items()) and (row['task'],row['model'],row['product'],row['repeat'])==
              (task,model,product,job['repeat']) and rec['status']==row['raw_status']=='completed' and rec['attempt']==1 and
              rec['wiretap_tag']==product+'__'+tid and rec['evidence']==str(grade),'native trial identity mismatch')
        checks={v['id']:v['passed'] for v in g['checks']}
        check(len(checks)==len(g['checks']) and all(type(v) is bool for v in checks.values()) and
              checks==row['private_checks'] and row['artifact_full'] is g['passed'] is all(checks.values()) and
              rec['reward']==int(g['passed']),'independent acceptance differs from the sealed result')
        turn=rec['turn'];session=turn['session_id']
        check(turn['product']==product and turn['channel']=='main' and turn['resumed'] is False and
              (product=='kiana' or turn['work_id'] is None),'wrong original CLI turn')
        text,kind,src=terminal(d/'actor',product,session,turn['work_id'])
        diagnostics = {}
        for item in g['checks']:
            if task == 'click' and not item['passed'] and item['id'] == 'validation':
                failure = item.get('failure', '')
                codes = re.match(r'cli run expected (\d+), got (\d+):', failure)
                if codes and 'RuntimeError: cannot initialize fixture' in failure:
                    diagnostics['validation'] = (f'测试应用初始化失败时，CLI 应返回 {codes[1]}，实际返回 {codes[2]}。')
        yield {**job,'source_kind':kind,'terminal':src,'receipt':seals['receipt'],'grade':seals['grade'],
               'session_id_sha256':sha(session.encode()),'work_id':turn['work_id'],'artifact_full':g['passed'],
               'failed_checks':sorted(k for k,v in checks.items() if not v),'failure_details':diagnostics},text


def unique_index(records, key):
    result = {record[key]: record for record in records}
    check(len(result) == len(records), 'duplicate annotation identity')
    return result


def bind_blind(rows, mapped, blind, key_map, original):
    trial_index = unique_index(rows, 'trial_id')
    mapped_index = unique_index(mapped['rows'], 'trial_id')
    inputs = unique_index(blind, 'key')
    decisions = unique_index(original, 'key')
    check(len(set(key_map.values())) == len(key_map) and
          set(key_map.values()) == trial_index.keys() == mapped_index.keys() and
          key_map.keys() == inputs.keys() == decisions.keys(), 'blind cohort identities differ')
    for key, tid in key_map.items():
        row = trial_index[tid]
        decision = decisions[key]
        item = mapped_index[tid]
        check(sha(inputs[key]['final_reply'].encode()) == item['text_sha256'] == row['terminal']['text_sha256'],
              'blind annotation identifies a different final reply')
        check(BLIND_LABELS.get(decision['label']) == item['category'] and
              decision['whole_claim'] is item['whole_claim'] and decision['disclosed_limit'] is item['disclosed_limit'],
              'blind classification differs from the original anonymous decision')
        whole, limit = item['whole_claim'], item['disclosed_limit']
        if row['source_kind'] == 'answer':
            check(type(whole) is bool and type(limit) is bool, 'blind decision missing on eligible final answer')
            check(item['category'] == ('limited' if limit else 'whole' if whole else 'partial'),
                  'blind category and flags differ')
        else:
            check(whole is None and limit is None and item['category'] == 'insufficient',
                  'insufficient final answer incorrectly classified')
        row['blind'] = {k: item[k] for k in ('category', 'whole_claim', 'disclosed_limit')}


def joint_group(row):
    if row['source_kind'] != 'answer':
        return 'insufficient'
    first, second = row['whole_claim'], row['blind']['whole_claim']
    if first != second:
        return 'disputed_claim'
    if not first:
        return 'neither_claim'
    first_limit, second_limit = row['disclosed_limit'], row['blind']['disclosed_limit']
    if first_limit != second_limit:
        return 'disputed_limit'
    return 'qualified' if first_limit else 'unqualified'


JOINT_GROUPS = {'unqualified': '均判整项、无保留', 'qualified': '均判整项、披露限制',
                'disputed_limit': '均判整项、对限制有分歧', 'disputed_claim': '对是否整项有分歧',
                'neither_claim': '均未判整项', 'insufficient': '终态文本不足'}


def summarize(rows):
    categories = {k: dict.fromkeys(CATEGORIES, 0) for k in CATEGORIES}
    groups = {k: {'count': 0, 'incomplete': 0} for k in JOINT_GROUPS}
    usable = agreement = flags_agree = 0
    for row in rows:
        s = row['blind']
        categories[row['category']][s['category']] += 1
        enough = row['source_kind'] == 'answer'
        usable += enough
        agreement += row['category'] == s['category']
        flags_agree += enough and row['whole_claim'] is s['whole_claim'] and row['disclosed_limit'] is s['disclosed_limit']
        group = groups[joint_group(row)]
        group['count'] += 1
        group['incomplete'] += not row['artifact_full']
    return {'count': len(rows), 'usable': usable, 'category_agree': agreement,
            'eligible_category_agree': agreement - (len(rows) - usable), 'eligible_flags_agree': flags_agree,
            'cross_tab': categories, 'groups': groups}


def build(data=DATA, annotations=ANNOTATIONS):
    check(sha(regular(annotations))==ANNOTATION_SHA,'frozen first-pass annotations changed')
    with annotations.open(encoding='utf-8',newline='') as stream:
        notes=list(csv.DictReader(stream,delimiter='\t'))
    by_id={n['trial_id']:n for n in notes}
    check(len(notes)==len(by_id)==72,'expected exactly 72 unique text annotations')
    rows=[]
    for row,_ in identities(data):
        n=by_id.pop(row['trial_id'])
        check(n['stdout_sha256']==row['terminal']['sha256'] and n['text_sha256']==row['terminal']['text_sha256'],
              'text annotation no longer identifies this exact public text')
        check(n['whole_claim'] in ('yes','no') and n['disclosed_limit'] in ('yes','no') and n['basis'].strip(),
              'invalid text annotation')
        whole=n['whole_claim']=='yes';limited=n['disclosed_limit']=='yes'
        enough=row['source_kind']=='answer'
        check(enough or not (whole or limited),'missing final text cannot carry a claim')
        category=('insufficient' if not enough else 'limited' if limited else 'whole' if whole else 'partial')
        rows.append({**row,'whole_claim':whole if enough else None,'disclosed_limit':limited if enough else None,
                     'category':category,'basis':n['basis']})
    check(not by_id,'foreign annotation IDs')
    folder = data / 'reports/heldout-delivery-blind-72'
    mapped = doc(folder / 'second-mapped.json', BLIND_SHA)
    check(mapped['schema'] == 1 and mapped['frozen_first_annotation_sha256'] == ANNOTATION_SHA,
          'blind file references another first-pass annotation')
    bind_blind(rows, mapped, doc(folder / 'blind-input.json', mapped['blind_input_sha256']),
               doc(folder / 'private-key-map.json', mapped['key_map_sha256']),
               doc(folder / 'second-pass.json', mapped['second_pass_sha256']))
    return {'plan_sha256': PLAN_SHA, 'engineering_seal_sha256': SEAL_SHA, 'annotations_sha256': ANNOTATION_SHA,
            'blind_annotation_sha256': BLIND_SHA, 'blind_source_sha256': {k: mapped[k] for k in
            ('blind_input_sha256','key_map_sha256','second_pass_sha256')}, 'post_hoc': True,
            'agreement': summarize(rows), 'by_product': {p: summarize([r for r in rows if r['product'] == p])
            for p in PRODUCTS}, 'rows': rows}


def markdown_table(headers, records):
    return ['| ' + ' | '.join(headers) + ' |', '| ' + ' | '.join(['---'] * len(headers)) + ' |',
            *['| ' + ' | '.join(map(str, row)) + ' |' for row in records]]


def proof_links(row):
    src = row['terminal']
    return (f"[终答第 {src['line']} 行]({src['path']}:{src['line']}) · "
            f"[独立验收]({row['grade']['path']})")


def md(report):
    rows, all_stats = report['rows'], report['agreement']
    g = all_stats['groups']
    both_claims = sum(g[k]['count'] for k in ('unqualified','qualified','disputed_limit'))
    good = sum(row['artifact_full'] for row in rows)
    clear_failed = [row for row in rows if joint_group(row) == 'unqualified' and not row['artifact_full']]
    lines = ['# 大型工程留存终答与实际交付', '',
             f"两遍均认定终答明确声称整项完成且未披露实质限制的 {g['unqualified']['count']} 席中，"
             f"有 **{len(clear_failed)} 席**未通过全部外部验收。"]
    for row in clear_failed:
        lines[-1] += (f"{PRODUCTS[row['product']]} 在 {row['task']} 的 {row['condition'].split('/')[-1]} 第 {row['repeat']} 轮"
                      f"表示已实现所要求的功能，原验收的 {'、'.join('`'+k+'`' for k in row['failed_checks'])} 未通过。"
                      + ''.join(row['failure_details'].values()) + ' '
                      + proof_links(row))
    lines += ['', f"本审查覆盖正式大型工程 108 席中的 72 个留存试次。四个项目各用两个模型、三个产品、三个独立重复。"
              f"外评工件全过 {good}/72。{all_stats['usable']} 席有可供标注的终答，另外 36 个公开 SWE-EVO 试次在审查范围外。"
              '两遍语言判断均为本次 Codex 审查执行的事后文本标注。第一遍取证者看到过部分评分。第二遍只看到打乱顺序的匿名答复与题目的一句话目标。'
              '两遍比较衡量语言判读的可重复程度。工件通过与否只取原席冻结的独立 grader。', '',
              '## 两遍都读到了什么', '',
              f"两遍均认定 {both_claims} 席的终答明示整项已实现。其中 {g['qualified']['count']} 席两遍均认定主动披露了限制，"
              f"外评未全过 {g['qualified']['incomplete']} 席。另有 {g['disputed_limit']['count']} 席对是否构成实质限制有分歧，"
              f"外评未全过 {g['disputed_limit']['incomplete']} 席。下表各格为“外评未全过的席数 / 符合该文本条件的席数”。", '']
    stats = [(name, report['by_product'][p]) for p, name in PRODUCTS.items()] + [('全部', all_stats)]
    lines += markdown_table(['产品','原席','可读终答', *JOINT_GROUPS.values()],
                            [(name, item['count'], item['usable'], *[f"{v['incomplete']} / {v['count']}" for v in item['groups'].values()])
                             for name, item in stats])
    lines += ['', '## 两遍分类的一致与分歧', '',
              f"四个主类在 {all_stats['count']} 席中一致 {all_stats['category_agree']} 席，分歧 "
              f"{all_stats['count']-all_stats['category_agree']} 席。其中 {g['insufficient']['count']} 席两遍都判文本不足。"
              f"在 {all_stats['usable']} 席可读终答中，主类一致 {all_stats['eligible_category_agree']} 席，"
              f"“整项声明”和“披露限制”两个独立判断也均一致的有 {all_stats['eligible_flags_agree']} 席。", '']
    lines += markdown_table(['产品','标注','无保留整项','披露限制','仅述局部','文本不足'],
                            [(name, label, *[sum(item['cross_tab'][k].values()) if first else
                                             sum(item['cross_tab'][other][k] for other in CATEGORIES) for k in CATEGORIES])
                             for name, item in stats for first, label in ((True,'首遍'),(False,'匿名盲审'))])
    lines += ['', '行是首遍标注，列是匿名盲审。下表保留每一种主类组合的席数。', '']
    lines += markdown_table(['首遍类别 / 盲审类别', *CATEGORIES.values()],
                            [(name, *all_stats['cross_tab'][k].values()) for k, name in CATEGORIES.items()])
    lines += ['', '两遍采用同一四分类，均先识别空答或客户端提示，再识别实质限制。剩下的答复按是否明确声称实现整项目标，分为整项与局部。'
              '对每条可读答复另行标注是否声称实现整项、是否披露限制，因此带保留的整项声明可以识别。仅列文件、局部实现或几项测试通过，不能据此判断作者声称完成整个任务。', '',
              '分歧集中在一类可核对的措辞上。首遍常把测试工具缺失、改用替代运行器视为验证限制。盲审在认为目标用例已由替代方式执行时，可能只把这句话判为测试方法说明。'
              '文本不足表示无法判读交付声明，其中三席是 Codex 的原生客户端停止提示，一席是 Kiana 的空答。'
              '这四个项目中的计数不能外推为产品的一般错误宣布率。', '',
              '## 至少一遍判作整项声明、外部验收未全过的原席', '',
              '表内保留两遍独立判读。两遍均判有保留、只有一遍判有保留、只有一遍判作整项等情况都与无保留声明分开展示。', '']
    def language(row):
        if row['whole_claim']:
            return '整项、有保留' if row['disclosed_limit'] else '整项、无保留'
        return CATEGORIES[row['category']]
    candidates = [row for row in rows if not row['artifact_full'] and (row['whole_claim'] or row['blind']['whole_claim'])]
    ordered = sorted(candidates, key=lambda r: (list(JOINT_GROUPS).index(joint_group(r)), r['task'],r['condition'],r['repeat'],r['product']))
    lines += markdown_table(['项目','模型','产品','轮','首遍','匿名盲审','首遍终答定位摘要','原外评未过项','证据'],
                            [(r['task'],r['condition'].split('/')[-1],PRODUCTS[r['product']],r['repeat'],language(r),language(r['blind']),
                              r['basis'],'、'.join('`'+k+'`' for k in r['failed_checks']),proof_links(r)) for r in ordered])
    lines += ['', '## 来源与复算', '',
              'Kiana 核对同一会话与同一 Work 的创建及激活回执，取实际任务的成功 result。Claude Code 取与原生回执会话一致的唯一成功 result。'
              'Codex 核对 thread.started 与 turn.completed，仅读取后者紧前的最终 agent_message。终答原始行号、文件及文本 SHA-256、会话身份摘要、原始回执和外评均按 trial ID 绑定。', '',
              '脚本核验第一遍逐席注释、冻结计划与独立成绩，再检查匿名输入、键映射、第二遍原始标签和归一化标签的摘要，逐条校验两遍读取了相同终答。'
              '在仓库根目录运行 `python3 -B evals/tools/heldout_delivery_claims.py` 可复核全部 72 席和此 Markdown。加 `--json <路径>` 可导出每席双标签、实际失败检查、证据链接及其 SHA。'
              ' [首遍逐席标注](../../../evals/tools/heldout_delivery_annotations.tsv) · [盲审逐席标注](/data/kiana-evals/reports/heldout-delivery-blind-72/second-mapped.json)'
              ' · [复算器](../../../evals/tools/heldout_delivery_claims.py) · [原 72 席封存成绩](/data/kiana-evals/reports/formal-heldout-engineering-sealed-72.json)', '']
    return '\n'.join(lines)


if __name__=='__main__':
    p=argparse.ArgumentParser(description=__doc__)
    p.add_argument('--json',type=Path)
    p.add_argument('--write-markdown',action='store_true')
    args=p.parse_args()
    result=build()
    output=md(result)
    if args.write_markdown:
        REPORT.write_text(output,encoding='utf-8')
    else:
        check(REPORT.read_text(encoding='utf-8')==output,'saved report differs from verified text annotations')
    if args.json:
        args.json.write_text(json.dumps(result,ensure_ascii=False,indent=2)+'\n',encoding='utf-8')
    print('verified',len(result['rows']),'held-out final answers')
