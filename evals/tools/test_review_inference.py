from decimal import Decimal
import hashlib
import json
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest

from review_inference import trace_review, reviewed_outcome


class RequestReviewTests(unittest.TestCase):
    def setUp(self):
        self.tmp=TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.trace=Path(self.tmp.name)
        self.model='frozen/model'
        self.prices={self.model:{'tariffUsdPerMillion':{'input':Decimal(1),'output':Decimal(2),'cacheRead':Decimal(1)}}}

    def request(self,i,path,effort='high',model=None,terminal='end_turn',method='POST'):
        name=f'turn-{i:04d}'
        if path=='/v1/messages/count_tokens':
            req={'model':self.model}
            result={'text_chars':0,'thinking_chars':0,'tool_calls':[],'usage_status':'missing'}
        else:
            req={'model':self.model,'output_config':{'effort':effort}}
            result=dict(model=model or self.model,stop_reason=terminal,usage_status='complete',logical_tokens_observed=7,
                        reported_usage=dict(input_tokens=5,output_tokens=2,cache_read_input_tokens=0,
                                            cache_creation_input_tokens=0))
        meta=dict(turn=i,trial_id=self.trace.name,method=method,path=path,status_code=200,
                  response_summary=result,response_bytes=22)
        (self.trace/(name+'.req.json')).write_text(json.dumps(req))
        (self.trace/(name+'.meta.json')).write_text(json.dumps(meta))

    def review(self):
        return trace_review(self.trace,self.model,'high',self.prices)

    def test_counting_with_a_real_inference_preserves_both_accounting_denominators(self):
        self.request(1,'/v1/messages')
        self.request(2,'/v1/messages/count_tokens')
        r=self.review()
        self.assertTrue(r['profile_verified'])
        self.assertEqual(r['all_http']['requests'],2)
        self.assertIsNone(r['all_http']['complete_tariff_usd'])
        self.assertEqual(r['generation']['complete_logical_tokens'],7)
        self.assertEqual(r['generation']['complete_tariff_usd'],'0.000009')
        self.assertIsNone(r['count_tokens']['observed_tariff_lower_bound_usd'])
        self.assertIsNone(r['count_tokens']['observed_logical_tokens_lower_bound'])

    def test_wrong_effort_returned_model_and_ambiguous_endpoints_are_not_accepted(self):
        for path,effort,model,terminal,method in (
            ('/v1/messages','low',None,'end_turn','POST'),
            ('/v1/messages','high','unexpected/alias','end_turn','POST'),
            ('/v1/messages','high',None,'failed','POST'),
            ('/v1/messages/count_tokens/','high',None,'end_turn','POST'),
            ('/v1/messages/count_tokens','high',None,'end_turn','GET')):
            with self.subTest(path=path,effort=effort,model=model,terminal=terminal,method=method):
                self.request(1,'/v1/messages')
                self.request(2,path,effort,model,terminal,method)
                self.assertFalse(self.review()['profile_verified'])

    def test_zero_generation_or_missing_request_number_stays_unverified(self):
        self.request(1,'/v1/messages/count_tokens')
        self.assertIn('no_generation_request',self.review()['review_issues'])
        self.request(3,'/v1/messages')
        self.assertIn('turn_sequence_gap',self.review()['review_issues'])
        self.assertIsNone(self.review()['generation']['complete_tariff_usd'])

    def test_downstream_disconnect_requires_proven_upstream_completion(self):
        self.request(1,'/v1/messages')
        path=self.trace/'turn-0001.meta.json'
        obj=json.loads(path.read_text())
        obj['error']='BrokenPipeError: downstream socket'
        path.write_text(json.dumps(obj))
        self.assertTrue(self.review()['profile_verified'])
        self.assertTrue(self.review()['requests'][0]['downstream_disconnect_after_provider_terminal'])
        obj['response_summary']['usage_status']='partial'
        path.write_text(json.dumps(obj))
        self.assertFalse(self.review()['profile_verified'])

    def test_sensitivity_outcome_requires_primary_reason_and_hashed_grade(self):
        path=self.trace/'grade.json'
        data=json.dumps({'passed':True,'checks':[{'passed':True}]}).encode()
        path.write_bytes(data)
        row=dict(track='engineering',status='unverified',reason='missing or mismatched wire model/effort',
                 artifacts={'grade':{'path':str(path),'sha256':hashlib.sha256(data).hexdigest()}})
        receipt=dict(wire_requests_match=False,status='completed',reward=1)
        review=dict(profile_verified=True,count_tokens={'requests':1},count_only_profile_mismatches=1)
        self.assertEqual(reviewed_outcome(row,receipt,review),'passed')
        self.assertEqual(row['status'],'unverified')
        self.assertIsNone(reviewed_outcome(row,receipt,{**review,'count_only_profile_mismatches':0}))
        self.assertIsNone(reviewed_outcome({**row,'reason':'unknown error'},receipt,review))
        path.write_bytes(b'{}')
        self.assertIsNone(reviewed_outcome(row,receipt,review))


if __name__=='__main__':
    unittest.main()
