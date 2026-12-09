import hashlib
import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

import formal_usage as usage


class FormalUsageTests(unittest.TestCase):
    def _captured(self,root,number,endpoint,raw,*,method='POST',status='complete'):
        turn=f'turn-{number:04d}'
        summary=dict(model='model',usage_status=status,reported_usage=raw)
        (root/(turn+'.meta.json')).write_text(json.dumps(dict(trial_id=root.name,turn=number,
            method=method,path=endpoint,status_code=200,response_summary=summary)))
        (root/(turn+'.req.json')).write_text(json.dumps({'model':'model'}))

    def test_disjoint_provider_units_reasoning_and_input_weighted_hit_rate(self):
        with tempfile.TemporaryDirectory() as temp:
            root=Path(temp)
            self._captured(root,1,'/v1/messages?beta=true',dict(input_tokens=80,cache_read_input_tokens=15,
                cache_creation_input_tokens=5,output_tokens=40,output_tokens_details={'thinking_tokens':30}))
            self._captured(root,2,'/v1/responses',dict(input_tokens=200,output_tokens=60,total_tokens=260,
                input_tokens_details={'cached_tokens':150,'cache_write_tokens':20},output_tokens_details={'reasoning_tokens':20}))
            self._captured(root,3,'/v1/chat/completions',dict(prompt_tokens=50,completion_tokens=5,total_tokens=55,
                prompt_cache_hit_tokens=15,prompt_tokens_details={'cache_write_tokens':0},completion_tokens_details={'reasoning_tokens':0}))
            self._captured(root,4,'/v1/messages/count_tokens',{'input_tokens':999999})
            self._captured(root,5,'/invalid/v1/responses',{'input_tokens':999999})
            self._captured(root,6,'/v1/messages',{'input_tokens':999999},method='GET')
            data=usage.analyze_trace(root,{})
            b=data['token_breakdown']
            self.assertEqual((b['generation_requests'],b['count_tokens_requests'],b['unknown_endpoint_requests']),(3,1,2))
            self.assertEqual(b['generation_requests_by_protocol'],{'messages':1,'responses':1,'chat':1})
            amounts={k:v['tokens'] for k,v in b['components'].items()}
            self.assertEqual(amounts,{'uncached_input':145,'cache_read_input':180,'cache_write_input':25,
                'unclassified_input':None,'total_input':350,'output':105,'reasoning_included_in_output':50})
            self.assertEqual(sum(amounts[k] for k in ('uncached_input','cache_read_input','cache_write_input','output')),455)
            self.assertEqual(b['cache_hit_rate'],180/350)
            self.assertEqual(b['components']['reasoning_included_in_output']['observed_requests'],3)
            self.assertEqual(b['peak_input'],{'tokens':200,'turn':'turn-0002'})
            group=usage.aggregate([{'status':'timeout','trial_id':'trial-a','trace':str(root),**data},{'status':'unverified'}],3)
            merged=group['token_breakdown']
            self.assertEqual(merged['peak_input']['trial_id'],'trial-a')
            self.assertEqual(merged['peak_input']['tokens'],200)
            self.assertEqual(merged['components'],b['components'])
            self.assertEqual(merged['cache_hit_rate'],180/350)

    def test_absent_breakdown_only_inclusive_input_peak_partial_and_inconsistent_detail(self):
        with tempfile.TemporaryDirectory() as temp:
            root=Path(temp)
            self._captured(root,1,'/v1/responses',dict(input_tokens=90,output_tokens=20,total_tokens=110,
                input_tokens_details={'cached_tokens':50}))
            self._captured(root,2,'/v1/messages',dict(input_tokens=0,output_tokens=20),status='partial')
            self._captured(root,3,'/v1/messages',dict(input_tokens=3,cache_read_input_tokens=2,cache_creation_input_tokens=0,
                output_tokens=0,output_tokens_details={'thinking_tokens':5}))
            self._captured(root,4,'/v1/chat/completions',dict(prompt_tokens=40,completion_tokens=10,total_tokens=1))
            self._captured(root,5,'/v1/messages',dict(input_tokens=555,cache_read_input_tokens=0,
                cache_creation_input_tokens=1,output_tokens=5,total_tokens=2))
            b=usage.analyze_trace(root,{})['token_breakdown']
            c=b['components']
            self.assertEqual((c['total_input']['tokens'],c['total_input']['observed_requests']),(95,2))
            self.assertEqual((c['uncached_input']['tokens'],c['uncached_input']['observed_requests'],
                              c['uncached_input']['final_usage_requests']),(3,2,1))
            self.assertEqual((c['unclassified_input']['tokens'],c['unclassified_input']['observed_requests']),(40,1))
            self.assertEqual((c['cache_write_input']['tokens'],c['cache_write_input']['observed_requests']),(0,1))
            self.assertIsNone(c['reasoning_included_in_output']['tokens'])
            self.assertEqual((b['peak_input']['tokens'],b['cache_rate_requests'],b['cache_hit_rate']),(90,2,52/95))
            self.assertEqual(b['counter_issues']['reasoning_exceeds_output'],1)
            self.assertEqual(b['counter_issues']['inconsistent_total_tokens'],2)

    def test_zero_input_rate_undefined_and_missing_provider_evidence_never_zero_filled(self):
        with tempfile.TemporaryDirectory() as temp:
            root=Path(temp)
            self._captured(root,1,'/v1/responses',dict(input_tokens=0,output_tokens=0,total_tokens=0,
                input_tokens_details={'cached_tokens':0,'cache_write_tokens':0}))
            self._captured(root,2,'/v1/responses',{},status='missing')
            b=usage.analyze_trace(root,{})['token_breakdown']
            self.assertEqual((b['generation_requests'],b['cache_rate_requests'],b['cache_hit_rate']),(2,1,None))
            self.assertEqual(b['peak_input'],{'tokens':0,'turn':'turn-0001'})
            self.assertEqual(b['components']['output']['observed_requests'],1)
            self.assertIsNone(b['components']['reasoning_included_in_output']['tokens'])

    def test_rendered_lower_bound_never_rounds_above_exact_cost(self):
        total=usage.aggregate([dict(status='passed',tariff_lower_bound_usd='1.2345999',complete_tariff_usd='1.2345999')],1)
        g=dict(track='swe',product='kiana',model='m',**total)
        rendered=usage.markdown({'snapshot_utc':'test','total':total,'groups':[g]})
        self.assertIn('累计估价下界为 1.2345 美元',rendered)
        self.assertIn('1.2345 / 1.2346',rendered)

    def test_empty_capture_stays_unknown_and_zero_usage_requires_provider_evidence(self):
        with tempfile.TemporaryDirectory() as tmp:
            d=Path(tmp)
            blank=usage.analyze_trace(d,{})
            self.assertEqual(blank['requests'],0)
            self.assertIsNone(blank['logical_tokens_lower_bound'])
            self.assertIsNone(blank['complete_tariff_usd'])
            self.assertIsNone(blank['tariff_lower_bound_usd'])
            g=usage.aggregate([{'status':'timeout',**blank}],4)
            self.assertEqual(g['trials_with_trace'],0)
            self.assertEqual(g['trials_with_complete_usage'],0)
            self.assertEqual(g['missing_actor_time'],1)
        complete=usage.aggregate([dict(status='passed',logical_tokens_complete=0,logical_tokens_lower_bound=0,
                                       complete_tariff_usd='0',tariff_lower_bound_usd='0',requests=1,usage_requests_complete=1),
                                  dict(status='timeout',complete_tariff_usd='0.25',tariff_lower_bound_usd='0.25',
                                       logical_tokens_complete=9,logical_tokens_lower_bound=9,requests=1,usage_requests_complete=1)],5)
        self.assertEqual(complete['requests_with_complete_usage'],2)
        self.assertEqual(complete['logical_tokens_complete'],9)
        self.assertEqual(complete['complete_tariff_per_success_usd'],'0.25')
        self.assertIsNone(complete['actual_billed_per_success_usd'])

    def test_cost_per_success_includes_failed_attempts_and_unknown_cost_is_null(self):
        rows=[dict(status='passed',tariff_lower_bound_usd='2',complete_tariff_usd='2',native_actor_seconds=2),
              dict(status='timeout',tariff_lower_bound_usd='0.5',runner_actor_envelope_seconds=999)]
        out=usage.aggregate(rows,3)
        self.assertEqual(out['tariff_lower_bound_per_success_usd'],'2.5')
        self.assertIsNone(out['complete_tariff_per_success_usd'])
        self.assertIsNone(out['actual_billed_usd'])
        self.assertIsNone(out['logical_tokens_lower_bound'])
        self.assertEqual((out['actor_seconds_p90'],out['missing_actor_time']),(2,1))

    def test_switch_ignores_verifier_and_does_not_pretend_partial_timing_is_complete(self):
        record=dict(status='checkpoint_failed',turns=[{'elapsed_seconds':1.2},{'elapsed_seconds':3.4}],
                    started_at=1,finished_at=5000)
        row={'track':'switch'}
        timing = usage.actor_timing(row,record,Path('.'))
        self.assertAlmostEqual(timing['native_actor_seconds'],4.6)
        self.assertEqual(timing['run_with_evaluation_seconds'], 4999)
        self.assertNotIn('independent_evaluation_envelope_seconds', timing)
        record['status']='agent_timeout'
        self.assertNotIn('native_actor_seconds',usage.actor_timing(row,record,Path('.')))
        for end in (-1, 0, float('nan'), None):
            record['finished_at'] = end
            self.assertNotIn('run_with_evaluation_seconds', usage.actor_timing(row, record, Path('.')))

    def test_heldout_grade_clock_requires_ordered_timers_and_the_exact_score(self):
        with tempfile.TemporaryDirectory() as tmp:
            folder = Path(tmp)
            grade = folder/'external_grade.json'
            grade.write_bytes(b'{"passed": false}')
            ref = dict(path=str(grade), sha256=hashlib.sha256(grade.read_bytes()).hexdigest())
            row = dict(track='engineering', task='click', artifacts={'grade': ref})
            receipt = dict(status='completed', actor_seconds=10, elapsed_seconds=13, evidence=str(grade))
            timing = usage.actor_timing(row, receipt, folder)
            self.assertEqual(timing['runner_actor_envelope_seconds'], 10)
            self.assertEqual(timing['run_with_evaluation_seconds'], 13)
            self.assertEqual(timing['independent_evaluation_envelope_seconds'], 3)
            unordered = usage.actor_timing(row, {**receipt, 'elapsed_seconds': 9}, folder)
            self.assertFalse(any(field in unordered for field in usage.TIMING_FIELDS))
            grade.write_bytes(b'{}')
            missing = usage.actor_timing(row, receipt, folder)
            self.assertEqual(missing['runner_actor_envelope_seconds'], 10)
            self.assertNotIn('run_with_evaluation_seconds', missing)
            self.assertNotIn('independent_evaluation_envelope_seconds', missing)

    def test_public_and_swe_durations_require_their_own_clock_and_submission(self):
        with tempfile.TemporaryDirectory() as tmp:
            folder = Path(tmp)
            receipt = dict(status='agent_timeout', actor_seconds=900, agent_seconds=27, elapsed_seconds=40)
            timing = usage.actor_timing(dict(track='engineering',task=usage.formal_report.DVC), receipt, folder)
            self.assertEqual(timing, dict(runner_actor_envelope_seconds=27, runner_actor_envelope_field='agent_seconds'))
            row = dict(track='swe', task='issue', product='codex', model='m', local_trial_id='x')
            r = dict(trial_id='x', wiretap_tag='codex__x', patch_sha256='p', actor_status='completed')
            submitted = dict(tag='codex__x', status='completed', model='m', product='codex', patch_sha256='p',
                             actor_seconds=17, turn={'elapsed_seconds':12})
            marker = folder/'submitted.json'
            marker.write_text(json.dumps(submitted))
            timing = usage.actor_timing(row, r, folder)
            self.assertEqual(timing['runner_actor_envelope_seconds'], 17)
            self.assertEqual(timing['native_actor_seconds'], 12)
            self.assertNotIn('run_with_evaluation_seconds', timing)
            self.assertEqual(usage.actor_timing(row, {**r, 'patch_sha256':'wrong'}, folder), {})
            self.assertEqual(usage.actor_timing({**row, 'local_trial_id':'other'}, r, folder), {})
            marker.write_text('{')
            self.assertEqual(usage.actor_timing(row, r, folder), {})

    def test_timing_groups_keep_schedule_failures_missing_and_success_denominators(self):
        base = dict(track='switch',condition='switch',model='m',product='kiana')
        rows = [{**base, 'status':s} for s in ('passed','passed','failed','running')]
        serial = {**base, 'condition':'serial', 'status':'passed'}
        timings = [{**rows[0], 'run_with_evaluation_seconds':10}, rows[1],
                   {**rows[2], 'run_with_evaluation_seconds':2}, {**serial, 'run_with_evaluation_seconds':100}]
        groups = {g['scope']:g for g in usage.timing_groups([*rows, serial], timings)}
        g = groups['switch']
        self.assertEqual((g['planned'], g['terminal'], g['on_time_passed']['count']), (4, 3, 2))
        self.assertEqual(g['all_terminal']['run_with_evaluation_seconds'], dict(observed=2, median=6))
        self.assertEqual(g['on_time_passed']['run_with_evaluation_seconds'], dict(observed=1, median=10))
        self.assertEqual(groups['serial']['all_terminal']['run_with_evaluation_seconds'], dict(observed=1, median=100))
        self.assertEqual(g['all_terminal']['native_actor_seconds'], dict(observed=0, median=None))
        rendered = usage.markdown(dict(snapshot_utc='test', total=usage.aggregate(timings,5),
                                       groups=[], timing_groups=list(groups.values())))
        self.assertIn('| Work 交错 | m | kiana | 3 / 4 | 2 | — (0) / — (0) | 不适用 | 6.00 (2) / 10.00 (1) | 不适用 |', rendered)

    def test_cache_refresh_and_gapped_sequence_keep_observed_usage(self):
        with tempfile.TemporaryDirectory() as tmp:
            root=Path(tmp)
            tag='trial-a'
            directory=root/tag
            directory.mkdir()
            receipt=dict(wiretap_tag=tag,status='submitted',actor_seconds=22,turn={'elapsed_seconds':4})
            p=root/'receipt.json'
            p.write_text(json.dumps(receipt))
            row=dict(track='engineering',model='m',status='failed',product='codex',trial_id='a',
                     artifacts={'receipt':{'path':str(p),'sha256':hashlib.sha256(p.read_bytes()).hexdigest()}})
            request=dict(turn='turn-0002',provider_usage_status='complete',priced_components_usd={'input':'0.2'},
                         complete_provider_usage_tariff_usd='0.2',request_model='m',tokens={'input':10})
            pricing=dict(requests=[request],request_count=1,issue_counts={},complete_provider_usage_priced_requests=1,
                         observed_tariff_lower_bound_usd='0.2',complete_provider_usage_tariff_usd='0.2')
            summary=directory/'turn-0002.resp.summary.json'
            summary.write_text(json.dumps(dict(logical_tokens_observed=10,reported_usage={'input_tokens':10})))
            with patch.object(usage.cost,'analyze_trial',return_value=pricing) as analyze:
                cache={}
                for _ in range(2):
                    result=usage.measured(row,root,{},'version',cache,set())
                    self.assertEqual(result['logical_tokens_lower_bound'],10)
                    self.assertIsNone(result['logical_tokens_complete'])
                    self.assertEqual(result['tariff_lower_bound_usd'],'0.2')
                    self.assertIsNone(result['complete_tariff_usd'])
                    self.assertEqual(result['missing_request_sequence_numbers'],1)
                self.assertEqual(analyze.call_count,1)
                # A worker with old code may write legacy data after the on-disk source changes.
                cache[str(directory)]['value'].pop('token_breakdown')
                result=usage.measured(row,root,{},'version',cache,set())
                self.assertIn('token_breakdown',result)
                self.assertEqual(analyze.call_count,2)
                summary.write_text('{}')
                result=usage.measured(row,root,{},'version',cache,set())
                self.assertIsNone(result['logical_tokens_lower_bound'])
                self.assertEqual(analyze.call_count,3)
            p.write_text('{}')
            result=usage.measured(row,root,{},'version',{},set())
            self.assertIn('changed',result['evidence_issue'])
            self.assertNotIn('tariff_lower_bound_usd',result)


if __name__=='__main__':
    unittest.main()
