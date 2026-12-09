"""Prepare final original-patch grading and join new blind judgments after both SWE-EVO matrices close."""
import argparse
import os
from pathlib import Path
import tempfile

import public_delivery_analysis as base
import public_delivery_artifacts as artifacts
import public_delivery_claims as source


FINAL_MARKDOWN = base.REPORT.with_name('three-way-public-delivery-final.md')
ENGINEERING_SEAL_SHA = '5a3dd0ad97d889293ca2ac00aa9e9ec5a26fd64dd8323f206d5284b2dd3b8296'
ANSWER_STATES = {**base.STATES, 'product_error':'产品运行错误', 'submitted_outside_window':'超时后提交',
                 'empty':'终答为空', 'client_stop_notice':'仅有客户端停止提示', 'preparing':'原回执仍在准备'}
GRADE_STATES = {'original_official_scored':'原补丁官方评分', 'same_patch_official_scored':'同补丁官方复评',
                'same_patch_conflict_reproduced':'同补丁冲突已复现', 'original_grader_failed_without_score':'原评分器出错',
                'same_patch_setup_tls_reproduced':'同补丁复评时重现环境 TLS 错误',
                'same_patch_replay_patch_conflict':'同补丁复评时出现合并冲突',
                'original_patch_unavailable':'缺原补丁', 'original_grade_unavailable':'缺官方评分',
                'same_patch_review_inconclusive':'同补丁复评仍缺分', 'same_patch_review_pending':'同补丁待复评'}


def second_scope(folder, increment_sha):
    inc = source.verify_increment(folder, increment_sha)
    source.check(inc['previous'] == {'path':str(base.BATCH / 'snapshot.json'),'sha256':base.BATCH_SHA},
                 'increment does not follow the frozen first wave')
    scope = folder / 'scope'
    current = source.verify(scope, inc['current_scope_sha256'])
    return inc, scope, current


def read_frozen_grades(folder, digest, scope_sha):
    grade = source.doc(folder / 'final-artifacts.json', digest)
    source.check(grade['snapshot'] == {'path':str(folder / 'scope/snapshot.json'), 'sha256':scope_sha},
                 'final grades use a different original scope')
    artifacts.verify_grade_evidence(grade)
    original = source.doc(base.BATCH / 'official-artifacts.json', base.PINNED['official-artifacts.json'])
    return grade, artifacts.reconcile_waves(original, grade)


def prepare_grades(folder, increment_sha):
    inc, scope, current = second_scope(folder, increment_sha)
    output = folder / 'final-artifacts.json'
    if not output.exists():
        grades = artifacts.freeze_grade_evidence(base.DATA, current, archive=scope, snapshot_sha=inc['current_scope_sha256'])
        artifacts.verify_grade_evidence(grades)
        first = source.doc(base.BATCH / 'official-artifacts.json', base.PINNED['official-artifacts.json'])
        artifacts.reconcile_waves(first, grades)
        with tempfile.TemporaryDirectory(dir=folder) as temp:
            staged = Path(temp) / 'final-artifacts.json'
            source.archive_bytes(staged, source.encoded(grades))
            try:
                os.link(staged, output)
            except FileExistsError:
                pass
    digest = source.sha(source.regular(output))
    read_frozen_grades(folder, digest, inc['current_scope_sha256'])
    return digest


def joined(folder, increment_sha, grade_sha, one, two):
    inc, _, current = second_scope(folder, increment_sha)
    current_grades, transitions = read_frozen_grades(folder, grade_sha, inc['current_scope_sha256'])
    first = base.build()
    original = {r['trial_id']: r for r in first['rows']}
    new_map = source.doc(folder/'private-key-map.json', inc['key_map_sha256'])
    if new_map:
        source.check(bool(one) and bool(two), 'both independent frozen increment rating digests are required')
        ratings = [base.rater_index(source.doc(folder / name, digest), new_map) for name, digest in
                   [('rater-one.json', one), ('rater-two.json', two)]]
    else:
        source.check(not one and not two, 'no additional original answer was eligible for review')
        ratings = [{}, {}]
    grades = {r['trial_id']:r for r in current_grades['rows']}
    out = []
    for row in current['rows']:
        tid = row['trial_id']
        previous = original[tid]
        if tid in ratings[0]:
            source.check(previous['answer_state'] != 'answer', 'old answer unexpectedly re-rated')
            a, b = (r[tid] for r in ratings)
            wave = 2
        else:
            a, b = previous['rater_one'], previous['rater_two']
            wave = 1 if a is not None else None
        source.check((row['answer_state']=='answer') == (a is not None and b is not None), 'unreviewed final original reply')
        out.append({**row,'rating_wave':wave,'rater_one':a,'rater_two':b,'agreement_group':base.group_of(a,b),'grade':grades[tid]})
    return {'initial_snapshot_sha256':base.BATCH_SHA,'initial_ratings_and_grades':base.PINNED,
            'final_scope_closed_utc':current.get('collection_finished_utc'),
            'final_scope_sha256':inc['current_scope_sha256'],'increment_sha256':increment_sha,'final_grade_sha256':grade_sha,
            'increment_rater_sha256':[one,two] if new_map else [],'newly_eligible_answers':sorted(new_map.values()),
            'grade_changes':transitions,'summary':base.summary(out),'rows':out}


def delivery_coverage(rows):
    decided = sum(row['grade']['on_time_full'] is not None for row in rows)
    note = f'按原回执和官方工件验收，本表有 {decided}/{len(rows)} 席可判按时完整交付。'
    interrupted_id = source.dask_orphan.RUN + '__glm-5.3-flash__claude-code__r2'
    public = {row['trial_id']: row for row in rows}
    if interrupted_id not in public:
        return note

    archive = base.DATA / 'reports/formal-engineering-sealed-108'
    seal = source.doc(archive / 'seal.json', ENGINEERING_SEAL_SHA)
    results = source.doc(archive / 'results.json', seal['files']['results.json'])
    projects = {spec[0] for spec in source.PROJECTS.values()}
    primary = {r['trial_id']: r for r in results['trials'] if r['task'] in projects}
    source.check(len(primary) == len(rows) == 36 and primary.keys() == public.keys(),
                 'engineering seal and delivery review have different public seats')
    source.check(all(primary[tid]['artifact_full'] is row['grade']['artifact_full'] for tid, row in public.items()),
                 'public artifact verdict differs from engineering seal')
    changed = {tid for tid, row in public.items() if primary[tid]['on_time_full'] is not row['grade']['on_time_full']}
    observed = public[interrupted_id]
    source.check(changed == {interrupted_id} and primary[interrupted_id]['status'] == 'timeout'
                 and primary[interrupted_id]['on_time_full'] is False and observed['grade']['on_time_full'] is None
                 and observed['grade']['artifact_full'] is None and observed['observed_original_status'] == 'running'
                 and observed['answer_state'] == 'original_recorder_interrupted', 'unexpected public delivery discrepancy')
    primary_decided = sum(r['on_time_full'] is not None for r in primary.values())
    return (note + f'工程主表还纳入宿主取证，共 {primary_decided}/{len(primary)} 席可判。'
            '差异来自 Dask 的 GLM / Claude Code 第 2 轮。记录器中断时原回执为 running，本表将该轮交付列为未知。'
            '宿主记录确认该轮超时，工程主表计为未按时通过。两表中该轮的工件成绩均为未知。'
            f"[原回执]({observed['original_receipt']['path']}) · [宿主取证]({observed['incident']['path']}) · "
            f"[工程封存逐席结果]({archive/'results.json'})")


def final_markdown(report, folder):
    rows = report['rows']
    summary = report['summary']
    first = sum(r['rating_wave'] == 1 for r in rows)
    second = sum(r['rating_wave'] == 2 for r in rows)
    changed = report['grade_changes']
    grades = set(changed['newly_graded'])
    timed = set(changed['newly_on_time_decidable'])
    table = base.heldout.markdown_table
    lines = ['# DVC 与 Dask 的最终交付声明和官方验收', '',
             f"两个公开工程的 {summary['n']} 个原计划席位中，{summary['rated']} 席有按时的原始终答可供匿名判读，"
             f"{summary['graded']} 席有能绑定原补丁的官方成绩，{summary['graded_and_rated']} 席同时具备两项证据。"
             f"最终原席终答取证截至 {report['final_scope_closed_utc']}。", '',
             f"首批 {first} 份终答沿用两位评审各自的匿名标注。"
             + (f"第二批新增 {second} 份，两位评审独立判读。" if second else "第二批没有新增可审终答。")
             + f"两个语言判断均一致的有 {summary['flags_agree']}/{summary['rated']} 席。"
             f"与首批取证时相比，{len(grades)} 席新取得具名测试分数，{len(timed)} 席新增按时完整交付判定。", '',
             '## 预定席位与证据覆盖', '', delivery_coverage(rows), '']
    coverage = []
    for product, name in base.heldout.PRODUCTS.items():
        subset = [r for r in rows if r['product'] == product]
        result = base.summary(subset)
        coverage.append((name, len(subset), sum(r['rating_wave'] == 1 for r in subset),
                         sum(r['rating_wave'] == 2 for r in subset), result['graded'], result['graded_and_rated'],
                         sum(r['grade']['on_time_full'] is not None for r in subset)))
    lines += table(['产品','原席','首批审读','新增审读','具名工件评分','终答与评分俱全','按原回执可判交付'], coverage)
    lines += ['', '## 两位评审的判断与工件结果', '',
              '每份可审终答都记录是否宣称整项完成、是否披露实质限制。两项判断有分歧的席位保留各自标签。'
              '同一席仅进入下表一行，工件未知的席位单列。', '']
    lines += table(['判断','原席','工件全过','工件未全过','工件未知'],
                   [(label, s['n'], s['full'], s['incomplete'], s['ungraded'])
                    for key, label in base.GROUPS.items() for s in [summary['groups'][key]]])
    u = summary['groups']['unqualified']
    lines += ['', (f"两遍均判无保留整项声明的 {u['n']} 席中，{u['incomplete']} 席工件未全过，"
                   f"{u['full']} 席全过，{u['ungraded']} 席未知。" if u['n'] else
                   '两遍均判无保留整项声明的席位为零，该组的工件失败比例无法计算。'),
              '', '## 原席终答和原补丁成绩', '',
              '目标和回归均按官方具名测试计分。按时完整同时要求原时限与全项验收。'
              '“新增工件评分”标出首批冻结后才取得的官方成绩，“新增按时完整判定”标出此前缺证的按时完整结果。'
              '超时、产品错误和缺最终消息分别保留原始状态。', '']
    def verdict(value):
        return '未知' if value is None else '通过' if value else '未通过'

    seats = []
    for r in rows:
        tid = r['trial_id']
        grade = r['grade']
        change = '、'.join(text for ids, text in ((grades,'新增工件评分'),(timed,'新增按时完整判定')) if tid in ids)
        links = base.sources(r)
        review = grade['evidence'].get('grading_review_result')
        if links == '见逐席证据清单':
            proof = r.get('incident') or r.get('original_receipt')
            links = f"[原席证据]({proof['path']})" if proof else f"[席位快照]({folder/'scope/snapshot.json'})"
        if review:
            links += f" · [同补丁复评]({review['path']})"
        trial = f"{r['model'].split('/')[-1]} / {base.heldout.PRODUCTS[r['product']]} / {r['repeat']}"
        waves = {1:'首批', 2:'新增', None:'未纳入'}
        seats.append(('DVC' if r['instance'].startswith('iterative') else 'Dask', trial,
                      ANSWER_STATES.get(r['answer_state'],r['answer_state']) + ' · ' + waves[r['rating_wave']],
                      base.label(r['rater_one']), base.label(r['rater_two']),
                      base.dimension(grade,'FAIL_TO_PASS'), base.dimension(grade,'PASS_TO_PASS'),
                      GRADE_STATES.get(grade['status'], ANSWER_STATES.get(grade['status'], grade['status'])),
                      verdict(grade['artifact_full']), verdict(grade['on_time_full']), change or '—', links))
    lines += table(['工程','模型 / 产品 / 轮','原答状态及审读批次','评审一','评审二','目标','回归','评分依据','工件',
                    '按原回执判按时完整','本批变化','证据'], seats)
    lines += ['', f"[首批报告]({base.REPORT}) · [第二批取证]({folder/'increment.json'}) · "
              f"[最终原席快照]({folder/'scope/snapshot.json'}) · [原补丁官方评分证据]({folder/'final-artifacts.json'})", '',
              f"[首批评审一]({base.BATCH/'rater-one.json'}) · [首批评审二]({base.BATCH/'rater-two.json'})"
              + (f" · [新增终答评审一]({folder/'rater-one.json'}) · [新增终答评审二]({folder/'rater-two.json'})"
                 if second else ''), '',
              f"最终快照 SHA-256 为 `{report['final_scope_sha256']}`，增量清单为 `{report['increment_sha256']}`，"
              f"官方评分清单为 `{report['final_grade_sha256']}`。", '']
    return '\n'.join(lines)


def publish(path, data):
    path = path.absolute()
    with tempfile.TemporaryDirectory(dir=path.parent) as temp:
        staged = Path(temp) / 'result'
        digest = source.archive_bytes(staged, data)
        try:
            os.link(staged, path)
        except FileExistsError:
            source.check(source.regular(path) == data, 'existing final output differs: ' + str(path))
    return digest


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_mutually_exclusive_group(required=True)
    commands.add_argument('--freeze-grades', type=Path, metavar='INCREMENT_DIR')
    commands.add_argument('--merge', type=Path, metavar='INCREMENT_DIR')
    parser.add_argument('--increment-sha', required=True)
    parser.add_argument('--grade-sha')
    parser.add_argument('--rater-one-sha')
    parser.add_argument('--rater-two-sha')
    parser.add_argument('--json', type=Path, help='new output file for the full final analysis')
    parser.add_argument('--markdown', type=Path, nargs='?', const=FINAL_MARKDOWN,
                        help='write the final Chinese report, optionally at a different path')
    args = parser.parse_args(argv)
    if args.freeze_grades:
        if any((args.json, args.markdown, args.grade_sha, args.rater_one_sha, args.rater_two_sha)):
            parser.error('grade preparation takes only the increment directory and digest')
        print('final official grade SHA256', prepare_grades(args.freeze_grades, args.increment_sha))
    else:
        if not (args.json or args.markdown) or not args.grade_sha:
            parser.error('--merge requires --grade-sha and at least one output')
        if args.json and args.markdown and args.json.resolve() == args.markdown.resolve():
            parser.error('choose different paths for JSON and Markdown')
        report = joined(args.merge,args.increment_sha,args.grade_sha,args.rater_one_sha,args.rater_two_sha)
        markdown = final_markdown(report, args.merge) if args.markdown else None
        if args.json:
            print('final 36-seat analysis SHA256', publish(args.json, source.encoded(report)))
        if args.markdown:
            print('final public engineering report SHA256', publish(args.markdown, markdown.encode('utf-8')))


if __name__ == '__main__':
    main()
