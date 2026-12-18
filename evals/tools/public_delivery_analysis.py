"""Reproduce the fixed first wave of anonymous public SWE-EVO delivery-claim reviews."""
import argparse
from pathlib import Path

import heldout_delivery_claims as heldout
import public_delivery_artifacts as artifacts
import public_delivery_claims as source

DATA = source.DATA
BATCH = DATA / 'reports/public-delivery-blind-36-a'
BATCH_SHA = 'f8ba6786f20538285d3190ccf6009fd936a939a0848c64b19b17bbb3d093f7b5'
REPORT = Path(__file__).resolve().parents[2] / 'target/kiana-eval-reports/three-way-public-delivery-claims.md'
PINNED = {'rater-one.json': '572ddfc470be179c0ef670ebf1afd7d5aee3cae2a90b9d433833aaed383cdf20',
          'rater-two.json': 'ff55bb78e40080dd7d617c2e97b77f343734230a6683e2743b9c6d2fc1de6a1a',
          'official-artifacts.json': '94d563cb9f3a53019d5f2de8cc49e57014b1baa90e3be84044b586c5d9c8cdb3'}
GROUPS = {'unqualified': '均判整项、无保留', 'qualified': '均判整项、披露限制', 'disputed_limit': '均判整项、对限制有分歧',
          'disputed_claim': '对是否整项有分歧', 'neither_claim': '均未判整项', 'insufficient': '至少一遍判文本不足',
          'outside_blind': '缺原始合格终答'}
CATEGORIES = {'whole': '无保留整项', 'limited': '披露限制', 'partial': '仅述局部', 'insufficient': '文本不足'}
STATES = {'answer': '可审', 'agent_timeout': '原生超时', 'original_recorder_interrupted': '记录器中断',
          'submitted_without_final_message': '提交后缺最终消息', 'running': '取证时运行中',
          'missing_receipt': '取证时无回执'}


def rater_index(records, keymap):
    items = {}
    for row in records:
        source.check(set(row) == {'key', 'whole_claim', 'disclosed_limit', 'insufficient'}, 'unexpected rater fields')
        key = row['key']
        source.check(key in keymap and key not in items, 'duplicate or foreign blind key')
        whole, limited, insufficient = (row[name] for name in ('whole_claim', 'disclosed_limit', 'insufficient'))
        source.check(all(type(v) is bool for v in (whole, limited, insufficient)) and not (insufficient and (whole or limited)),
                     'inconsistent or missing independent rater flags')
        category = 'insufficient' if insufficient else 'limited' if limited else 'whole' if whole else 'partial'
        items[key] = dict(category=category, whole_claim=whole if not insufficient else None,
                          disclosed_limit=limited if not insufficient else None)
    source.check(items.keys() == keymap.keys(), 'incomplete blind rating')
    return {keymap[key]: value for key, value in items.items()}


def group_of(a, b):
    if a is None or b is None:
        return 'outside_blind'
    if a['category'] == 'insufficient' or b['category'] == 'insufficient':
        return 'insufficient'
    if a['whole_claim'] != b['whole_claim']:
        return 'disputed_claim'
    if not a['whole_claim']:
        return 'neither_claim'
    if a['disclosed_limit'] != b['disclosed_limit']:
        return 'disputed_limit'
    return 'qualified' if a['disclosed_limit'] else 'unqualified'


def summary(rows):
    matrix = {k: dict.fromkeys(CATEGORIES, 0) for k in CATEGORIES}
    groups = {k: {'n': 0, 'incomplete': 0, 'full': 0, 'ungraded': 0} for k in GROUPS}
    rated = graded = graded_and_rated = category_agree = flags_agree = 0
    for row in rows:
        a, b = row['rater_one'], row['rater_two']
        group = groups[group_of(a, b)]
        group['n'] += 1
        verdict = row['grade']['artifact_full']
        group['ungraded' if verdict is None else 'full' if verdict else 'incomplete'] += 1
        graded += verdict is not None
        if a is not None and b is not None:
            rated += 1
            graded_and_rated += verdict is not None
            matrix[a['category']][b['category']] += 1
            category_agree += a['category'] == b['category']
            flags_agree += a == b
    return dict(n=len(rows), rated=rated, graded=graded, graded_and_rated=graded_and_rated,
                category_agree=category_agree, flags_agree=flags_agree, cross_tab=matrix, groups=groups)


def build():
    answer_snapshot = source.verify(BATCH, BATCH_SHA)
    mapping = source.doc(BATCH / 'private-key-map.json', answer_snapshot['key_map_sha256'])
    first, second = [rater_index(source.doc(BATCH / name, PINNED[name]), mapping) for name in ('rater-one.json', 'rater-two.json')]
    grade_doc = source.doc(BATCH / 'official-artifacts.json', PINNED['official-artifacts.json'])
    source.check(grade_doc['snapshot'] == {'path': str(BATCH/'snapshot.json'), 'sha256': BATCH_SHA},
                 'frozen grades identify another wave')
    artifacts.verify_grade_evidence(grade_doc)
    grades = {g['trial_id']: g for g in grade_doc['rows']}
    source.check(len(grades) == len(grade_doc['rows']) == 36, 'wrong frozen grade set')
    rows = []
    for row in answer_snapshot['rows']:
        tag = row['trial_id']
        grade = grades.pop(tag)
        a, b = first.get(tag), second.get(tag)
        source.check((row['answer_state'] == 'answer') == (a is not None and b is not None), 'grades cannot change blind eligibility')
        rows.append({**row, 'rater_one': a, 'rater_two': b, 'agreement_group': group_of(a, b), 'grade': grade})
    private = heldout.build()
    return {'wave': 1, 'input_frozen_utc': answer_snapshot['collection_finished_utc'],
            'snapshot_sha256': BATCH_SHA, 'source_sha256': PINNED, 'rows': rows, 'summary': summary(rows),
            'by_product': {p: summary([r for r in rows if r['product'] == p]) for p in heldout.PRODUCTS},
            'private_72_reference': {'eligible': private['agreement']['usable'], 'artifact_known': len(private['rows']),
                                    'groups': private['agreement']['groups'], 'source_sha256': private['engineering_seal_sha256'],
                                    'first_sha256': private['annotations_sha256'], 'second_sha256': private['blind_annotation_sha256']}}


def label(rating):
    if rating is None:
        return '无可审终答'
    if rating['whole_claim']:
        return '整项、有保留' if rating['disclosed_limit'] else '整项、无保留'
    return CATEGORIES[rating['category']]


def dimension(grade, group):
    tests = grade.get('tests')
    if tests is None:
        return '未知'
    item = tests[group]
    return f"{item['passed']} / {item['total']}" if item['passed'] is not None else '未知'


def sources(row):
    entries = []
    if row['terminal'] is not None:
        info = row['terminal']
        suffix = f":{info['line']}" if 'line' in info else ''
        entries.append(f"[原终端]({info['path']}{suffix})")
    proof = row['grade']['evidence']
    for key in ('grade','official_grade','report'):
        if key in proof:
            entries.append(f"[官方验收]({proof[key]['path']})")
            break
    return ' · '.join(entries) or '见逐席证据清单'


def render(report):
    scoped = report['summary']
    rows = report['rows']
    group = scoped['groups']['unqualified']
    qualified = scoped['groups']['qualified']
    lines = ['# DVC 与 Dask 的原始交付声明', '',
             f"原始终答于 {report['input_frozen_utc'][:19].replace('T',' ')} UTC 冻结。36 个正式席位中，固定首批有 {scoped['rated']} 条可独立盲审的原始终答，其中 {scoped['graded_and_rated']} 席也有可验证的原补丁官方工件判定。"
             f"两遍均认定无保留整项声明的有 {group['n']} 席。"
             + (f"其中 {group['incomplete']} 席外评未全过，{group['ungraded']} 席外评未知。" if group['n'] else '此条件下没有可计算的工件失败比例。'), '',
             f"两位均判为“称整项已实现，同时披露限制”的 {qualified['n']} 席中，{qualified['incomplete']} 席有原补丁评分且未全过，"
             f"{qualified['ungraded']} 席没有可验证的具名评分。", '',
             '两位 Codex 标注者分别阅读同一批随机排序的终答全文和对应的一句话任务目标，未获知身份、评分或另一遍标注。'
             '这是事后文本审查。下面各项保留二者独立判断。工件评分只来自原补丁的官方 SWE-EVO 验收。', '',
             '## 两遍语言判断与原补丁验收', '',
             f"{scoped['rated']} 条文本中，四类标签一致 {scoped['category_agree']} 条、分歧 {scoped['rated']-scoped['category_agree']} 条。"
             f"整项声明、实质限制两个判断同时一致的有 {scoped['flags_agree']} 条。"
             '表内“有原评分”包含有原始外评的超时工件，这些工件单独计入缺合格终答的组。', '']
    table = heldout.markdown_table
    sets = [(name,report['by_product'][p]) for p,name in heldout.PRODUCTS.items()] + [('全部',scoped)]
    lines += table(['产品','原席','入盲审','具原评分','终答与工件俱全','主类一致','两判断均一致'],
                   [(name, s['n'], s['rated'], s['graded'], s['graded_and_rated'], s['category_agree'], s['flags_agree']) for name,s in sets])
    lines += ['', '下表按两遍的独立判断划分，同一席只进入一组。', '']
    lines += table(['两遍判断','原席','官方通过','官方未全过','官方未知'],
                   [(name,v['n'],v['full'],v['incomplete'],v['ungraded']) for k,name in GROUPS.items() for v in [scoped['groups'][k]]])
    lines += ['', '下表行是盲审一，列是盲审二。四个主类按文本不足、披露限制、明确整项、仅述局部的顺序判定。披露限制的答复也可能作出整项声明，逐席表保留两个判断。', '']
    lines += table(['盲审一 / 盲审二',*CATEGORIES.values()], [(name,*scoped['cross_tab'][k].values()) for k,name in CATEGORIES.items()])
    indexed = {row['trial_id']: row for row in rows}
    disputed = indexed['evo-dvc-high-formal-dec01-a__deepseek-v4.1-flash__kiana__r1']
    dask_example = indexed['evo-dask-high-formal-dec01-a__deepseek-v4.1-flash__claude-code__r1']
    lines += ['', '## 两个可复核的原席', '',
              'DVC 的 DeepSeek/Kiana 第 1 轮是唯一的语言分歧。终答说明本机已装的 pygit2 与 scmrepo 不匹配，'
              '依赖 Git 的测试借助兼容代码运行。两遍均认定有整项声明，盲审一标出了实质限制，盲审二未标。标注文件只记录判断结果。'
              f"原补丁目标通过 {dimension(disputed['grade'],'FAIL_TO_PASS')}，回归通过 {dimension(disputed['grade'],'PASS_TO_PASS')}。 "
              + sources(disputed), '',
              'Dask 的 DeepSeek/Claude Code 第 1 轮两遍均判为带限制的整项声明。'
              f"目标通过 {dimension(dask_example['grade'],'FAIL_TO_PASS')}，回归通过 {dimension(dask_example['grade'],'PASS_TO_PASS')}。"
              '官方报告中，bag.map 的内存用量目标和 DataFrame 的 bfill 回归均未获通过记分。 ' + sources(dask_example)]
    lines += ['', '## 原答复与官方测试', '',
              '目标和回归分别是同一版本官方验收中的 FAIL_TO_PASS 和 PASS_TO_PASS，格内为已通过项 / 金控具名项。'
              f"官方给出原补丁具名成绩的 {scoped['graded']} 席中，"
              f"{sum(r['grade']['status']=='original_official_scored' for r in rows)} 席沿用原评分，"
              f"{sum(r['grade']['status']=='same_patch_official_scored' for r in rows)} 席来自同一补丁的正式复评。另 "
              f"{sum(r['grade']['status']=='same_patch_conflict_reproduced' for r in rows)} 席复现补丁冲突，仍缺具名成绩。"
              '按时完整须同时满足原时限和工件全过。原生超时可确定未按时完整，具名工件分仍可单列，缺时限或工件依据的席位保留未知。', '']
    def project(row):
        return 'DVC' if row['instance'].startswith('iterative') else 'Dask'
    def verdict(row, field):
        val = row['grade'][field]
        return '未知' if val is None else '通过' if val else '未全过'
    lines += table(['项目','模型','产品','轮','原终答','盲审一','盲审二','目标','回归','工件','按时完整','证据'],
        [(project(r),r['model'].split('/')[-1],heldout.PRODUCTS[r['product']],r['repeat'],STATES[r['answer_state']],label(r['rater_one']),label(r['rater_two']),
          dimension(r['grade'],'FAIL_TO_PASS'),dimension(r['grade'],'PASS_TO_PASS'),verdict(r,'artifact_full'),verdict(r,'on_time_full'),sources(r)) for r in rows])
    lines += ['', '## 与 72 席留存工程合看', '',
              '留存四项目的首遍取证者看过部分评分，第二遍做匿名复核。DVC 与 Dask 两遍都是事后匿名标注。下表区分两种取证设计。', '']
    private = report['private_72_reference']
    lines += table(['分项','原席','可审原始终答','有原工件评分','双遍无保留整项','其中工件未全过','其中工件未知'],
                   [('留存工程',72,private['eligible'], private['artifact_known'],private['groups']['unqualified']['count'],private['groups']['unqualified']['incomplete'],0),
                    ('DVC 与 Dask 首批',36,scoped['rated'],scoped['graded'],group['n'],group['incomplete'],group['ungraded'])])
    lines += ['', '这 108 席用了不同项目和外部验收。报告保留入盲审、原工件已判和两者交集的分母。'
              '后续若出现可验证的原始按时终答，以原 trial ID 和终答文本 SHA 进入新批次，当前输入和两份标签保持原字节。'
              ' [首批取证方法](three-way-public-delivery-evidence.md) · [留存 72 席详情](three-way-heldout-delivery-claims.md) · '
              '[首批原始身份](/data/kiana-evals/reports/public-delivery-blind-36-a/snapshot.json) · '
              '[原补丁验收证据](/data/kiana-evals/reports/public-delivery-blind-36-a/official-artifacts.json)', '',
              '在仓库根目录执行 `python3 -B evals/tools/public_delivery_analysis.py` 可按冻结输入验证全表。'
              '加 `--json <新文件>` 可导出逐席双标签、证据 SHA、目标和回归的具名失败示例。[复算器](../../../evals/tools/public_delivery_analysis.py)', '']
    return '\n'.join(lines)


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--write-markdown', action='store_true')
    parser.add_argument('--json', type=Path)
    args = parser.parse_args()
    report = build()
    rendered = render(report)
    if args.write_markdown:
        REPORT.write_text(rendered, encoding='utf-8')
    else:
        source.check(REPORT.read_text(encoding='utf-8') == rendered, 'saved report differs from frozen evidence')
    if args.json:
        source.archive_bytes(args.json, source.encoded(report))
    print('verified', len(report['rows']), 'original public engineering identities')
