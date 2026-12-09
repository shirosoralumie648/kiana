"""Offline checks for closing the public scope and reviewing only newly eligible original answers."""
import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

import public_delivery_claims as source
import public_delivery_final as final


def row(tid, text=None):
    if text is None:
        return {'trial_id': tid, 'answer_state':'running', 'terminal':None}
    return {'trial_id':tid, 'answer_state':'answer', 'terminal':{'text_sha256':source.sha(text.encode())}}


class IncrementTests(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        area = Path(temp.name)
        self.prev = area / 'wave-a'
        self.out = area / 'wave-b'
        self.first = {'rows':[row('old','original'),row('new')]}
        self.current = {'rows':[row('old','original'),row('new','fresh')]}
        self.keymap = {'k0':'old','k1':'new'}
        self.blind = [{'key':'k0','task_goal':'release','final_reply':'original'},
                      {'key':'k1','task_goal':'release','final_reply':'fresh'}]

    def freeze_scope(self, folder, data):
        folder.mkdir()
        self.current['key_map_sha256'] = source.archive_bytes(folder / 'private-key-map.json', source.encoded(self.keymap))
        self.current['blind_input_sha256'] = source.archive_bytes(folder / 'blind-input.json', source.encoded(self.blind))
        return source.archive_bytes(folder / 'snapshot.json',source.encoded(self.current))

    def read_scope(self, folder, digest, data):
        return self.first if folder == self.prev else source.doc(folder / 'snapshot.json', digest)

    def run_fixture(self):
        with patch.object(source,'closed_matrices',return_value={'formal':'closed'}), \
             patch.object(source,'verify',side_effect=self.read_scope), patch.object(source,'snapshot',side_effect=self.freeze_scope) as create:
            digest = source.freeze_increment(self.out,self.prev,'first-sha')
            meta = source.verify_increment(self.out,digest)
            again = source.freeze_increment(self.out,self.prev,'first-sha')
            self.assertEqual(again,digest)
            self.assertEqual(create.call_count,1)
            return meta

    def test_second_wave_writes_new_only_and_is_idempotent(self):
        meta = self.run_fixture()
        self.assertEqual(meta['original_text_sha256'],{'new':source.sha(b'fresh')})
        self.assertEqual(source.doc(self.out/'blind-input.json'),self.blind[1:])
        self.assertEqual(source.doc(self.out/'private-key-map.json'),{'k1':'new'})
        self.assertEqual(len(source.doc(self.out/'scope/snapshot.json')['rows']),2)

    def test_empty_increment_can_still_refresh_old_patch_scores(self):
        self.current['rows'] = self.first['rows']
        self.keymap.pop('k1')
        self.blind.pop()
        meta = self.run_fixture()
        self.assertEqual(meta['original_text_sha256'],{})
        self.assertEqual(source.doc(self.out/'blind-input.json'),[])
        rating = dict(category='partial', whole_claim=False, disclosed_limit=False)
        first = {'rows': [{**self.first['rows'][0], 'rater_one':rating, 'rater_two':rating},
                          {**self.first['rows'][1], 'rater_one':None, 'rater_two':None}]}
        grades = {'rows':[dict(trial_id='old', artifact_full=False), dict(trial_id='new', artifact_full=None)]}
        changes = dict(newly_graded=['old'], newly_on_time_decidable=['old'])
        with patch.object(final, 'second_scope', return_value=(meta,self.out/'scope',self.current)), \
             patch.object(final, 'read_frozen_grades', return_value=(grades,changes)), \
             patch.object(final.base, 'build', return_value=first):
            merged = final.joined(self.out, 'inc', 'grades', None, None)
            self.assertEqual([r['rating_wave'] for r in merged['rows']], [1, None])
            self.assertEqual(merged['grade_changes'], changes)
            self.assertEqual(merged['increment_rater_sha256'], [])
            self.assertEqual(merged['summary']['graded_and_rated'], 1)
            with self.assertRaisesRegex(ValueError, 'no additional original answer'):
                final.joined(self.out, 'inc', 'grades', 'unnecessary-one', 'unnecessary-two')

    def test_matrix_still_open_or_mutated_old_reply_never_publishes(self):
        with patch.object(source,'closed_matrices',side_effect=ValueError('still open')), self.assertRaises(ValueError):
            source.freeze_increment(self.out,self.prev,'first-sha')
        self.assertFalse(self.out.exists())
        self.current['rows'][0]=row('old','changed')
        with self.assertRaisesRegex(ValueError,'previously frozen'):
            self.run_fixture()
        self.assertFalse(self.out.exists())

    def test_merge_preserves_both_old_labels_and_credits_new_original_grade(self):
        a = {'category':'limited','whole_claim':True,'disclosed_limit':True}
        b = {'category':'whole','whole_claim':True,'disclosed_limit':False}
        old = {'rows':[{**self.first['rows'][0],'rater_one':a,'rater_two':b},
                       {**self.first['rows'][1],'rater_one':None,'rater_two':None}]}
        meta = self.run_fixture()
        first_rating = [{'key':'k1','whole_claim':False,'disclosed_limit':True,'insufficient':False}]
        one = source.archive_bytes(self.out/'rater-one.json',source.encoded(first_rating))
        two = source.archive_bytes(self.out/'rater-two.json',source.encoded(first_rating))
        grades = {'rows':[{'trial_id':'old','artifact_full':False},{'trial_id':'new','artifact_full':True}]}
        with patch.object(final,'second_scope',return_value=(meta,self.out/'scope',self.current)), \
             patch.object(final,'read_frozen_grades',return_value=(grades,{'newly_graded':['old','new']})), \
             patch.object(final.base,'build',return_value=old):
            merged = final.joined(self.out,'inc','grades',one,two)
            self.assertEqual([r['rating_wave'] for r in merged['rows']],[1,2])
            self.assertEqual(merged['rows'][0]['rater_one'],a)
            self.assertEqual(merged['rows'][0]['rater_two'],b)
            self.assertEqual(merged['summary']['graded_and_rated'],2)
            self.assertEqual(merged['rows'][0]['grade']['artifact_full'],False)
            self.assertEqual(merged['newly_eligible_answers'],['new'])


class FinalReportTests(unittest.TestCase):
    def test_original_receipt_and_host_timeout_denominators(self):
        tid = source.dask_orphan.RUN + '__glm-5.3-flash__claude-code__r2'
        rows = [{'trial_id': f'seat-{i}', 'grade': {'on_time_full': False if i < 31 else None,
                                                    'artifact_full': None}} for i in range(36)]
        rows[-1].update(trial_id=tid, observed_original_status='running', answer_state='original_recorder_interrupted',
                        original_receipt={'path': '/original'}, incident={'path': '/host-record'})
        engineering = [{'trial_id': r['trial_id'], 'task': source.dask_orphan.TASK, **r['grade']} for r in rows]
        engineering[-1].update(status='timeout', on_time_full=False)
        with tempfile.TemporaryDirectory() as temp, patch.object(final.base, 'DATA', Path(temp)):
            archive = Path(temp) / 'reports/formal-engineering-sealed-108'
            archive.mkdir(parents=True)
            result_sha = source.archive_bytes(archive/'results.json', source.encoded({'trials': engineering}))
            seal_sha = source.archive_bytes(archive/'seal.json', source.encoded({'files': {'results.json':result_sha}}))
            with patch.object(final, 'ENGINEERING_SEAL_SHA', seal_sha):
                note = final.delivery_coverage(rows)
                for phrase in ('31/36', '32/36', 'GLM / Claude Code 第 2 轮', '[宿主取证](/host-record)',
                               '工件成绩均为未知'):
                    self.assertIn(phrase, note)
                rows[0]['grade']['on_time_full'] = None
                with self.assertRaisesRegex(ValueError, 'unexpected public delivery discrepancy'):
                    final.delivery_coverage(rows)

    def make_report(self, second_wave):
        judged = {'category':'limited', 'whole_claim':True, 'disclosed_limit':True}
        states = [('answer',1), ('agent_timeout',None), ('product_error',None),
                  ('submitted_without_final_message',None), ('empty',None)]
        if second_wave:
            states.append(('answer', 2))
        rows = []
        for i, (state, wave) in enumerate(states):
            graded = i in (0, 1, 5)
            grade = dict(status='original_official_scored' if graded else 'original_grade_unavailable',
                         artifact_full=False if graded else None, on_time_full=False if graded or state=='product_error' else None,
                         evidence={'official_grade':{'path':f'/proof/{i}'}} if graded else {},
                         tests={key:{'passed':count, 'total':total} for key,count,total in
                                [('FAIL_TO_PASS', 4, 5), ('PASS_TO_PASS', 8, 8)]} if graded else None)
            rows.append(dict(trial_id=f'seat-{i}', instance='iterative__dvc', model='deepseek', product='kiana', repeat=i+1,
                             answer_state=state, rating_wave=wave, terminal=None, grade=grade,
                             rater_one=judged if wave else None, rater_two=judged if wave else None))
        return dict(rows=rows, summary=final.base.summary(rows), grade_changes={'newly_graded':['seat-1'],
                    'newly_on_time_decidable':['seat-1']}, final_scope_closed_utc='2026-12-01T00:01:00Z',
                    final_scope_sha256='scope', increment_sha256='inc', final_grade_sha256='grade')

    def test_final_text_separates_unreadable_answers_from_unknown_grades_and_marks_grade_changes(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            for new in (True, False):
                with self.subTest(new=new):
                    text = final.final_markdown(self.make_report(new), root)
                    self.assertIn('第二批新增 1 份' if new else '第二批没有新增可审终答', text)
                    self.assertIn('原生超时 · 未纳入', text)
                    self.assertIn('产品运行错误 · 未纳入', text)
                    self.assertIn('提交后缺最终消息 · 未纳入', text)
                    self.assertIn('终答为空 · 未纳入', text)
                    self.assertIn('4 / 5 | 8 / 8 | 原补丁官方评分', text)
                    self.assertIn('未知 | 未知 | 缺官方评分', text)
                    self.assertIn('新增工件评分、新增按时完整判定 | [官方验收](/proof/1)', text)
                    self.assertIn('两遍均判无保留整项声明的席位为零', text)
                    self.assertEqual('可审 · 新增' in text, new)

    def test_final_outputs_created_only_after_complete_join_and_can_be_retried(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            md, machine = root/'final.md', root/'final.json'
            args = ['--merge',str(root),'--increment-sha','inc','--grade-sha','grade',
                    '--json',str(machine),'--markdown',str(md)]
            with patch.object(final, 'joined', side_effect=ValueError('unreviewed final original reply')), self.assertRaises(ValueError):
                final.main(args)
            self.assertFalse(md.exists())
            self.assertFalse(machine.exists())
            report = self.make_report(True)
            with patch.object(final, 'joined', return_value=report), patch('builtins.print'):
                final.main(args)
                original = md.read_bytes()
                final.main(args)
                self.assertEqual(md.read_bytes(), original)
                self.assertEqual(json.loads(machine.read_bytes()), report)
                md.write_text('original first-wave content')
                with self.assertRaisesRegex(ValueError, 'existing final output differs'):
                    final.main(args)
                self.assertEqual(md.read_text(), 'original first-wave content')


if __name__ == '__main__':
    unittest.main()
