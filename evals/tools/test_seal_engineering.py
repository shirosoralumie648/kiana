from copy import deepcopy
from itertools import product
import json
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch

import engineering_results as engineering
import seal_engineering as seal


class EngineeringSealTests(unittest.TestCase):
    def setUp(self):
        tmp = TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.data = Path(tmp.name)
        self.destination = self.data / 'reports' / 'seal'
        self.markdown = self.data / 'docs' / 'results.md'
        tasks = [*engineering.DIMENSIONS, engineering.DVC, engineering.DASK]
        cells = []
        plans = {}
        for task, model, cli, repeat in product(tasks, engineering.MODELS, engineering.PRODUCTS, (1, 2, 3)):
            run = self.data / 'runs' / task
            manifest = str(run / 'plan.json')
            plans[manifest] = 'a' * 64
            trial_id = f"{task}-{model.split('/')[-1]}-{cli}-{repeat}"
            receipt = dict(path=str(run / trial_id / 'receipt.json'), sha256='b' * 64)
            cells.append(dict(track='engineering', condition='project', task=task, model=model, product=cli,
                              repeat=repeat, trial_id=trial_id, status='passed', raw_status='completed',
                              run=str(run), manifest=manifest, artifacts={'receipt': receipt}))
        self.source = dict(trials=cells, plans=plans, read_finished_utc='2026-12-01T01:00:00+00:00')

    def test_evidence_key_order_does_not_change_archived_bytes(self):
        first = {'artifacts': {'patch': 'a', 'receipt': 'b'}}
        second = {'artifacts': {'receipt': 'b', 'patch': 'a'}}
        self.assertEqual(seal.encode(first), seal.encode(second))

    def test_107_terminal_cells_cannot_publish(self):
        self.source['trials'][-1]['status'] = 'running'
        with patch.object(seal, 'read_source', return_value=self.source):
            result = seal.publish(self.data, self.destination, self.markdown, issue=True)
        self.assertEqual(result['status'], 'pending')
        self.assertFalse(self.destination.exists())
        self.assertFalse(self.markdown.exists())

    def test_all_terminal_cells_still_need_two_final_matrices(self):
        with patch('seal_formal.public_matrices', return_value=({}, [engineering.DASK])):
            self.assertEqual(seal.readiness(self.source)['status'], 'pending')

    def test_duplicate_ids_and_stale_evidence_fail_even_with_108_slots(self):
        changed = deepcopy(self.source)
        changed['trials'][0]['trial_id'] = changed['trials'][1]['trial_id']
        with self.assertRaisesRegex(ValueError, 'duplicated'):
            seal.readiness(changed)
        self.source['trials'][0]['status'] = 'stale'
        with self.assertRaisesRegex(ValueError, 'stale'):
            seal.readiness(self.source)

    def test_three_decided_rounds_and_three_passes_count_different_projects(self):
        outcomes = {
            'click': [(True, True), (True, True), (True, True)],
            'networkx': [(True, True), (False, False), (True, True)],
            'tinydb': [(True, True), (None, True), (True, True)],
        }
        rows = []
        for task, attempts in outcomes.items():
            for repeat, (timed, artifact) in enumerate(attempts, 1):
                status = {True: 'passed', False: 'failed', None: 'unverified'}[timed]
                rows.append(dict(task=task, model=engineering.MODELS[0], product='kiana', repeat=repeat,
                                 on_time_full=timed, artifact_full=artifact, status=status, patch=None,
                                 artifact_grade_state='graded', evidence_issue=None))
        result = seal.rollup(list(reversed(rows)))
        self.assertEqual((result['projects'], result['projects_decided_three'], result['projects_passed_three']),
                         (3, 2, 1))
        self.assertEqual((result['on_time_full'], result['on_time_decided'], result['full_artifacts']), (7, 8, 8))

    def publish_fixture(self, source, *, issue=True):
        def payload(data, destination, current):
            rows = json.dumps(current['trials'], sort_keys=True).encode()
            return {'summary.md': b'# Frozen results\n', 'rows.json': rows}

        with patch.object(seal, 'read_source', return_value=source), \
                patch.object(seal, 'readiness', return_value={'status': 'ready'}), \
                patch.object(seal, 'make_payload', side_effect=payload):
            return seal.publish(self.data, self.destination, self.markdown, issue=issue)

    def test_repeated_publish_with_new_read_time_preserves_original_bytes(self):
        first = self.publish_fixture(self.source)
        self.assertEqual(first['status'], 'sealed')
        originals = {path.name: path.read_bytes() for path in self.destination.iterdir() if path.is_file()}
        self.assertEqual(self.markdown.read_bytes(), originals['summary.md'])
        later = dict(self.source, read_finished_utc='2026-12-02T01:00:00+00:00')
        self.assertEqual(self.publish_fixture(later)['status'], 'sealed')
        self.assertEqual({path.name: path.read_bytes() for path in self.destination.iterdir() if path.is_file()},
                         originals)

    def test_read_only_preflight_never_writes_ready_results(self):
        result = self.publish_fixture(self.source, issue=False)
        self.assertIn(result['status'], ('ready', 'ready_for_verification'))
        self.assertFalse(self.destination.exists())
        self.assertFalse(self.markdown.exists())

    def test_existing_archive_tampering_is_detected(self):
        self.publish_fixture(self.source)
        summary = self.destination / 'summary.md'
        summary.chmod(0o600)
        summary.write_bytes(b'altered privately after sealing\n')
        with self.assertRaises(ValueError):
            self.publish_fixture(self.source)
        self.assertEqual(summary.read_bytes(), b'altered privately after sealing\n')
        self.assertEqual(self.markdown.read_bytes(), b'# Frozen results\n')

    def test_changed_original_evidence_fails_without_replacing_seal(self):
        self.publish_fixture(self.source)
        originals = {path.name: path.read_bytes() for path in self.destination.iterdir() if path.is_file()}
        changed = deepcopy(self.source)
        changed['trials'][0]['artifacts']['receipt']['sha256'] = 'c' * 64
        with self.assertRaises(ValueError):
            self.publish_fixture(changed)
        self.assertEqual({path.name: path.read_bytes() for path in self.destination.iterdir() if path.is_file()},
                         originals)

    def test_source_that_changes_during_publication_leaves_no_archive(self):
        changed = deepcopy(self.source)
        changed['trials'][0]['status'] = 'failed'
        with patch.object(seal, 'read_source', side_effect=[self.source, changed]), \
                patch.object(seal, 'readiness', return_value={'status': 'ready'}), \
                patch.object(seal, 'make_payload', return_value={'summary.md': b'# Frozen results\n'}):
            with self.assertRaisesRegex(ValueError, 'changed during sealing'):
                seal.publish(self.data, self.destination, self.markdown, issue=True)
        self.assertFalse(self.destination.exists())
        self.assertFalse(self.markdown.exists())

    def test_missing_document_can_be_recovered_from_the_verified_archive(self):
        self.publish_fixture(self.source)
        original = self.markdown.read_bytes()
        self.markdown.unlink()
        self.assertFalse(self.publish_fixture(self.source, issue=False)['markdown_exists'])
        self.assertFalse(self.markdown.exists())
        self.assertTrue(self.publish_fixture(self.source)['markdown_exists'])
        self.assertEqual(self.markdown.read_bytes(), original)

    def test_existing_user_document_is_never_replaced(self):
        self.markdown.parent.mkdir(parents=True)
        self.markdown.write_bytes(b'user edits\n')
        with self.assertRaises((ValueError, FileExistsError)):
            self.publish_fixture(self.source)
        self.assertEqual(self.markdown.read_bytes(), b'user edits\n')
