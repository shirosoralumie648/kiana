"""Reconstruct strict Work interactions from native process output in a temporary run."""
from hashlib import sha256
import json
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest
from uuid import uuid4

import switch_formal_stages
import switch_operations
from test_switch_formal_stages import make


PRIVATE_TEXT = 'private candidate answer must stay in the source log'


def receipt(product, condition='switch', stop_at=None):
    raw = make(condition, product, stop_at)
    raw.update(product=product, condition=condition,
               interaction='kiana-work-focus' if product == 'kiana' else 'native-per-task-session')
    return raw


def process_outputs(raw):
    processes = []
    works = set()
    for turn in raw['turns']:
        session = turn['session_id']
        result = dict(type='result', subtype='success', is_error=False, session_id=session,
                      num_turns=1, result=PRIVATE_TEXT)
        if raw['product'] == 'codex':
            processes.append([dict(type='thread.started', thread_id=session),
                              dict(type='item.completed', item=dict(type='agent_message', text=PRIVATE_TEXT)),
                              dict(type='turn.completed', usage={})])
        elif raw['product'] == 'claude-code':
            processes.append([result])
        else:
            target = turn['work']
            work_id = turn['work_id']
            if target not in works:
                creation = f'Created work {work_id} (Evaluation task {target})\n  uid: {uuid4()}\n  state: open'
                processes.append([dict(result, num_turns=0, result=creation)])
                works.add(target)
            selection = dict(result, num_turns=0, result=f'Active work: {work_id}')
            processes.append([selection, selection, result])
    return processes


def write_outputs(folder, processes):
    for number, records in enumerate(processes, 1):
        stem = folder / f'turn-{number:03d}'
        stem.with_suffix('.stdout').write_text(''.join(json.dumps(r) + '\n' for r in records))
        stem.with_suffix('.stderr').write_bytes(b'')


def inspect(folder, raw):
    stages = switch_formal_stages.analyze(raw, raw['condition'], raw['product'])
    return switch_operations.inspect_trial(folder, raw, stages)


class OperationTests(unittest.TestCase):
    def test_completed_runs_bind_processes_and_separate_prompts_from_commands(self):
        for product in ('kiana', 'codex', 'claude-code'):
            for condition, changes in [('switch', 2), ('serial', 1)]:
                with self.subTest(product=product, condition=condition), TemporaryDirectory() as tmp:
                    folder = Path(tmp)
                    raw = receipt(product, condition)
                    write_outputs(folder, process_outputs(raw))
                    result = inspect(folder, raw)
                    self.assertEqual(result['state'], 'verified')
                    counts = result['counts']
                    self.assertEqual(counts['prompts'], 3)
                    self.assertEqual(counts['target_changes'], changes)
                    if product == 'kiana':
                        self.assertEqual(counts['cli_processes'], 5)
                        self.assertEqual((counts['session_opens'], counts['session_resumes']), (1, 2))
                        self.assertEqual((counts['work_creates'], counts['work_use'], counts['work_focus']), (2, 3, 3))
                    else:
                        self.assertEqual(counts['cli_processes'], 3)
                        self.assertEqual((counts['session_opens'], counts['session_resumes']), (2, 1))
                    evidence = result['evidence']
                    self.assertEqual(len(evidence), counts['cli_processes'])
                    for index, entry in enumerate(evidence, 1):
                        artifact = folder / f'turn-{index:03d}.stdout'
                        self.assertEqual(entry['path'], str(artifact))
                        self.assertEqual(entry['sha256'], sha256(artifact.read_bytes()).hexdigest())
                    self.assertNotIn(PRIVATE_TEXT, json.dumps(result))

    def test_failed_first_checkpoint_withholds_b_and_return(self):
        for product in ('kiana', 'codex', 'claude-code'):
            with self.subTest(product=product), TemporaryDirectory() as tmp:
                folder = Path(tmp)
                raw = receipt(product, stop_at='a-start')
                write_outputs(folder, process_outputs(raw))
                counts = inspect(folder, raw)['counts']
                self.assertEqual((counts['prompts'], counts['target_changes'], counts['session_resumes']), (1, 0, 0))
                self.assertEqual(counts['cli_processes'], 2 if product == 'kiana' else 1)
                if product == 'kiana':
                    self.assertEqual((counts['work_creates'], counts['work_use'], counts['work_focus']), (1, 1, 1))

    def test_missing_shifted_or_surplus_processes_cannot_verify_a_full_receipt(self):
        for problem in ('missing', 'shifted', 'surplus'):
            with self.subTest(problem=problem), TemporaryDirectory() as tmp:
                folder = Path(tmp)
                raw = receipt('codex')
                write_outputs(folder, process_outputs(raw))
                last = folder / 'turn-003.stdout'
                if problem == 'missing':
                    last.unlink()
                elif problem == 'shifted':
                    (folder / 'turn-002.stdout').rename(folder / 'turn-004.stdout')
                else:
                    (folder / 'turn-004.stdout').write_bytes(last.read_bytes())
                with self.assertRaises((ValueError, OSError)):
                    inspect(folder, raw)

    def test_foreign_session_and_unacknowledged_tool_reply_are_rejected(self):
        for product in ('kiana', 'codex', 'claude-code'):
            with self.subTest(product=product), TemporaryDirectory() as tmp:
                folder = Path(tmp)
                raw = receipt(product)
                processes = process_outputs(raw)
                if product == 'codex':
                    processes[-1][0]['thread_id'] = str(uuid4())
                elif product == 'kiana':
                    processes[-1] = [processes[-1][0], processes[-1][-1]]
                else:
                    processes[-1][0]['session_id'] = str(uuid4())
                write_outputs(folder, processes)
                with self.assertRaises(ValueError):
                    inspect(folder, raw)

    def test_matching_merged_logs_still_require_distinct_a_and_b_identities(self):
        for product in ('kiana', 'codex', 'claude-code'):
            with self.subTest(product=product), TemporaryDirectory() as tmp:
                folder = Path(tmp)
                raw = receipt(product)
                first, second = raw['turns'][:2]
                identity = 'work_id' if product == 'kiana' else 'session_id'
                second[identity] = first[identity]
                write_outputs(folder, process_outputs(raw))
                with self.assertRaises(ValueError):
                    inspect(folder, raw)

    def test_success_early_stop_and_missing_evidence_have_separate_denominators(self):
        rows = []
        with TemporaryDirectory() as tmp:
            for index, stop_at in enumerate([None, 'a-start']):
                raw = receipt('codex', stop_at=stop_at)
                folder = Path(tmp) / str(index)
                folder.mkdir()
                write_outputs(folder, process_outputs(raw))
                stages = switch_formal_stages.analyze(raw, 'switch', 'codex')
                rows.append(dict(stages, operations=switch_operations.inspect_trial(folder, raw, stages)))
        # This seat never produced an attested terminal receipt.
        rows.append(dict(stages=switch_formal_stages.blank_stages(), operations={'state': 'unknown'}))
        counts = switch_operations.group_counts(rows)
        self.assertEqual((counts['planned'], counts['verified'], counts['unknown']), (3, 2, 1))
        self.assertEqual((counts['prompts'], counts['withheld'], counts['unknown_prompts']), (4, 2, 3))
        self.assertEqual(counts['cli_processes'], 4)

    def test_unverified_native_output_can_retain_withheld_stages_from_its_bound_seal(self):
        raw = receipt('kiana', stop_at='a-start')
        stages = switch_formal_stages.analyze(raw, 'switch', 'kiana')
        bound = dict(stages, operations={'state': 'unknown', 'withheld': 2})
        unbound = dict(stages, operations={'state': 'unknown'})
        for row, withheld, unknown in [(bound, 2, 1), (unbound, 0, 3)]:
            with self.subTest(withheld=withheld):
                counts = switch_operations.group_counts([row])
                self.assertEqual((counts['planned'], counts['verified'], counts['unknown']), (1, 0, 1))
                self.assertEqual((counts['prompts'], counts['withheld'], counts['unknown_prompts']),
                                 (0, withheld, unknown))


if __name__ == '__main__':
    unittest.main()
