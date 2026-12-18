"""Rebuild the matched 18-seat Pydantic effort appendix from frozen plans and original evidence."""
import argparse
from collections import Counter
from datetime import datetime, timezone
from decimal import Decimal
from hashlib import sha256
from itertools import product
import json
from pathlib import Path
import time

from formal_report import MODELS, PRODUCTS, write
from formal_usage import fingerprint
from review_inference import load_obj, trace_review
from wiretap_cost import DEFAULT_TARIFF

RUNS = Path('/data/kiana-evals/runs')
TASK = 'pydantic__pydantic_v2.7.0_v2.7.1'
LEVELS = ('low','high','ultra')
NAMES = {'kiana':'Kiana','codex':'Codex CLI','claude-code':'Claude Code'}
EXPECTED = {'FAIL_TO_PASS':234,'PASS_TO_PASS':1477}
ISSUES = {'generation_effort_missing_or_mismatch':'档位缺失或不同','turn_sequence_gap':'请求序号不连续',
          'trace_identity_or_raw_request_missing':'请求身份或原文缺失','request_model_mismatch':'请求模型不同',
          'transport_failed_or_incomplete':'传输失败或不完整','returned_model_missing_or_mismatch':'返回模型缺失或不同',
          'generation_terminal_missing_or_failed':'响应终止缺失或失败','unexpected_count_endpoint_response':'计数端点响应异常',
          'unknown_endpoint_or_method':'端点未识别','no_generation_request':'未见生成请求'}


def check(test, message):
    if not test:
        raise ValueError(message)


def read(path):
    return json.loads(path.read_bytes())


def sha(path):
    return sha256(path.read_bytes()).hexdigest()


def official(descriptor, directory=None):
    path = Path(descriptor['report']).resolve()
    if directory:
        check(path.is_relative_to(directory.resolve()), 'official report outside trial grader')
    raw = path.read_bytes()
    check(sha256(raw).hexdigest() == descriptor['sha256'], 'official grade SHA mismatch')
    grade = json.loads(raw)[TASK]
    counts = {}
    for group, required in EXPECTED.items():
        sets = grade['tests_status'][group]
        check(isinstance(sets,dict) and set(sets) <= {'success','failure'}
              and all(isinstance(tests,list) and all(isinstance(t,str) for t in tests) for tests in sets.values()),
              'unexpected official test labels')
        counts[group] = {name:len(tests) for name,tests in sets.items()}
        check(len({t for tests in sets.values() for t in tests}) == sum(counts[group].values()) <= required,
              'unexpected official test counts')
    check(type(grade['resolved']) is bool and grade['resolved'] == descriptor['resolved']
          and counts == descriptor['tests'], 'official grade and recorded score differ')
    return grade['resolved'], counts, path


def trace(path, model, effort, tariff, digest, cache):
    if not path.is_dir():
        return None
    sig = fingerprint(path,digest)
    key = (path,model,effort)
    if key in cache and cache[key][0] == sig:
        return cache[key][1]
    review = trace_review(path,model,effort,tariff)
    generation = [r for r in review['requests'] if r['kind']=='generation']
    hist = Counter(r['effort'] or '缺档' for r in generation)
    thinking_responses = 0
    for request in generation:
        summary_path = path/(request['turn']+'.resp.summary.json')
        meta_path = path/(request['turn']+'.meta.json')
        summary = (load_obj(meta_path).get('response_summary') or {}) if meta_path.is_file() else {}
        if not summary and summary_path.is_file():
            summary = load_obj(summary_path)
        usage = summary.get('reported_usage') or {}
        detail = usage.get('output_tokens_details') or usage.get('completion_tokens_details') or {}
        observations = (summary.get('thinking_chars'), detail.get('reasoning_tokens'), detail.get('thinking_tokens'),
                        usage.get('reasoning_tokens'), usage.get('thinking_tokens'))
        if request['returned_model_match'] and any(type(v) is int and v > 0 for v in observations):
            thinking_responses += 1
    if fingerprint(path,digest) != sig:
        return None
    cost = review['all_http']
    result = dict(hist=hist, matched=sum(r['request_model_match'] and r['effort']==effort for r in generation),
                  thinking_responses=thinking_responses,
                  n=len(generation), verified=review['profile_verified'], issues=review['review_issues'],
                  tokens=cost['complete_logical_tokens'], lower_tokens=cost['observed_logical_tokens_lower_bound'],
                  price=cost['complete_tariff_usd'], lower_price=cost['observed_tariff_lower_bound_usd'])
    cache[key] = sig, result
    return result


def bound(complete, lower):
    return str(complete) if complete is not None else ('≥'+str(lower) if lower is not None else '未知')


def replay_note(root, row, low_plan):
    path = root/'result.json'
    if not path.exists():
        return None
    plan, result = read(root/'plan.json'),read(path)
    patch, original = row['patch'],row['verifier_log']
    check(patch and original and plan['trial_id']==patch.parent.name and plan['actor_status']==row['status']
          and plan['patch']==str(patch) and sha(patch)==plan['sha256']
          and plan['original_grade_log']==str(original) and sha(original)==plan['original_log_sha256']
          and result['same_original_patch'] is True and plan['candidate_attempts_added']==result['candidate_attempts_added']==0,
          'grade replay does not match the original actor, patch or verifier log')
    argv = plan['verifier_argv']
    check(sha(Path(argv[2]))==low_plan['files']['verify.py'] and argv[argv.index('--instance')+1]==TASK
          and argv[argv.index('--patch')+1]==str(patch) and argv[argv.index('--output')+1]==str(root/'official'),
          'different verifier or input used for grade replay')
    logs = list((root/'official/logs').rglob('run_instance.log'))
    check(len(logs)==1 and result['run_log']==[str(logs[0])]
          and list((root/'official/logs').rglob('report.json'))==result['official_report']==[]
          and type(result['exit_code']) is int and result['exit_code']!=0
          and sha(logs[0].parent/'patch.diff')==sha(original.parent/'patch.diff')
          and all('1 out of 3 hunks FAILED -- saving rejects to file tests/test_main.py.rej'
                  in log.read_text(errors='replace') for log in (original,logs[0])),
          'raw official grade replay disagrees with the recorded clean replay')
    source = plan['actor_source']
    check(source['git_apply_check_on_actor_base']==0 and len(source['actor_base_tree'])==40,
          'unexpected original actor baseline check')
    return (f'该 {patch.stat().st_size:,} 字节候选补丁（SHA-256 `{plan["sha256"][:12]}`）'
            f'在候选原始工作树 `{source["actor_base_tree"][:12]}` 上通过了 `git apply --cached --check`。'
            '复核使用同一份补丁和同一版本官方评分器。'
            '两次均在 tests/test_main.py 有 1/3 个补丁片段无法应用，均未生成测试报告。复核新增候选尝试为 0。'
            f' [复核登记](<{root/"plan.json"}>) · [复核结果](<{path}>) · [复核原始日志](<{logs[0]}>)')


def row(job, folder, level, plan, profiles, tariff_sha, args, cache, end):
    identity = job['trial_id']
    path = folder/identity
    receipt = path/'receipt.json'
    scored = path/'scored.json'
    model = job['model']
    effective = profiles[model]['ultraEffort'] if level == 'ultra' else level
    values = dict(status='pending',grade=None,counts=None,on_time=None,trace=None,receipt=None,
                  grade_path=None,grade_error=None,verifier_log=None,patch=None)
    if receipt.is_file():
        r = read(receipt)
        check((r['product'],r['model'],r['wiretap_tag'],r['requested_effort'],r['effective_effort'],
               r['task'],r['timeout'],r['image'],r['prompt_sha256'],r['profile_sha256']) ==
              (job['product'],model,identity,level,effective,TASK,2700,plan['image'],plan['prompt_sha256'],tariff_sha),
              'actor receipt belongs to another experiment')
        check(r['status'] in ('preparing','running','submitted','agent_timeout','product_error'),
              'unrecognized native actor status')
        values.update(status=r['status'],receipt=receipt)
        if r['status'] in ('agent_timeout','product_error'):
            values['on_time'] = False
        if r['status'] not in ('running','preparing'):
            values['trace'] = trace(args.wiretap_root/identity,model,effective,profiles,tariff_sha,cache)
    if scored.is_file():
        s = read(scored)
        check(all(s[k]==job[k] for k in ('trial_id','model','product','repeat'))
              and s['status']==values['status'] and s['patch_sha256']==sha(path/'candidate.patch'),
              'score is not bound to the planned actor and patch')
        resolved, counts, raw = official(s['grade'],folder/('grade-'+identity))
        on_time = values['status']=='submitted' and resolved
        check(s['on_time_pass'] is on_time and s['resolved'] is resolved, 'inconsistent delivery outcome')
        if end is not None:
            check(s == end,'trial and final matrix disagree')
        values.update(grade=resolved,counts=counts,on_time=on_time,grade_path=raw)
    elif end is not None:
        check(end['status']=='infra_review' and end['resolved'] is None, 'final score missing from the trial')
        values['grade_error'] = '官方未出分'
        change = path/'candidate.patch'
        values['patch'] = change if change.is_file() else None
        grader = folder/('grade-'+identity)
        logs = list((grader/'logs').rglob('run_instance.log'))
        if len(logs)==1:
            values['verifier_log'] = logs[0]
            if '>>>>> Patch Apply Failed:' in logs[0].read_text(errors='replace'):
                intermediate = logs[0].parent/'patch.diff'
                task = grader/'output_final'/(TASK+'.json')
                if (change.is_file() and intermediate.is_file() and task.is_file()
                        and intermediate.read_bytes()==read(task)['test_patch'].encode()+change.read_bytes()):
                    values['grade_error'] = '官方测试补丁与原候选补丁合并后无法应用，未运行验收'
    return values


def build(args, cache):
    master = read(args.plan)
    tariff_sha = sha(args.tariff)
    profiles = json.loads(args.tariff.read_bytes(),parse_float=Decimal,parse_int=Decimal)
    check(master['task']==TASK and master['total']==18 and master['per_level']==6 and master['timeout_seconds']==2700
          and set(master['models'])==set(MODELS) and set(master['products'])==set(PRODUCTS)
          and set(master['levels'])==set(LEVELS),'expected frozen Pydantic 18-seat exploratory plan')
    paths = {level:Path(master['levels'][level]).resolve() for level in LEVELS}
    check(len(set(paths.values()))==3,'reused the same run for multiple effort levels')
    plans = {level:read(p/'plan.json') for level,p in paths.items()}
    baseline = plans['high']
    for control in baseline['controls']:
        official(control)
    check(len(baseline['controls'])==2 and [c['resolved'] for c in baseline['controls']]==[True,False]
          and baseline['controls'][0]['tests'] == {g:{'success':n,'failure':0} for g,n in EXPECTED.items()}
          and baseline['controls'][1]['tests'] ==
          {'FAIL_TO_PASS':{'success':0,'failure':234},'PASS_TO_PASS':{'success':1477,'failure':0}},
          'reference controls differ from the registered test population')
    table = {}
    finished = set()
    for level in LEVELS:
        folder, plan = paths[level], plans[level]
        check(all(plan[k]==master[k] for k in ('image','prompt_sha256','source_sha256','timeout_seconds'))
              and all(plan[k]==baseline[k] for k in ('controls','public_sha256','verifier_sha256','revision','network','gateway'))
              and all(plan['files'][k]==baseline['files'][k] for k in ('run_candidate.py','run_matrix.py','verify.py'))
              and plan['files']['gateway_models.json']==tariff_sha and plan['effort']==level and plan['instance']==TASK
              and plan['stage']==('calibration' if level=='high' else 'exploratory-effort'), 'cohort configuration mismatch')
        jobs = plan['jobs']
        check(len(jobs)==6 and {(j['model'],j['product']) for j in jobs}==set(product(MODELS,PRODUCTS)),
              'matrix identities must cover six distinct model/product pairs')
        final = {}
        if (folder/'report.json').is_file():
            report = read(folder/'report.json')
            final = {s['trial_id']:s for s in report['rows']}
            check(report['planned']==len(report['rows'])==len(final)==6
                  and set(final)=={j['trial_id'] for j in jobs},'final matrix is incomplete')
            finished.add(level)
        for j in jobs:
            expected_id = f"{folder.name}__{j['model'].split('/')[-1]}__{j['product']}__r1"
            check(j['repeat']==1 and j['trial_id']==expected_id,'unbound Pydantic trial identity')
            table[level,j['model'],j['product']] = row(j,folder,level,plan,profiles,tariff_sha,args,cache,final.get(expected_id))
    return paths, plans, table, finished


def render(args, paths, plans, table, finished):
    n = sum(v['grade'] is not None for v in table.values())
    passes = sum(v['on_time'] is True for v in table.values())
    submitted = sum(v['status']=='submitted' for v in table.values())
    timeouts = sum(v['status']=='agent_timeout' for v in table.values())
    now = datetime.now(timezone.utc).isoformat(timespec='seconds')
    lines = ['# Pydantic 2.7.0 → 2.7.1 的三方推理档位对照','',
             f'读取时间 {now}。18 个席位中，{submitted} 个按时交付，{timeouts} 个超时。'
             f'已有 {n} 个独立评分，{passes} 个按时通过全部验收。'
             '每个模型、产品及档位组合只有一次尝试。六个 high 席位复用 45 分钟校准结果，'
             'low 和 Ultra 在看到 high 后追加。本表排除早期 20 分钟试跑，不能据此估计更换档位的一般因果效果。','',
             '目标测试为 234 项，回归为 1,477 项。分数保留超时后的补丁成绩。'
             '“按时交付”以原生客户端在 2,700 秒期限内正常提交为准，“整体验收”要求按时提交且官方全部通过。','',
             '| 模型 | 产品 | 配置 | 目标通过 | 回归通过 | 按时交付 | 按时整体验收 | 生成请求发送档位 | 严格核验 | 有思考证据的响应 / 生成请求 | 逻辑 token | 网关估价（美元） | 证据 |',
             '|---|---|---|---:|---:|---|---|---|---|---:|---:|---:|---|']
    native = {'pending':'待运行','running':'运行中','preparing':'准备中','submitted':'已提交',
              'agent_timeout':'超时','product_error':'产品错误','infra_review':'基础设施待核'}
    issues = Counter()
    for model, cli, level in product(MODELS,PRODUCTS,LEVELS):
        v = table[level,model,cli]
        tr = v['trace']
        scores = []
        for group,required in EXPECTED.items():
            if v['counts'] is None:
                scores.append('未出分' if v['grade_error'] else '待评分')
                continue
            test = v['counts'][group]
            missing = required - sum(test.values())
            scores.append('未报告' if missing == required else
                          f"{test.get('success',0)}/{required}" + (f'（缺 {missing}）' if missing else ''))
        if tr:
            actual = '、'.join(f'{k}×{v}' for k,v in sorted(tr['hist'].items())) or '未见生成'
            audit = ('通过' if tr['verified'] else '、'.join(
                f"{ISSUES.get(k,k)}×{v}" for k,v in sorted(tr['issues'].items()))) + f"（{tr['matched']}/{tr['n']}）"
            price = bound(tr['price'],tr['lower_price'])
            tokens = bound(tr['tokens'],tr['lower_tokens'])
            thinking = f"{tr['thinking_responses']}/{tr['n']}" if tr['n'] else '未知'
            issues.update(tr['issues'])
        else:
            actual,audit,price,tokens,thinking = '待核','待核','未知','未知','未知'
        wire = args.wiretap_root/v['receipt'].parent.name if v['receipt'] else None
        refs = ' · '.join(f'[{title}](<{p}>)' for title,p in [('回执',v['receipt']),('官方',v['grade_path']),
                         ('评分日志',v['verifier_log']),('补丁',v['patch']),('录制',wire)]
                         if p and p.exists()) or '—'
        lines.append('| '+' | '.join([model.rsplit('/',1)[-1],NAMES[cli],level,*scores,native.get(v['status'],v['status']),
                    '通过' if v['on_time'] is True else ('未通过' if v['on_time'] is False else '待核'),
                    actual,audit,thinking,tokens,price,refs])+' |')
    for (level,model,cli), result in table.items():
        if result['grade_error']:
            lines.extend(['',f"{model.rsplit('/',1)[-1]} / {NAMES[cli]} / {level} 的评分状态为“{result['grade_error']}”。"
                          '该席位的按时交付取自原生回执，目标和回归成绩均未知。'])
            if (level,model,cli)==('low','workbuddy/glm-5.3-flash','kiana'):
                replay = replay_note(args.grade_replay,result,plans[level])
                if replay:
                    lines.extend(['',replay])
    versions = {level:p['files']['native_work.py'][:12] for level,p in plans.items()}
    lines.extend(['','Ultra 的网关目标档位为 max。生成请求按协议分别读取 Messages、Responses 或 Chat 的推理参数。'
                 '“缺档”表示请求中没有可核实的档位。括号为请求端模型与档位均匹配数 / 已识别生成请求数。'
                 '严格核验还要求模型响应、终止、传输及请求连续性等证据，计数端点单独核验。'
                 '思考响应只统计正确返回模型且有正数 thinking_chars 或上游报告了正数推理 token 的请求。'
                 '没有这些字段时，无法断言模型在内部是否进行了推理。'
                 f"按已核回放，有 {issues['generation_effort_missing_or_mismatch']} 条生成请求的档位缺失或与目标不同。",'',
                 '费用按所有录制 HTTP 请求及网关价表估算，逻辑 token 的缓存和推理均只计一次。'
                 '≥ 为可观测下界，未知表示缺少证据。尚在运行的回合待原生终态后核算。'
                 '账户实付均未知。','',
                 '参考补丁通过全部目标与回归，空补丁通过 0/234 个目标测试和 1,477/1,477 个回归测试。'
                 '三档的起始树、提示、镜像、网关和官方评分器一致。原生适配器 native_work.py 的冻结 SHA 前缀为 '
                 + '、'.join(f"{k} `{v}`" for k,v in versions.items())+'。','',
                 f'[18 席登记](<{args.plan.resolve()}>) · '
                 + ' · '.join(f'[{lv} 计划](<{paths[lv] / "plan.json"}>)' for lv in LEVELS)
                 + ' · '+ ' · '.join(f'[{lv} 终表](<{paths[lv] / "report.json"}>)' for lv in LEVELS if lv in finished)
                 + f' · [网关价表](<{args.tariff.resolve()}>)','',
                 '复算命令为 `python3 -B evals/tools/pydantic_effort.py`。',''])
    return '\n'.join(lines)


if __name__ == '__main__':
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument('--plan',type=Path,default=RUNS/'evo-pydantic-effort-comparison-dec01/plan.json')
    p.add_argument('--wiretap-root',type=Path,default=Path('/data/kiana-evals/wiretap/isolated-actors-dec01'))
    p.add_argument('--tariff',type=Path,default=DEFAULT_TARIFF)
    p.add_argument('--grade-replay',type=Path,default=RUNS/'evo-pydantic-low-glm-kiana-grade-replay-dec01')
    p.add_argument('--markdown',type=Path,default=Path(__file__).resolve().parents[2]/'target/kiana-eval-reports/three-way-pydantic-effort.md')
    p.add_argument('--watch',action='store_true')
    p.add_argument('--interval',type=int,default=60)
    args = p.parse_args()
    check(args.markdown.resolve().suffix=='.md' and not args.markdown.resolve().is_relative_to(args.plan.resolve().parents[1])
          and not args.markdown.resolve().is_relative_to(args.wiretap_root.resolve()) and args.interval>0,'unsafe output or interval')
    cache = {}
    while True:
        paths,plans,table,finished = build(args,cache)
        write(args.markdown,render(args,paths,plans,table,finished))
        print('scored',sum(v['grade'] is not None for v in table.values()),'/ 18; final matrices',len(finished),'/ 3',flush=True)
        if not args.watch or len(finished)==3:
            break
        time.sleep(args.interval)
