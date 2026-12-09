import json
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch

import seal_formal as seal
from test_compare_formal import cohort


class SealTests(unittest.TestCase):
    def setUp(self):
        tmp = TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.dest = self.root/'sealed'
        self.source = cohort()
        self.source.update(plans={}, read_finished_utc='2026-01-01T00:00:00+00:00')
        receipt = self.root/'receipt.json'
        receipt.write_text('{"status":"completed"}')
        ref = dict(path=str(receipt), sha256=seal.primary_gate.sha(receipt))
        self.paths = {}
        reports = {}
        for idx, cell in enumerate(self.source['trials']):
            cell.update(trial_id=str(idx), status='passed', artifacts={'receipt':ref})
            if cell['task'] not in ('engineering-0','engineering-1'):
                continue
            task = (seal.formal_report.DVC, seal.formal_report.DASK)[int(cell['task'][-1])]
            folder = self.root/task
            folder.mkdir(exist_ok=True)
            cell.update(task=task, run=str(folder))
            scored = {k:cell[k] for k in ('trial_id','product','model','repeat')}
            scored.update(status='submitted', resolved=True, on_time_pass=True)
            grade = folder/(str(idx)+'.json')
            grade.write_bytes(seal.encode(scored))
            cell['artifacts']['scored'] = dict(path=str(grade), sha256=seal.primary_gate.sha(grade))
            reports.setdefault(task, []).append(scored)
        for task, rows in reports.items():
            path = self.root/task/'report.json'
            self.paths[task] = path
            path.write_bytes(seal.encode(dict(planned=18, scored=18, on_time_passes=18, rows=rows)))

    def publish(self):
        return seal.publish(self.dest, lambda:self.source, issue=True)

    def test_pending_does_not_create_seal_or_parent_dirs(self):
        self.source['trials'][0].update(status='control_invalid', artifacts={})
        self.dest = self.root/'absent'/'closed'
        self.assertEqual(self.publish()['unresolved'], 1)
        self.assertFalse(self.dest.parent.exists())

    def test_native_timeouts_do_not_publish_before_public_grading_finishes(self):
        task = seal.formal_report.DVC
        self.paths[task].unlink()
        cell = next(c for c in self.source['trials'] if c['task'] == task)
        cell['status'] = 'timeout'
        self.assertEqual(self.publish()['awaiting_final_public_matrix'], [task])
        self.assertFalse(self.dest.exists())

    def test_exposes_verified_copy_once_and_detects_later_grader_drift(self):
        result = self.publish()
        self.assertEqual(result['dispositions'], {'passed':900})
        self.assertEqual(result, self.publish())
        path = self.paths[seal.formal_report.DASK]
        path.write_bytes(path.read_bytes() + b'\n')
        with self.assertRaisesRegex(ValueError, 'original public matrix changed'):
            self.publish()

    def test_rereads_sources_before_exposing_seal(self):
        def reads():
            yield self.source
            self.source['trials'][0]['status'] = 'failed'
            yield self.source
        with self.assertRaisesRegex(ValueError, 'identity changed'):
            seal.publish(self.dest, iter(reads()).__next__, issue=True)
        self.assertFalse(self.dest.exists())
        self.assertFalse(list(self.root.glob('.seal-900-*')))

    def test_rejects_different_final_rows_even_with_correct_aggregate(self):
        path = self.paths[seal.formal_report.DVC]
        report = json.loads(path.read_bytes())
        report['rows'][0]['status'] = 'unexpected'
        path.write_bytes(seal.encode(report))
        with self.assertRaisesRegex(ValueError, 'verdict changed'):
            self.publish()
        self.assertFalse(self.dest.exists())

    def test_recognized_grader_outage_waits_for_same_patch_review(self):
        cell = next(c for c in self.source['trials'] if c['task'] == seal.formal_report.DVC)
        root = Path(cell['run'])
        grade = root/('grade-'+cell['trial_id'])
        grade.mkdir()
        (grade/'upstream.log').write_text('500 Server Error: Internal Server Error while fetching /images/create?tag=latest')
        self.assertFalse(seal.reviewed_public_cell(cell, root/'report.json'))

    def test_reproduced_conflict_keeps_ontime_submission_score_unknown(self):
        cell = next(c for c in self.source['trials'] if c['task'] == seal.formal_report.DVC)
        root = Path(cell['run'])
        job = {k:cell[k] for k in ('trial_id','product','model','repeat')}
        (root/'plan.json').write_bytes(seal.encode(dict(jobs=[job])))
        (root/'grading-reviews'/cell['trial_id']).mkdir(parents=True)
        actor = root/'original-actor.json'
        actor.write_text('{"status":"submitted"}')
        cell['artifacts']['receipt'] = dict(path=str(actor), sha256=seal.primary_gate.sha(actor))
        cell.update(status='unverified', grade_disposition='same_patch_conflict_reproduced')
        review = dict(disposition=cell['grade_disposition'], refs={}, scored=None)
        with patch('evo_grade_review.read_review', return_value=review):
            self.assertTrue(seal.reviewed_public_cell(cell, root/'report.json'))
            cell['status'] = 'failed'
            with self.assertRaisesRegex(ValueError, 'delivery status'):
                seal.reviewed_public_cell(cell, root/'report.json')
