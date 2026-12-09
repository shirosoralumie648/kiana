"""Campaign provenance, physical request identities, legacy caches and optional coverage. No remote I/O."""
import json
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch

import campaign_usage as c


class CampaignTests(unittest.TestCase):
    def setUp(self):
        area=TemporaryDirectory();self.addCleanup(area.cleanup)
        self.data=Path(area.name)
        self.storage=c.capture_roots(self.data)[0]
        self.storage.mkdir(parents=True)
        self.tariff=self.data/"tariff.json"
        self.tariff.write_text(json.dumps({'m':{'tariffUsdPerMillion':{'input':1,'cacheRead':0.1,'cacheWrite':0,'output':2}}}))
        self.cache={}
        self.formal_cache={}

    def claim(self,group,tid,physical=None,**extra):
        return dict(group=group,cell_id=tid,status='passed',trace=str(self.storage/physical) if physical else None,
                    sources=[],receipt_sha256='real-receipt',model='m',product='codex',**extra)

    def capture(self,name,turns):
        root=self.storage/name;root.mkdir(exist_ok=True)
        for i in turns:
            raw={'input_tokens':3,'cache_read_input_tokens':2,'cache_creation_input_tokens':0,'output_tokens':1}
            meta={'turn':i,'trial_id':name,'path':'/v1/messages','method':'POST','status_code':200,
                  'response_summary':{'model':'m','reported_usage':raw,'usage_status':'complete','logical_tokens_observed':6}}
            p=root/f'turn-{i:04d}'
            p.with_suffix('.meta.json').write_text(json.dumps(meta))
            p.with_suffix('.req.json').write_text(json.dumps({'model':'m'}))
        return root

    def run_capture(self,claims):
        return c.collect(self.data,claims,self.tariff,self.cache,self.formal_cache)

    def active_claim(self,physical,identifier='active'):
        return {**self.claim('formal',identifier,physical),'status':'running','in_progress':True}

    def capture_during_first_read(self,name,mutate):
        analyze=c.usage.analyze_trace
        changed=False
        def read(*args,**kwargs):
            nonlocal changed
            if not changed:
                mutate()
                changed=True
            return analyze(*args,**kwargs)
        with patch.object(c.usage,'analyze_trace',side_effect=read):
            result=self.run_capture([self.active_claim(name)])
        self.assertTrue(changed)
        return result

    def test_equal_payloads_are_real_calls_only_physical_aliases_deduplicated(self):
        self.capture('h',[1,2]);self.capture('f',[1])
        docs=[self.claim('high','h','h'),self.claim('pydantic_effort','h','h',reuse_of='high'),
              self.claim('formal','f','f'),self.claim('ablation','unstarted')]
        out=self.run_capture(docs)
        self.assertEqual(out['total']['registered_claims'],4)
        self.assertEqual(out['total']['unique_attributed_traces'],2)
        self.assertEqual(out['total']['known_request_identities'],3)
        self.assertEqual(out['total']['requests'],3)
        self.assertEqual(out['total']['complete_logical_tokens_in_bound_captures'],18)
        self.assertEqual(out['groups']['high']['observed_logical_tokens_lower_bound'],12)
        self.assertEqual(out['groups']['pydantic_effort']['reused_physical_traces'],1)
        self.assertIsNone(out['groups']['pydantic_effort']['observed_logical_tokens_lower_bound'])
        self.assertIsNone(out['total']['actual_billed_usd'])

    def test_unrelated_directories_or_competing_receipt_proofs_never_add_usage(self):
        self.capture('contested',[1]);self.capture('unowned',[1,2])
        claim=self.claim('queue_effort','q','contested',reuse_of='high');claim['receipt_sha256']='different'
        out=self.run_capture([self.claim('high','q','contested'),claim])
        self.assertEqual(len(out['quarantined']),1)
        self.assertEqual(out['unbound_directories'],[str(self.storage/'unowned')])
        self.assertEqual(out['total']['requests'],0)
        self.assertIsNone(out['total']['observed_tariff_lower_bound_usd'])
        with self.assertRaisesRegex(ValueError,'outside'):
            self.run_capture([dict(self.claim('formal','outside'),trace=str(self.data/'not-evaluation'/'run'))])

    def test_expected_unconfirmed_directory_names_link_the_reason_without_becoming_usage(self):
        directory=self.capture('scheduled',[1])
        item=self.claim('formal','possible',expected_trace=str(directory),reason='no original receipt or dispatch proof')
        result=self.run_capture([item])
        self.assertEqual(result['total']['requests'],0)
        candidates=result['unbound_directory_evidence'][0]['possible_plan_claims']
        self.assertEqual(candidates[0]['cell_id'],'possible')
        self.assertEqual(candidates[0]['reason'],item['reason'])

    def test_empty_nonfinal_and_legacy_provider_evidence_do_not_make_up_complete_values(self):
        d=self.capture('partial',[1,3])
        p=d/'turn-0001.meta.json';meta=json.loads(p.read_bytes());meta['response_summary']={'usage_status':'missing'};p.write_text(json.dumps(meta))
        self.capture('empty',[])
        docs=[self.claim('formal','p','partial',in_progress=True),self.claim('pilots','e','empty')]
        out=self.run_capture(docs);t=out['total']
        self.assertEqual((t['requests'],t['requests_with_complete_usage'],t['missing_request_sequence_numbers']),(2,1,1))
        self.assertEqual(t['observed_logical_tokens_lower_bound'],6)
        self.assertIsNone(t['complete_logical_tokens_in_bound_captures'])
        self.assertIsNone(t['complete_tariff_usd_in_bound_captures'])
        self.assertEqual(t['in_progress_claims'],1)
        self.assertEqual(t['measured_traces'],1)

    def test_identical_frozen_cache_avoids_repricing_but_new_turn_or_schema_requires_measurement(self):
        d=self.capture('cache',[1]);docs=[self.claim('formal','c','cache')]
        self.run_capture(docs)
        self.formal_cache.update(self.cache);self.cache={}
        self.formal_cache[str(d)].pop('turns')
        with patch.object(c.usage,'analyze_trace',wraps=c.usage.analyze_trace) as scan:
            self.assertEqual(self.run_capture(docs)['total']['requests'],1);scan.assert_not_called()
            self.capture('cache',[2])
            self.assertEqual(self.run_capture(docs)['total']['requests'],2);self.assertEqual(scan.call_count,1)
            self.cache[str(d)]['value']['token_breakdown'].pop('schema')
            self.assertEqual(self.run_capture(docs)['total']['requests'],2);self.assertEqual(scan.call_count,2)
        (d/'turn-1.req.json').write_text('{}')
        out=self.run_capture(docs)
        self.assertIsNone(out['total']['observed_logical_tokens_lower_bound'])
        self.assertTrue(out['physical_traces'][0]['issue'])

    def test_duplicate_administrative_identity_does_not_double_charge(self):
        with self.assertRaisesRegex(ValueError,'duplicate campaign claim'):
            self.run_capture([self.claim('formal','same'),self.claim('formal','same')])

    def test_append_while_reading_preserves_verified_turns_and_next_scan_adds_the_tail(self):
        name='growing'
        self.capture(name,[1])
        def claims():
            return [self.active_claim(name)]
        self.assertEqual(self.run_capture(claims())['total']['requests'],1)
        self.capture(name,[2])
        analyze=c.usage.analyze_trace
        added=False
        def append_after_analysis(*args,**kwargs):
            nonlocal added
            measured=analyze(*args,**kwargs)
            if not added:
                self.capture(name,[3])
                added=True
            return measured
        with patch.object(c.usage,'analyze_trace',side_effect=append_after_analysis):
            during=self.run_capture(claims())
        self.assertTrue(added)
        record=during['physical_traces'][0]
        self.assertEqual(record['turns'],['turn-0001','turn-0002'])
        self.assertEqual((during['total']['requests'],during['total']['observed_logical_tokens_lower_bound']),(2,12))
        self.assertIsNone(during['total']['complete_logical_tokens_in_bound_captures'])
        self.assertIsNone(during['total']['complete_tariff_usd_in_bound_captures'])
        after=self.run_capture(claims())
        self.assertEqual(after['physical_traces'][0]['turns'],['turn-0001','turn-0002','turn-0003'])
        self.assertEqual((after['total']['requests'],after['total']['observed_logical_tokens_lower_bound']),(3,18))

    def test_cold_scan_uses_frozen_membership_when_a_new_turn_arrives(self):
        name='cold'
        self.capture(name,[1,2])
        during=self.capture_during_first_read(name,lambda:self.capture(name,[3]))
        record=during['physical_traces'][0]
        self.assertEqual(record['capture_state'],'verified_prefix')
        self.assertEqual(record['turns'],['turn-0001','turn-0002'])
        self.assertEqual(record['deferred_turns'],['turn-0003'])
        self.assertEqual(during['total']['observed_logical_tokens_lower_bound'],12)
        self.assertIsNone(during['total']['complete_logical_tokens_in_bound_captures'])
        after=self.run_capture([self.active_claim(name)])
        self.assertEqual(after['total']['complete_logical_tokens_in_bound_captures'],18)

    def test_late_metadata_of_an_already_counted_request_is_deferred(self):
        name='late-meta'
        trace=self.capture(name,[1,2])
        path=trace/'turn-0002.meta.json'
        complete=path.read_bytes()
        path.unlink()
        during=self.capture_during_first_read(name,lambda:path.write_bytes(complete))
        record=during['physical_traces'][0]
        self.assertEqual(record['turns'],['turn-0001','turn-0002'])
        self.assertEqual(record['deferred_turns'],['turn-0002'])
        self.assertEqual(record['capture_state'],'verified_prefix')
        totals=during['total']
        self.assertEqual((totals['requests'],totals['requests_with_complete_usage'],totals['observed_logical_tokens_lower_bound']),
                         (2,1,6))
        self.assertIsNone(totals['complete_tariff_usd_in_bound_captures'])
        after=self.run_capture([self.active_claim(name)])['total']
        self.assertEqual((after['requests'],after['requests_with_complete_usage'],after['complete_logical_tokens_in_bound_captures']),
                         (2,2,12))

    def test_rewriting_a_counted_request_during_the_read_only_keeps_the_stable_prefix(self):
        name='rewritten-at-read'
        trace=self.capture(name,[1,2,3])
        metadata=trace/'turn-0002.meta.json'
        def rewrite():
            meta=json.loads(metadata.read_bytes())
            summary=meta['response_summary']
            summary['reported_usage']['input_tokens']=8
            summary['logical_tokens_observed']=11
            metadata.write_text(json.dumps(meta))
        during=self.capture_during_first_read(name,rewrite)
        record=during['physical_traces'][0]
        self.assertEqual(record['turns'],['turn-0001'])
        self.assertEqual(record['deferred_turns'],['turn-0002','turn-0003'])
        self.assertEqual(record['capture_state'],'verified_prefix')
        self.assertEqual(during['total']['observed_logical_tokens_lower_bound'],6)
        self.assertIsNone(during['total']['complete_logical_tokens_in_bound_captures'])
        after=self.run_capture([self.active_claim(name)])['total']
        self.assertEqual((after['requests'],after['complete_logical_tokens_in_bound_captures']),(3,23))

    def test_cached_prefix_cannot_supply_modified_or_deleted_evidence(self):
        for change in ('rewrite','delete'):
            with self.subTest(change=change):
                trace=self.capture(change,[1])
                def claims():
                    return [self.active_claim(change)]
                self.assertEqual(self.run_capture(claims())['total']['observed_logical_tokens_lower_bound'],6)
                self.capture(change,[2])
                meta_file=trace/'turn-0001.meta.json'
                if change=='rewrite':
                    meta=json.loads(meta_file.read_bytes())
                    summary=meta['response_summary']
                    summary['reported_usage']['input_tokens']=8
                    summary['logical_tokens_observed']=11
                    meta_file.write_text(json.dumps(meta))
                else:
                    meta_file.unlink()
                with patch.object(c.usage,'analyze_trace',side_effect=OSError('reader unavailable')):
                    unmeasured=self.run_capture(claims())
                self.assertIsNone(unmeasured['total']['observed_logical_tokens_lower_bound'])
                self.assertIsNone(unmeasured['total']['complete_tariff_usd_in_bound_captures'])
                rescanned=self.run_capture(claims())['total']
                self.assertEqual(rescanned['requests'],2)
                self.assertEqual(rescanned['observed_logical_tokens_lower_bound'],17 if change=='rewrite' else 6)
                if change=='delete':
                    self.assertIsNone(rescanned['complete_logical_tokens_in_bound_captures'])

    def test_cached_trace_losing_ownership_is_excluded_from_the_new_report(self):
        trace=self.capture('former-owner',[1])
        self.assertEqual(self.run_capture([self.claim('formal','known',trace.name)])['total']['requests'],1)
        claim=self.claim('formal','known',expected_trace=str(trace),reason='original receipt changed')
        with patch.object(c.usage,'analyze_trace') as analyze:
            out=self.run_capture([claim])
            analyze.assert_not_called()
        self.assertEqual(out['total']['requests'],0)
        self.assertIsNone(out['total']['observed_tariff_lower_bound_usd'])
        self.assertEqual(out['unbound_directories'],[str(trace)])
        self.assertEqual(out['physical_traces'],[])

    def test_cached_prefix_reuse_requires_the_same_owner_and_tariff(self):
        for changed in ('owner','tariff'):
            with self.subTest(changed=changed):
                self.capture(changed,[1])
                old=[self.active_claim(changed,'original')]
                self.assertEqual(self.run_capture(old)['total']['observed_logical_tokens_lower_bound'],6)
                self.capture(changed,[2])
                current=[self.active_claim(changed,'replacement' if changed=='owner' else 'original')]
                if changed=='tariff':
                    profiles=json.loads(self.tariff.read_bytes())
                    profiles['m']['tariffUsdPerMillion']['output']=10
                    self.tariff.write_text(json.dumps(profiles))
                with patch.object(c.usage,'analyze_trace',side_effect=OSError('reader unavailable')):
                    out=self.run_capture(current)
                self.assertEqual(out['total']['requests'],0)
                self.assertIsNone(out['total']['observed_tariff_lower_bound_usd'])


if __name__=='__main__':
    unittest.main()
