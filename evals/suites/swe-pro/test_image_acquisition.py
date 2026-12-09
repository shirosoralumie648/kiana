"""Exercise pull evidence with an isolated directory and a substitute Docker process."""
from concurrent.futures import ThreadPoolExecutor
import json
from pathlib import Path
import subprocess
from tempfile import TemporaryDirectory
from threading import Event
import unittest
from unittest.mock import patch

import image_acquisition as acquisition

IMAGE = acquisition.REGISTRY + '@sha256:' + 'a' * 64
OTHER_IMAGE = acquisition.REGISTRY + '@sha256:' + 'b' * 64


class PullTests(unittest.TestCase):
    def setUp(self):
        temp = TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.work = Path(temp.name)
        self.first = self.work / 'image-pull' / 'attempt-001.json'
        mock = patch.object(acquisition.subprocess, 'run')
        self.run_docker = mock.start()
        self.addCleanup(mock.stop)

    def result(self, code=0, stderr=b''):
        self.run_docker.return_value = subprocess.CompletedProcess([], code, stderr=stderr)

    def test_start_record_precedes_docker_and_success_uses_exact_digest(self):
        def inspect(command, **kwargs):
            self.assertEqual(command, ['docker', 'pull', '--platform', 'linux/amd64', IMAGE])
            self.assertEqual(kwargs['timeout'], 7200)
            self.assertEqual(kwargs['stdout'], subprocess.DEVNULL)
            self.assertEqual(kwargs['stderr'], subprocess.PIPE)
            before = acquisition.attempts(self.work, IMAGE)
            self.assertEqual(len(before), 1)
            self.assertEqual((before[0]['stage'], before[0]['image']), ('image_pull', IMAGE))
            self.assertEqual((before[0]['status'], before[0]['finished_at_unix'], before[0]['returncode']),
                             ('running', None, None))
            return subprocess.CompletedProcess(command, 0, stderr=b'never-store-this-warning')
        self.run_docker.side_effect = inspect
        out = acquisition.pull(self.work, IMAGE)
        self.assertEqual(out['status'], 'succeeded')
        self.assertEqual(out['returncode'], 0)
        self.assertGreaterEqual(out['finished_at_unix'], out['started_at_unix'])
        self.assertEqual(acquisition.attempts(self.work, IMAGE), [out])
        self.assertNotIn('never-store', self.first.read_text())

    def test_timeout_carries_no_exit_and_retries_append_without_overwriting(self):
        self.run_docker.side_effect = subprocess.TimeoutExpired('docker', 2, stderr=b'private-secret')
        first = acquisition.pull(self.work, IMAGE, 2)
        before = self.first.read_bytes()
        self.assertEqual((first['attempt'], first['timeout_seconds'], first['status'], first['returncode']),
                         (1, 2, 'timeout', None))
        self.run_docker.side_effect = None
        self.result(0)
        second = acquisition.pull(self.work, IMAGE, 3)
        self.assertEqual((second['attempt'], second['status']), (2, 'succeeded'))
        self.assertEqual(acquisition.attempts(self.work, IMAGE), [first, second])
        self.assertEqual(before, self.first.read_bytes())
        self.assertNotIn(b'private-secret', before)
        self.assertTrue(self.first.with_name('attempt-002.json').is_file())

    def test_conservative_error_classification_without_retaining_diagnostics(self):
        examples = {
            'transient_error': [
                'HTTP/1.1 429', 'unexpected status from GET request to https://ghcr.io/test: 503',
                'registry returned HTTP status code: 599', 'toomanyrequests: slow down',
                'net/http: TLS handshake timeout', 'read tcp 127.0.0.1: read: connection reset by peer',
                'dial tcp: lookup ghcr.io: Temporary failure in name resolution',
                'dial tcp 203.0.113.1:443: connect: connection refused',
                'net/http: request canceled (Client.Timeout exceeded while awaiting headers)',
                'Get "https://ghcr.io/v2/private-secret": EOF',
            ],
            'permanent_error': [
                'unexpected status code: 404', 'manifest unknown: manifest unknown',
                'unauthorized: authentication required (failed after a TLS handshake timeout)',
                'no space left on device; upstream 503 Service Unavailable',
                'rpc error: code = NotFound: manifest missing (upstream bad gateway)',
                'HTTP/2 403 Forbidden', 'disk quota exceeded', 'digest mismatch',
                'unexpected EOF while unpacking layer', 'failed to connect to Docker daemon',
                'x509: certificate signed by unknown authority',
                'unexpected status from GET request to https://ghcr.io:503/v2/private-secret: 401',
                'arbitrary problem 429: port 503',
            ],
        }
        for status, messages in examples.items():
            for message in messages:
                with self.subTest(message=message):
                    self.result(1, message.encode())
                    receipt = acquisition.pull(self.work, IMAGE, 4)
                    self.assertEqual((receipt['status'], receipt['returncode']), (status, 1))
                    path = self.first.with_name(f"attempt-{receipt['attempt']:03d}.json")
                    self.assertNotIn(message, path.read_text())
                    self.assertNotIn('private-secret', path.read_text())

    def test_missing_executable_has_no_observed_return_code(self):
        self.run_docker.side_effect = FileNotFoundError('private-secret')
        record = acquisition.pull(self.work, IMAGE, 1)
        self.assertEqual((record['status'], record['returncode']), ('permanent_error', None))
        self.assertEqual(acquisition.attempts(self.work, IMAGE), [record])
        self.assertNotIn('private-secret', self.first.read_text())

    def test_wrong_identity_bad_history_and_unfinished_attempt_block_new_dispatch(self):
        self.assertEqual(acquisition.attempts(self.work, IMAGE), [])
        for image in ('repo/temp:latest', acquisition.REGISTRY + ':test', IMAGE + '0', OTHER_IMAGE.upper()):
            with self.assertRaises(ValueError):
                acquisition.pull(self.work, image, 1)
        for timeout in (0, -1, True, 1.5):
            with self.assertRaises(ValueError):
                acquisition.pull(self.work, IMAGE, timeout)
        self.run_docker.assert_not_called()
        self.result()
        good = acquisition.pull(self.work, IMAGE, 1)
        with self.assertRaises(ValueError):
            acquisition.attempts(self.work, OTHER_IMAGE)
        for changes in ({'attempt': 2}, {'attempt': True}, {'stage': 'controls'}, {'returncode': 1},
                        {'status': 'timeout'}, {'status': 'unknown'}, {'status': 'running'},
                        {'started_at_unix': float('nan')}, {'finished_at_unix': None}):
            with self.subTest(changes=changes):
                self.first.write_text(json.dumps({**good, **changes}))
                with self.assertRaises(ValueError):
                    acquisition.attempts(self.work, IMAGE)
        running = {**good, 'status': 'running', 'returncode': None, 'finished_at_unix': None}
        self.first.write_text(json.dumps(running))
        self.assertEqual(acquisition.attempts(self.work, IMAGE), [running])
        with self.assertRaisesRegex(ValueError, 'lacks a terminal receipt'):
            acquisition.pull(self.work, IMAGE, 1)
        second = self.first.with_name('attempt-002.json')
        second.write_text(json.dumps({**good, 'attempt': 2}))
        with self.assertRaisesRegex(ValueError, 'unfinished'):
            acquisition.attempts(self.work, IMAGE)
        self.first.unlink()
        with self.assertRaisesRegex(ValueError, 'sequence'):
            acquisition.attempts(self.work, IMAGE)
        self.run_docker.assert_called_once()

    def test_concurrent_pull_cannot_allocate_another_attempt(self):
        started, finish = Event(), Event()
        def block(command, **kwargs):
            started.set()
            self.assertTrue(finish.wait(3))
            return subprocess.CompletedProcess(command, 0, stderr=b'')
        self.run_docker.side_effect = block
        with ThreadPoolExecutor(max_workers=1) as pool:
            first = pool.submit(acquisition.pull, self.work, IMAGE, 22)
            try:
                self.assertTrue(started.wait(3))
                with self.assertRaises(BlockingIOError):
                    acquisition.pull(self.work, IMAGE, 22)
                self.assertEqual(len(acquisition.attempts(self.work, IMAGE)), 1)
            finally:
                finish.set()
            self.assertEqual(first.result()['status'], 'succeeded')
        self.run_docker.assert_called_once()


if __name__ == '__main__':
    unittest.main()
