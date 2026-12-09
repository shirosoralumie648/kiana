"""Count driver-mediated CLI operations from the original sealed Work trial receipts and process logs."""
from collections import Counter
from hashlib import sha256
import json
from pathlib import Path

from formal_report import require
from native_work import events


SEAL_SHA = 'e146556014dcf943b630792ffc70194366da8598b5016ea67aff3a0a4c29adb9'
FIELDS = ('cli_processes', 'prompts', 'session_opens', 'session_resumes', 'target_changes',
          'work_creates', 'work_use', 'work_focus')


def file_bytes(path):
    require(path.resolve() == path and path.is_file(), 'invalid original evidence path')
    return path.read_bytes()


def inspect_trial(directory, raw, stages):
    client = raw['product']
    require(raw['status'] in ('completed', 'checkpoint_failed') and stages['status'] == raw['status'],
            'original trial lacks a conclusive delivery boundary')
    is_work = client == 'kiana'
    require(raw['interaction'] == ('kiana-work-focus' if is_work else 'native-per-task-session'),
            'unexpected native interaction mode')
    logs = sorted(directory.glob('turn-*.stdout'))
    require([p.name for p in logs] == [f'turn-{i:03d}.stdout' for i in range(1, len(logs) + 1)],
            'incomplete original process log sequence')
    counts = dict.fromkeys(FIELDS, 0)
    evidence = []

    def next_process(kind, event):
        index = len(evidence)
        require(index < len(logs), 'missing CLI process log')
        path = logs[index]
        data = file_bytes(path)
        evidence.append(dict(path=str(path), sha256=sha256(data).hexdigest(), kind=kind, event=event))
        return events(data.decode('utf-8'))

    def successful(event, session):
        return (event.get('session_id') == session and event.get('subtype') == 'success'
                and not event.get('is_error'))

    sessions, works = {}, {}
    previous_target = None
    for turn in raw['turns']:
        session, target, channel = turn['session_id'], turn['work'], turn['channel']
        repeat_session = channel in sessions
        require(turn['resumed'] is repeat_session and
                ((sessions[channel] == session) if repeat_session else session not in sessions.values()),
                'reopened or resumed session differs from previous prompts')
        sessions[channel] = session
        event = turn['event']
        if is_work:
            work = turn['work_id']
            if target not in works:
                require(work not in works.values(), 'two targets bound to the same Work')
                result = [e for e in next_process('create_work', event) if e.get('type') == 'result']
                expected = f'Created work {work} (Evaluation task {target})'
                require(len(result) == 1 and successful(result[0], session) and result[0].get('num_turns') == 0
                        and (result[0].get('result') or '').splitlines()[:1] == [expected],
                        'missing native Work creation attestation')
                works[target] = work
                counts['work_creates'] += 1
            require(works[target] == work, 'existing Work identity changed')
        log = next_process('prompt', event)
        if client == 'codex':
            starts = [e.get('thread_id') for e in log if e.get('type') == 'thread.started']
            ends = [e.get('type') for e in log if e.get('type') in ('turn.completed', 'turn.failed')]
            require(starts == [session] and ends == ['turn.completed'], 'original Codex attestation mismatch')
        else:
            results = [e for e in log if e.get('type') == 'result']
            if is_work:
                require(len(results) == 3 and all(successful(e, session) and e.get('num_turns') == 0
                        and e.get('result') == f'Active work: {work}' for e in results[:2]),
                        'missing original Work activation and focus')
                results = results[2:]
                counts['work_use'] += 1
                counts['work_focus'] += 1
            require(len(results) == 1 and successful(results[0], session), 'native prompt attestation mismatch')
        counts['prompts'] += 1
        counts['session_resumes' if repeat_session else 'session_opens'] += 1
        counts['target_changes'] += int(previous_target is not None and target != previous_target)
        previous_target = target
    require(len(evidence) == len(logs), 'unexpected extra original CLI call')
    counts['cli_processes'] = len(evidence)
    return dict(state='verified', counts=counts, evidence=evidence)


def group_counts(rows):
    verified = [r for r in rows if r['operations']['state'] == 'verified']
    totals = Counter()
    for r in verified:
        totals.update(r['operations']['counts'])
    withheld = sum(r['operations'].get('withheld', 0) for r in rows if r['operations']['state'] != 'verified')
    withheld += sum(sum(s['delivery'] == 'withheld' for phase, s in r['stages'].items() if phase != 'final')
                    for r in verified)
    signals = len(rows) * 3 - totals['prompts'] - withheld
    return dict(planned=len(rows), verified=len(verified), unknown=len(rows) - len(verified),
                withheld=withheld, unknown_prompts=signals, **{k: totals[k] for k in FIELDS})


def attach(data, seal):
    if not seal.exists():
        return
    sealed_bytes = file_bytes(seal)
    require(sha256(sealed_bytes).hexdigest() == SEAL_SHA, 'original Work seal digest mismatch')
    frozen = json.loads(sealed_bytes)
    root = Path(data['source_run'])
    index = {r['trial_id']: r for r in frozen['trials']}
    require(frozen['source_sha256'] == data['source_sha256'] and frozen['run'] == str(root)
            and frozen['suite'] == data['suite'] and len(index) == frozen['planned'] == 432
            and set(index) == {r['trial_id'] for r in data['cells']}, 'different sealed original trials')
    plan = root/'plan.json'
    plan_bytes = file_bytes(plan)
    require(sha256(plan_bytes).hexdigest() == frozen['source_sha256'][str(plan)], 'changed Work plan')
    client_file = root/'runner/tools/native_work.py'
    client_sha = json.loads(plan_bytes)['runner']['tools/native_work.py']
    require(sha256(file_bytes(client_file)).hexdigest() == client_sha, 'changed original CLI implementation')
    for row in data['cells']:
        original = index[row['trial_id']]
        withheld = 0
        try:
            require(all(original[k] == row[k] for k in ('task','model','product','repeat','condition','receipt','receipt_sha256')),
                    'original operations do not match the sealed seat')
            path = Path(row['receipt'])
            receipt = file_bytes(path)
            require(sha256(receipt).hexdigest() == original['receipt_sha256'], 'changed original receipt')
            raw = json.loads(receipt)
            require(row['status'] == raw['status'], 'independent stage analysis lacks a valid receipt')
            withheld = sum(s['delivery'] == 'withheld' for phase, s in row['stages'].items() if phase != 'final')
            row['operations'] = inspect_trial(path.parent, raw, row)
        except (ValueError, TypeError, KeyError, AttributeError, OSError) as error:
            row['operations'] = dict(state='unknown', withheld=withheld, reason=type(error).__name__)
    groups = []
    for group in data['by_product_model_condition']:
        keys = {k:group[k] for k in ('product','model','condition')}
        rows = [r for r in data['cells'] if all(r[k] == v for k,v in keys.items())]
        verified = [r for r in rows if r['operations']['state'] == 'verified']
        groups.append(dict(**keys, totals=group_counts(rows),
                           three_prompts=group_counts([r for r in verified if r['operations']['counts']['prompts'] == 3]),
                           fewer_prompts=group_counts([r for r in verified if r['operations']['counts']['prompts'] < 3])))
    data['native_operations'] = dict(seal={'path': str(seal), 'sha256': SEAL_SHA},
                                     native_client={'path': str(client_file), 'sha256': client_sha},
                                     cohort=group_counts(data['cells']), groups=groups)


def markdown(section):
    cohort = section['cohort']
    lines = ['', '## 实际投递与原生 CLI 操作', '',
             f"核对了 {cohort['verified']}/{cohort['planned']} 次试次的封存回执和逐进程输出。"
             f"共核实 {cohort['cli_processes']} 次原生 CLI 调用、{cohort['prompts']} 个已确认用户阶段，"
             f"{cohort['withheld']} 个阶段因更早检查点失败而未投递，{cohort['unknown_prompts']} 个阶段的操作数未知。"
             '每次调用启动一个 CLI 进程。一次进程可同时处理控制命令和用户提示。真实用户的手动操作数未采集。', '',
             '| 产品 | 模型 | 顺序 | 操作可核 / 计划 | 提示已投递 / 未投递 / 未知 | CLI 进程 | '
             '首次使用会话 / 复用会话的提示 | A、B 目标变更 | Work 创建 / use / focus |',
             '|---|---|---|---:|---:|---:|---:|---:|---:|']
    for group in section['groups']:
        t = group['totals']
        work = f"{t['work_creates']} / {t['work_use']} / {t['work_focus']}" if group['product'] == 'kiana' else '不适用'
        lines.append(f"| {group['product']} | {group['model'].split('/')[-1]} | {group['condition']} | "
                     f"{t['verified']} / {t['planned']} | {t['prompts']} / {t['withheld']} / {t['unknown_prompts']} | "
                     f"{t['cli_processes']} | {t['session_opens']} / {t['session_resumes']} | {t['target_changes']} | {work} |")
    lines += ['', '首次使用与复用按试次内已投递提示的原生会话 ID 判定。相邻提示从 A 到 B 或从 B 到 A 各算一次目标变更。'
              'Kiana 在同一会话内创建并选取 Work，每次投递都执行 use 和 focus，同一个 Work 再次选取也会计数。'
              'Codex CLI 和 Claude Code 以各自的会话区分 A 和 B。各产品的模型内部工具调用与外部评分器进程另行统计。', '',
              '| 产品 | 模型 | 顺序 | 三次提示齐全的试次 / CLI 进程 | 提前停止的试次 / 已投递提示 / CLI 进程 |',
              '|---|---|---|---:|---:|']
    for group in section['groups']:
        full, early = group['three_prompts'], group['fewer_prompts']
        lines.append(f"| {group['product']} | {group['model'].split('/')[-1]} | {group['condition']} | "
                     f"{full['verified']} / {full['cli_processes']} | "
                     f"{early['verified']} / {early['prompts']} / {early['cli_processes']} |")
    lines += ['', '检查点失败可发生在第三个提示之后。上表按已确认的用户阶段数分组，正式交付成绩仍由各阶段验收决定。'
              '逐席的回执与每次调用的文件摘要列于机器可读快照。'
              f"[432 席封存清单]({section['seal']['path']}) · [原生 CLI 调用实现]({section['native_client']['path']})"]
    return lines
