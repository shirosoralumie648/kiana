"""Replay verifier lifecycle events in a synthetic process tree without starting containers."""
from copy import deepcopy
from hashlib import sha256
import json
import os
from pathlib import Path
import shutil
from tempfile import TemporaryDirectory
import time
import unittest
from unittest.mock import patch

from eval_manifest import generate_plan
import swe_grader_clock as clock


TASK = 'instance_example__example-' + 'c' * 40 + '-vfixture'
IMAGE = clock.REGISTRY + '@sha256:' + 'a' * 64
CID = 'b' * 64
PROFILE = {'version': 2, 'shell': ['/bin/bash', '-c'], 'network': 'none'}
MODELS = ['workbuddy/deepseek-v4.1-flash', 'workbuddy/glm-5.3-flash']


def put(path, value):
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(json.dumps(value, indent=2) + '\n')


class ClockTests(unittest.TestCase):
    def setUp(self):
        tmp = TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name).resolve()
        self.source = self.root / 'checkout'
        self.task = self.source / 'v2/tasks' / TASK
        (self.task / 'tests').mkdir(parents=True)
        short = sha256(TASK.encode()).hexdigest()[:16]
        self.matrix = self.root / 'runs' / clock.RUN / 'tasks' / short / (clock.RUN + '-' + short)
        self.plan = generate_plan(dict(run_id=self.matrix.name, products=['kiana', 'codex', 'claude-code'],
                                       suites=[dict(suite='swe-pro-v2-formal', tasks=[TASK],
                                                    conditions=MODELS, repeats=1)]))
        self.trial = self.plan['trials'][0]
        self.local_id = self.trial['trial_id']
        self.directory = self.matrix / self.local_id
        self.grade = self.directory / 'grade'
        self.grade.mkdir(parents=True)
        self.patch_file = self.directory / 'candidate.patch'
        self.patch_file.write_bytes(b'original submitted patch\n')
        self.submission = dict(status='completed', turn={}, actor_seconds=12.3,
                               patch_sha256=sha256(self.patch_file.read_bytes()).hexdigest(),
                               model=self.trial['condition'], product=self.trial['product'],
                               tag=self.trial['product'] + '__' + self.local_id)
        put(self.directory / 'submitted.json', self.submission)
        put(self.matrix / 'protocol.json', dict(plan=self.plan, official_image=IMAGE))
        argv = clock.verifier_command(self.task, IMAGE, 'patch', self.patch_file, PROFILE)
        self.invocation = dict(verifier_protocol=PROFILE, task=TASK, image=IMAGE,
                               kind='patch', argv=argv, timeout_seconds=3000)
        put(self.grade / 'invocation.json', self.invocation)
        self.log = self.grade / 'verifier.log'
        self.log.touch()
        self.metadata = [IMAGE, '/bin/bash', argv[-2:], [
            dict(Type='bind', Destination='/tests', Source=str(self.task / 'tests'), RW=False),
            dict(Type='bind', Destination='/tmp/submission.patch', Source=str(self.patch_file), RW=False),
        ], 'none']
        self.catalog = {IMAGE: {self.matrix: TASK}}
        self.archive = self.root / 'observer'
        self.proc = self.root / 'proc'
        self.proc.mkdir()
        self.pid = self.proc / '5392'
        self.start_ns = time.time_ns() - 3_000_000_000
        self.end_ns = self.start_ns + 2_000_000_000
        self.start_file = self.archive / 'starts' / (CID + '.json')
        self.final_file = self.archive / 'trials' / self.local_id / (CID + '.json')

    def logger(self, cid=CID, stdout=None, stderr=None):
        self.pid.mkdir()
        (self.pid / 'comm').write_text('docker\n')
        (self.pid / 'cmdline').write_bytes(b'docker\0start\0-a\0' + cid.encode() + b'\0')
        stat = ['0'] * 52
        stat[0], stat[1], stat[2] = self.pid.name, '(docker)', 'S'
        ticks = os.sysconf('SC_CLK_TCK')
        stat[21] = str(int((time.monotonic() - 4) * ticks))
        (self.pid / 'stat').write_text(' '.join(stat) + '\n')
        fds = self.pid / 'fd'
        fds.mkdir()
        (fds / '1').symlink_to(stdout or self.log)
        (fds / '2').symlink_to(stderr or self.log)

    def emit(self, action, nano, tail='', *, cid=CID, image=IMAGE, metadata=None):
        line = f'{action} {nano} {cid} {image} {tail}'.rstrip()
        observe = lambda _: self.metadata if metadata is None else metadata
        return clock.handle(line, self.archive, self.catalog, observe, source=self.source, proc_root=self.proc)

    def reject_without_measurement(self, *args, **kwargs):
        try:
            self.emit(*args, **kwargs)
        except (OSError, ValueError):
            pass
        self.assertFalse(self.final_file.exists())

    def test_binds_real_verifier_argv_plan_and_submission_shape(self):
        trial = clock.bind_grader(self.catalog[IMAGE], self.metadata, IMAGE, self.source)
        self.assertEqual(trial['trial_id'], self.local_id)
        self.assertEqual(trial['patch_sha256'], self.submission['patch_sha256'])
        self.assertEqual(trial['invocation_sha256'], sha256((self.grade / 'invocation.json').read_bytes()).hexdigest())
        self.assertEqual(trial['matrix'], str(self.matrix))

    def test_original_start_and_exit_are_replayable_and_tied_to_the_container(self):
        self.logger()
        self.emit('start', self.start_ns, '0')
        self.assertFalse(self.start_file.exists())
        self.emit('start', self.start_ns)
        self.assertTrue(self.start_file.is_file())
        self.assertFalse(self.final_file.exists())
        original = self.start_file.read_bytes()
        self.emit('start', self.start_ns)
        with self.assertRaises(ValueError):
            self.emit('start', self.start_ns + 1)
        self.assertEqual(self.start_file.read_bytes(), original)
        self.log.write_bytes(b'Required tests: 2\nRequired tests that passed: 2\n')
        shutil.rmtree(self.pid)
        self.emit('die', self.end_ns, '0')
        result = json.loads(self.final_file.read_bytes())
        self.assertEqual(result['schema'], 2)
        self.assertEqual(result['container_id'], CID)
        self.assertEqual(result['start_event_ns'], self.start_ns)
        self.assertEqual(result['die_event_ns'], self.end_ns)
        self.assertEqual(result['exit_code'], 0)
        self.assertEqual(result['start_record_sha256'], sha256(original).hexdigest())
        self.assertEqual(result['verifier_log_sha256'], sha256(self.log.read_bytes()).hexdigest())
        self.assertEqual(result['verifier_log_bytes'], len(self.log.read_bytes()))
        saved = self.final_file.read_bytes()
        self.emit('die', self.end_ns, '0')
        with self.assertRaises(ValueError):
            self.emit('die', self.end_ns + 1, '0')
        with self.assertRaises(ValueError):
            self.emit('die', self.end_ns, '1')
        self.assertEqual(self.final_file.read_bytes(), saved)

    def test_lost_die_without_status_or_before_start_does_not_fabricate_elapsed_time(self):
        self.emit('die', self.end_ns, '0')
        self.assertFalse(self.final_file.exists())
        self.logger()
        self.emit('start', self.start_ns)
        self.assertTrue(self.start_file.is_file())
        shutil.rmtree(self.pid)
        for instant, field in [(self.end_ns, ''), (self.end_ns, 'invalid'), (self.start_ns - 1, '0')]:
            with self.subTest(instant=instant, field=field):
                self.reject_without_measurement('die', instant, field)
        self.assertFalse(self.final_file.exists())

    def test_unrelated_docker_process_and_same_command_with_other_log_are_skipped(self):
        self.emit('start', self.start_ns)
        self.assertFalse(self.start_file.exists())
        other_log = self.root / 'replay.log'
        other_log.touch()
        for cid, stdout, stderr in [('0' * 64, self.log, self.log), (CID, other_log, other_log),
                                     (CID, self.log, other_log)]:
            with self.subTest(cid=cid, stdout=stdout, stderr=stderr):
                self.logger(cid, stdout, stderr)
                self.reject_without_measurement('start', self.start_ns)
                self.assertFalse(self.start_file.exists())
                shutil.rmtree(self.pid)

    def test_other_image_trial_controls_and_noncanonical_invocation_are_ignored(self):
        self.logger()
        foreign = deepcopy(self.metadata)
        foreign[0] = clock.REGISTRY + '@sha256:' + 'f' * 64
        self.emit('start', self.start_ns, image=foreign[0], metadata=foreign)
        self.assertFalse(self.start_file.exists())
        for change in ('observed image', 'wrong network', 'oracle', 'writable patch', 'another matrix'):
            metadata = deepcopy(self.metadata)
            if change == 'observed image':
                metadata[0] = foreign[0]
            elif change == 'wrong network':
                metadata[-1] = 'bridge'
            elif change == 'oracle':
                metadata[3][1]['Destination'] = '/solution'
            elif change == 'writable patch':
                metadata[3][1]['RW'] = True
            else:
                metadata[3][1]['Source'] = str(self.root / 'elsewhere' / self.local_id / 'candidate.patch')
            with self.subTest(change=change):
                self.reject_without_measurement('start', self.start_ns, metadata=metadata)
                self.assertFalse(self.start_file.exists())

        put(self.grade / 'invocation.json', dict(self.invocation, argv=['docker', 'run', IMAGE]))
        self.reject_without_measurement('start', self.start_ns)
        self.assertFalse(self.start_file.exists())

    def test_changed_plan_or_submitted_patch_does_not_bind_a_new_start(self):
        self.logger()
        put(self.matrix / 'protocol.json', dict(plan=dict(self.plan, trials=[]), official_image=IMAGE))
        self.reject_without_measurement('start', self.start_ns)
        self.assertFalse(self.start_file.exists())
        put(self.matrix / 'protocol.json', dict(plan=self.plan, official_image=IMAGE))
        self.patch_file.write_bytes(b'different candidate bytes')
        self.reject_without_measurement('start', self.start_ns)
        self.assertFalse(self.start_file.exists())

    def test_live_writer_must_close_before_exit_log_is_hashed(self):
        self.logger()
        self.emit('start', self.start_ns)
        with patch.object(clock.time, 'monotonic', side_effect=[10., 13.]):
            self.emit('die', self.end_ns, '1')
        self.assertFalse(self.final_file.exists())
        shutil.rmtree(self.pid)
        self.log.write_bytes(b'final write to the original log')
        self.emit('die', self.end_ns, '1')
        result = json.loads(self.final_file.read_bytes())
        self.assertEqual(result['exit_code'], 1)
        self.assertEqual(result['verifier_log_sha256'], sha256(self.log.read_bytes()).hexdigest())

    def assert_pending_exit_recovers(self, *, zombie):
        self.logger()
        self.emit('start', self.start_ns)
        pending = self.archive / 'pending' / (CID + '.json')
        with patch.object(clock, 'process_state', side_effect=PermissionError('process exiting')), \
                patch.object(clock.time, 'monotonic', side_effect=[10., 13., 15., 18.]):
            self.emit('die', self.end_ns, '1')
            original_exit = pending.read_bytes()
            clock.retry_pending(self.archive, self.proc)
            self.assertEqual(pending.read_bytes(), original_exit)
            self.assertFalse(self.final_file.exists())
        self.log.write_bytes(b'late output from the original verifier')
        if zombie:
            stat = self.pid / 'stat'
            stat.write_text(stat.read_text().replace('(docker) S', '(docker) Z'))
        else:
            shutil.rmtree(self.pid)
        clock.retry_pending(self.archive, self.proc)
        self.assertFalse(pending.exists())
        result = json.loads(self.final_file.read_bytes())
        self.assertEqual((result['start_event_ns'], result['die_event_ns'], result['exit_code']),
                         (self.start_ns, self.end_ns, 1))
        self.assertEqual(result['verifier_log_sha256'], sha256(self.log.read_bytes()).hexdigest())
        self.assertEqual(result['verifier_log_bytes'], len(self.log.read_bytes()))

    def test_denied_process_probe_retains_the_die_until_original_pid_disappears(self):
        self.assert_pending_exit_recovers(zombie=False)

    def test_denied_process_probe_retains_the_die_until_original_pid_is_a_zombie(self):
        self.assert_pending_exit_recovers(zombie=True)

    def test_same_path_different_inode_cannot_replace_the_original_exit_evidence(self):
        self.logger()
        self.emit('start', self.start_ns)
        shutil.rmtree(self.pid)
        for original in [self.log, self.grade / 'invocation.json']:
            with self.subTest(file=original.name):
                backup = original.with_suffix('.original')
                original.rename(backup)
                original.write_bytes(backup.read_bytes())
                self.reject_without_measurement('die', self.end_ns, '0')
                backup.replace(original)

    def test_live_process_without_expected_cli_argument_vector_cannot_bind(self):
        self.logger()
        for cmdline in [b'docker\0logs\0-f\0' + CID.encode() + b'\0',
                        b'docker\0start\0-a\0short-id\0']:
            (self.pid / 'cmdline').write_bytes(cmdline)
            self.reject_without_measurement('start', self.start_ns)
            self.assertFalse(self.start_file.exists())

    def test_catalog_uses_selected_formal_task_and_pinned_image(self):
        run = self.root / 'runs' / clock.RUN
        selection = self.root / 'selection.json'
        external = self.root / 'frozen-official-matrix'
        sha = IMAGE.split('@')[1]
        put(selection, dict(revision='frozen', tasks=[dict(id=TASK, split='formal'), dict(id='calib', split='calibration')]))
        record = dict(source='frozen', images={TASK: sha}, external_matrices={TASK: str(external)})
        put(run / 'protocol.json', record)
        with patch.object(clock, 'SELECTION', selection), patch.object(clock, 'read_lock', return_value={TASK: {'image_digest': sha}}):
            self.assertEqual(clock.load_catalog(self.root), {IMAGE: {external: TASK}})
            put(run / 'protocol.json', dict(record, images={TASK: 'sha256:' + '1' * 64}))
            with self.assertRaises(ValueError):
                clock.load_catalog(self.root)


if __name__ == '__main__':
    unittest.main()
