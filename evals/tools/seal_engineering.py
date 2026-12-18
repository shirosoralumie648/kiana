"""Seal the original 108 engineering trials once both 18-row public matrices are final."""
import argparse
from collections import defaultdict
from datetime import datetime, timezone
import json
import os
from pathlib import Path
from tempfile import TemporaryDirectory
import time

import dask_orphan
import engineering_results as engineering
import formal_report
import seal_formal
from evo_grade_review import TERMINAL_UNSCORED
from formal_report import require

ROOT = Path(__file__).resolve().parents[2]
MARKDOWN = ROOT / 'target/kiana-eval-reports/three-way-engineering-final.md'
PRIVATE_SEAL = 'formal-heldout-engineering-sealed-72.json'
PRIVATE_SHA = 'fbf41fb0f0922f8540f58c00317ce58290536a7b7f512463010f79ce712e1595'
HELDOUT = 'heldout-engineering-high-a'
DVC = 'evo-dvc-high-formal-dec01-a'
DASK = 'evo-dask-high-formal-dec01-a'
PLAN_HASHES = {
    HELDOUT: 'e8a81796f0d0f8e8b6adda663316447895f4fadbdb47e6692f3e69b9cb87d588',
    DVC: 'ea9d0ec74f5062bbd375cbf0295f34628b5d9fef6c98bc1962a169fe8fa24287',
    DASK: '3715fc9b2d709036beec9234b6230207c54c901adf174916852e38bd66e4a4c6',
}
MODELS = dict(zip(formal_report.MODELS, ('DeepSeek V4.1 Flash', 'GLM 5.3 Flash'), strict=True))
PRODUCTS = dict(zip(formal_report.PRODUCTS, ('Kiana', 'Codex CLI', 'Claude Code'), strict=True))


def read_source(data):
    runs = data / 'runs'
    evidence = formal_report.Snapshot()
    plans = {}
    now = time.time()
    rows = [
        *formal_report.heldout_rows(runs/HELDOUT, evidence, plans, now),
        *formal_report.public_rows(runs/DVC, evidence, plans, now, expected_instance=formal_report.DVC),
        *formal_report.public_rows(runs/DASK, evidence, plans, now, reserved=True, expected_instance=formal_report.DASK),
    ]
    require(plans == {str(runs/name/'plan.json'): digest for name, digest in PLAN_HASHES.items()},
            'the original engineering plan changed')
    return dict(read_finished_utc=datetime.now(timezone.utc).isoformat(), plans=plans, trials=rows)


def readiness(source):
    rows = source['trials']
    engineering.validate_grid(rows)
    require(all(row['track'] == 'engineering' and row.get('trial_id') for row in rows)
            and len({row['trial_id'] for row in rows}) == 108, 'original engineering trial IDs are missing or duplicated')
    require(not any(row['status'] == 'stale' or row.get('grading_review_issue') for row in rows),
            'stale original engineering evidence')
    pending = [row['trial_id'] for row in rows if row['status'] not in formal_report.CLOSED or not row['artifacts'].get('receipt')]
    matrices, waiting = seal_formal.public_matrices(source)
    if pending or waiting:
        return dict(status='pending', closed=108-len(pending), pending_trials=pending, awaiting_public_final=waiting)
    require(set(matrices) == set(engineering.PUBLIC), 'missing official engineering matrix')
    return dict(status='ready', closed=108)


def check_evidence(source, result, private):
    frozen = {r['trial_id']:r for r in private['trials']}
    private_rows = [r for r in result['trials'] if r['task'] in engineering.DIMENSIONS]
    require(len(private['trials']) == len(frozen) == len(private_rows) == 72 and
            set(frozen) == {r['trial_id'] for r in private_rows}, 'held-out identities changed')
    for row in private_rows:
        prior = frozen[row['trial_id']]
        require(all(prior.get(key) == value for key, value in row.items())
                and row['artifact_grade_state'] == 'graded', 'held-out outcome or evidence differs from 72-seat seal')

    checked = {}
    details = {r['trial_id']:r for r in result['trials']}
    for row in source['trials']:
        tid = row['trial_id']
        detail = details[tid]
        require(not detail['evidence_issue'], 'engineering evidence could not be reproduced: '+tid)
        for ref in row['artifacts'].values():
            path = Path(ref['path'])
            if path not in checked:
                checked[path] = formal_report.digest_file(path)
            require(checked[path] == ref['sha256'], 'original evidence digest changed: '+str(path))
        receipt = json.loads(Path(row['artifacts']['receipt']['path']).read_bytes())
        if receipt['status'] not in seal_formal.primary_gate.RAW_TERMINAL:
            require(receipt['status'] == 'running' and dask_orphan.verify_cell(row, Path(row['run'])),
                    'no independently reviewed terminal event for '+tid)
        if row['task'] in engineering.PUBLIC and detail['artifact_grade_state'] != 'graded':
            disposition = row.get('grade_disposition')
            require(disposition in (*TERMINAL_UNSCORED, 'orphan_retained_workspace_only',
                                     'official_score_unavailable'), 'public technical outcome missing for '+tid)
        require((row['status'] in formal_report.DECIDED) == (detail['on_time_full'] is not None),
                'delivery attribution disagrees with primary ledger for '+tid)
        require((row['status'] == 'passed') == (detail['on_time_full'] is True), 'primary pass mismatch for '+tid)

    retained = result['retained_after_interruption']
    require(len(retained) == 2 and {r['product'] for r in retained} == engineering.RETAINED_DASK.keys()
            and all(not r['evidence_issue'] and r['primary_artifact_eligible'] is False and
                    r['timed_submission_proven'] is False and r['grade_state'] != 'unverified' for r in retained),
            'interrupted Dask workspace review incomplete')
    for project in result['public_test_overlap']['projects'].values():
        require(not project.get('issue') and len(project['cells']) == 18 and
                all(not cell.get('issue') for cell in project['cells']), 'official public grade binding failed')


def rollup(rows):
    by_task = defaultdict(list)
    for row in rows:
        by_task[row['task']].append(row)
    require(all(sorted(r['repeat'] for r in block) == [1, 2, 3] for block in by_task.values()),
            'project has missing or duplicate repetitions')
    return dict(**engineering.summarize(rows), projects=len(by_task),
                projects_decided_three=sum(all(r['on_time_full'] is not None for r in group) for group in by_task.values()),
                projects_passed_three=sum(all(r['on_time_full'] is True for r in group) for group in by_task.values()))


def summary(result, destination):
    rows, total = result['trials'], result['total']
    groups = [('四个保留工程', set(engineering.DIMENSIONS)), ('两个公开版本升级工程', set(engineering.PUBLIC))]
    private = [r for r in rows if r['task'] in engineering.DIMENSIONS]
    extra = sum(r['artifact_full'] is True and r['on_time_full'] is not True for r in private)
    lines = ['# 六个大型工程的三方正式成绩', '',
             f"两种模型、三款 CLI 各在六个工程上运行三轮，共 108 次。{total['on_time_decided']} 次有可判定的按时交付结果，"
             f"{total['on_time_full']} 次按时通过全部验收。外部验收共评定 {total['graded_artifacts']} 份正式工件，"
             f"{total['full_artifacts']} 份全部通过。工程快照时间为 {result['snapshot_utc']}。", '',
             f"在 Click、DiskCache、NetworkX、TinyDB 上，有 {extra} 份通过验收的工件，其原回执未能核实请求的模型或推理档位。"
             "这些工件计入工件通过数，按时交付栏保留未知。独立请求复核另有逐席结论。"
             f"[72 席冻结数据及请求复核](<{destination}/heldout-72.json>)", '',
             "下表中，按时通过的分母是可判试次，工件全过的分母是获得独立验收的工件。"
             "最后一列依次列出三轮均按时通过、三轮均可判、计划运行的项目数。同一项目的三轮为重复测量。", '']
    for title, tasks in groups:
        part = [r for r in rows if r['task'] in tasks]
        s = engineering.summarize(part)
        lines += [f'## {title}（{len(part)} 席）', '',
                  f"共有 {s['on_time_full']}/{s['on_time_decided']} 次按时通过，"
                  f"{s['full_artifacts']}/{s['graded_artifacts']} 份已验工件全部通过。", '',
                  '| 网关模型 | 产品 | 计划试次 | 按时通过 / 可判 | 工件全过 / 已评 | 三轮均过 / 均可判 / 计划工程 |',
                  '|---|---|---:|---:|---:|---:|']
        for model, model_name in MODELS.items():
            for cli, cli_name in PRODUCTS.items():
                s = rollup([r for r in part if (r['model'],r['product']) == (model,cli)])
                lines.append(f"| {model_name} | {cli_name} | {s['planned']} | {s['on_time_full']}/{s['on_time_decided']} | "
                             f"{s['full_artifacts']}/{s['graded_artifacts']} | "
                             f"{s['projects_passed_three']}/{s['projects_decided_three']}/{s['projects']} |")
        lines.append('')
    lines += ['公开工程按 DVC 3.12.0 → 3.13.0、Dask 2023.6.0 → 2023.6.1 的官方目标及回归测试验收。'
              '官方矩阵保留原评分记录。同一份补丁在独立复评取得的分项成绩可计入工件验收。原次交付的时限与产品终态按原回执认定。'
              f'[DVC 原矩阵](<{destination}/dvc-final.json>) · [Dask 原矩阵](<{destination}/dask-final.json>)',
              '']
    for row in rows:
        if row['status'] == 'product_error' and row.get('grade_disposition') == 'same_patch_official_scored':
            tests = row['public_tests']
            lines += [f"{engineering.PUBLIC[row['task']]} 的 {MODELS[row['model']]} / {PRODUCTS[row['product']]} "
                      f"第 {row['repeat']} 轮以产品错误结束。原补丁经复评，目标获分 "
                      f"{engineering.grade_fraction(tests, 'FAIL_TO_PASS')}，回归获分 "
                      f"{engineering.grade_fraction(tests, 'PASS_TO_PASS')}。该轮按时交付计为失败。"
                      f"[原回执](<{row['evidence']['receipt']['path']}>) · [官方复评](<{row['evidence']['grade']['path']}>)", '']
    lines += ['Dask 的 GLM 第 2 轮有两次宿主记录中断。Claude Code 在截止后仍运行，记超时。'
              'Kiana 缺少足以判定是否按时结束的证据，交付未知。两份事后留存的工作区有独立验收记录，计入 108 席的仍为原试次。'
              f'[逐项测试、原补丁复评与留存工件](<{destination}/details.md>)', '',
              f'[108 份原试次的状态与证据](<{destination}/ledger.json>) · '
              f'[逐席机器成绩](<{destination}/results.json>) · [文件摘要](<{destination}/seal.json>)', '']
    return '\n'.join(lines).encode()


def encode(value):
    # Evidence maps may be assembled from sets. Freeze the same bytes across processes.
    return (json.dumps(value, ensure_ascii=False, sort_keys=True, allow_nan=False, indent=2) + '\n').encode()


def make_payload(data, destination, source):
    matrices, waiting = seal_formal.public_matrices(source)
    require(not waiting and set(matrices) == set(engineering.PUBLIC), 'public matrices not final')
    frozen = (data/'reports'/PRIVATE_SEAL).read_bytes()
    require(engineering.digest(frozen) == PRIVATE_SHA, 'the frozen 72-seat held-out seal changed')
    result = engineering.build_rows(source['trials'], source['plans'], source['read_finished_utc'])
    check_evidence(source, result, json.loads(frozen))
    return {'ledger.json': encode(source), 'results.json': encode(result),
            'heldout-72.json': frozen, 'dvc-final.json': matrices[formal_report.DVC][1],
            'dask-final.json': matrices[formal_report.DASK][1], 'summary.md': summary(result, destination),
            'details.md': engineering.markdown(result).encode()}


def doc_copy(path, content, *, write):
    if path.exists():
        require(path.is_file() and path.read_bytes() == content, 'existing Markdown differs from the seal: '+str(path))
    elif write:
        path.parent.mkdir(parents=True, exist_ok=True)
        with TemporaryDirectory(dir=path.parent) as tmp:
            staged = Path(tmp)/'summary.md'
            staged.write_bytes(content)
            try:
                os.link(staged, path)
            except FileExistsError:
                doc_copy(path, content, write=False)


def sealed_files(source, payload):
    digests = {name:engineering.digest(raw) for name, raw in payload.items()}
    seal = dict(schema=1, status='sealed', trials=108, captured_utc=source['read_finished_utc'], files=digests)
    return {**payload, 'seal.json':encode(seal)}


def publish(data, destination, markdown_path, *, issue=False):
    def verified_archive(source):
        sealed_at = json.loads((destination/'seal.json').read_bytes())['captured_utc']
        stamp = seal_formal.primary_gate.timestamp(sealed_at)
        require(stamp <= datetime.now(timezone.utc), 'engineering seal timestamp is in the future')
        source = {**source, 'read_finished_utc':sealed_at}
        files = sealed_files(source, make_payload(data, destination, source))
        require({f.name for f in destination.iterdir()} == files.keys() and
                all((destination/name).read_bytes() == raw for name, raw in files.items()),
                'engineering archive differs from original evidence')
        doc_copy(markdown_path, files['summary.md'], write=issue)
        return dict(status='sealed', closed=108, seal=str(destination/'seal.json'), markdown_exists=markdown_path.exists())

    source = read_source(data)
    state = readiness(source)
    if state['status'] == 'pending':
        require(not destination.exists(), 'sealed engineering evidence is no longer terminal')
        return state
    if destination.exists():
        return verified_archive(source)

    files = sealed_files(source, make_payload(data, destination, source))
    doc_copy(markdown_path, files['summary.md'], write=False)
    if not issue:
        return dict(status='ready', closed=108)
    destination.parent.mkdir(parents=True, exist_ok=True)
    with TemporaryDirectory(prefix='.engineering-108-', dir=destination.parent) as tmp:
        stage = Path(tmp)/'archive'
        stage.mkdir()
        for name, raw in files.items():
            (stage/name).write_bytes(raw)
            (stage/name).chmod(0o400)
        latest = read_source(data)
        require(readiness(latest)['status'] == 'ready', 'engineering source reopened during sealing')
        latest = {**latest, 'read_finished_utc':source['read_finished_utc']}
        require(latest == source and sealed_files(latest, make_payload(data, destination, latest)) == files,
                'engineering evidence changed during sealing')
        try:
            stage.rename(destination)
        except OSError:
            if not (destination/'seal.json').is_file():
                raise
            return verified_archive(latest)
    doc_copy(markdown_path, files['summary.md'], write=True)
    return dict(status='sealed', closed=108, seal=str(destination/'seal.json'), markdown_exists=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--data', type=Path, default=Path('/data/kiana-evals'))
    parser.add_argument('--output', type=Path)
    parser.add_argument('--markdown', type=Path, default=MARKDOWN)
    parser.add_argument('--publish', action='store_true', help='publish the verified archive and Chinese report')
    args = parser.parse_args()
    data = args.data.resolve()
    destination = (args.output or data/'reports/formal-engineering-sealed-108').resolve()
    markdown = args.markdown.resolve()
    require(not markdown.is_relative_to(destination) and not markdown.is_relative_to(data/'runs')
            and not destination.is_relative_to(data/'runs'), 'output overlaps archive or original run directories')
    result = publish(data, destination, markdown, issue=args.publish)
    print(json.dumps(result, ensure_ascii=False))
    return 3 if result['status'] == 'pending' else 0


if __name__ == '__main__':
    raise SystemExit(main())
