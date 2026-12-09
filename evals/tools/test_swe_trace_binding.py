import hashlib
import json
from pathlib import Path
import tempfile
import unittest

import campaign_usage as campaign
from eval_manifest import generate_plan
import formal_usage as usage
import swe_trace_binding as binding


class OriginalSWETraceTests(unittest.TestCase):
    def setUp(self):
        d=tempfile.TemporaryDirectory()
        self.addCleanup(d.cleanup)
        self.data=Path(d.name)
        self.run=self.data/'runs/master'
        self.wire=self.data/'wiretap/isolated-actors-dec01'
        self.task='public-task'
        self.model='original-model'
        self.tariff=self.data/'tariff.json'
        self.write(self.tariff,{self.model:{'tariffUsdPerMillion':{'input':1,'cacheRead':0.1,'cacheWrite':0,'output':2}}})
        self.cache={}
        self.suite='swe-pro-v2-formal'
        self.spec={'run_id':self.run.name,'products':['kiana','codex','claude-code'],
                   'suites':[dict(suite=self.suite,tasks=[self.task],conditions=[self.model,'other-model'],repeats=1)]}
        master=generate_plan(self.spec)
        short=hashlib.sha256(self.task.encode()).hexdigest()[:16]
        self.matrix=self.run/'tasks'/short/('master-'+short)
        self.plan=generate_plan({**self.spec,'run_id':self.matrix.name})
        m={'plan':master,'images':{self.task:'sha256:'+'1'*64},'effort':'high','gateway':'http://local:3437',
           'network':'bounded','external_matrices':{}}
        self.master=self.write(self.run/'protocol.json',m)
        self.local=self.write(self.matrix/'protocol.json',{'plan':self.plan,'effort':'high','gateway':m['gateway'],
                              'network':m['network'],'official_image':binding.REGISTRY+'@'+m['images'][self.task]})
        self.rows={}
        for product in self.spec['products']:
            parent=next(r for r in master['trials'] if r['product']==product and r['condition']==self.model)
            child=next(r for r in self.plan['trials'] if r['product']==product and r['condition']==self.model)
            native=child['trial_id']
            tag=product+'__'+native
            folder=self.matrix/native
            home=folder/'actor/home'
            url=m['gateway']+'/trial/'+tag
            capture=self.wire/tag
            session='c0ffee00-0000-4444-8888-000000000001'
            if product=='kiana':
                self.write(home/'.kiana/agent/models.json',{'providers':{'eval':{'baseUrl':url,'api':'anthropic-messages',
                           'models':[{'id':self.model}]}}})
            elif product=='codex':
                path=home/'.codex/config.toml'
                path.parent.mkdir(parents=True)
                path.write_text('model_provider="eval"\n[model_providers.eval]\nwire_api="responses"\nbase_url='+json.dumps(url+'/v1'))
            else:
                self.write(home/'.claude/projects/-workspace'/(session+'.jsonl'),{'sessionId':session,'cwd':'/workspace','type':'user'})
            for i in (1,2):
                self.write(capture/f'turn-{i:04d}.req.json',{'model':self.model,'metadata':{'user_id':json.dumps({'session_id':session})}})
            self.write(capture/'turn-0001.meta.json',{'turn':1,'trial_id':tag,'method':'POST',
                       'path':'/v1/responses' if product=='codex' else '/v1/messages'})
            receipt={'trial_id':native,'attempt':1,'reason':'interrupted_before_submission','status':'unclassified_error',
                     'reward':None,'evidence':str(folder)}
            ref=self.write(folder/'receipt.json',receipt)
            row={'run':str(self.run),'manifest':self.master['path'],'track':'swe','trial_id':parent['trial_id'],
                 'task':self.task,'product':product,'model':self.model,'condition':'single','repeat':1,'status':'unverified',
                 'local_trial_id':native,'artifacts':{'local_protocol':self.local,'receipt':ref}}
            self.rows[product]=(row,receipt,capture)

    def write(self,path,body):
        path.parent.mkdir(parents=True,exist_ok=True)
        raw=json.dumps(body).encode()
        path.write_bytes(raw)
        return {'path':str(path),'sha256':hashlib.sha256(raw).hexdigest()}

    def proof(self,product):
        row,r,_=self.rows[product]
        return binding.original(row,self.wire,self.master['sha256'],usage.fingerprint,r)

    def claim(self,product):
        return campaign.read_claim('formal',self.rows[product][0],{self.master['path']:self.master['sha256']},
                                   self.data,campaign.Inputs())

    def totals(self,item):
        return campaign.collect(self.data,[item],self.tariff,self.cache,{})['total']

    def meta(self,product,number):
        capture=self.rows[product][2]
        return {'turn':number,'trial_id':capture.name,'method':'POST','status_code':200,
                'path':'/v1/responses' if product=='codex' else '/v1/messages',
                'response_summary':{'model':self.model,'reported_usage':{'input_tokens':3,'cache_read_input_tokens':2,
                    'cache_creation_input_tokens':0,'output_tokens':1},'logical_tokens_observed':6,'usage_status':'complete'}}

    def complete(self,product,number):
        folder=self.rows[product][2]
        req=folder/f'turn-{number:04d}.req.json'
        if not req.exists():
            req.write_bytes((folder/'turn-0001.req.json').read_bytes())
        self.write(folder/f'turn-{number:04d}.meta.json',self.meta(product,number))

    def test_new_full_request_needs_fresh_proof_while_original_verified_turns_keep_their_usage(self):
        self.complete('kiana',1)
        self.complete('kiana',2)
        original=self.claim('kiana')
        before=self.totals(original)
        self.assertEqual(before['observed_logical_tokens_lower_bound'],12)
        self.complete('kiana',3)
        retained=self.totals(original)
        self.assertEqual(retained['requests'],2)
        self.assertEqual(retained['observed_logical_tokens_lower_bound'],12)
        self.assertEqual(retained['observed_tariff_lower_bound_usd'],before['observed_tariff_lower_bound_usd'])
        self.assertIsNone(retained['complete_tariff_usd_in_bound_captures'])
        refreshed=self.totals(self.claim('kiana'))
        self.assertEqual((refreshed['requests'],refreshed['observed_logical_tokens_lower_bound']),(3,18))

    def test_new_metadata_for_the_last_request_needs_its_own_identity_check(self):
        self.complete('kiana',1)
        original=self.claim('kiana')
        before=self.totals(original)
        self.assertEqual(before['requests'],1)
        self.complete('kiana',2)
        retained=self.totals(original)
        self.assertEqual(retained['requests'],1)
        self.assertEqual(retained['observed_logical_tokens_lower_bound'],6)
        self.assertEqual(retained['observed_tariff_lower_bound_usd'],before['observed_tariff_lower_bound_usd'])
        self.assertIsNone(retained['complete_tariff_usd_in_bound_captures'])
        self.assertEqual(self.totals(self.claim('kiana'))['observed_logical_tokens_lower_bound'],12)

    def test_rewriting_or_deleting_previously_verified_first_request_invalidates_stale_measurement(self):
        directory=self.rows['kiana'][2]
        self.complete('kiana',1)
        self.complete('kiana',2)
        for suffix in ('req.json','meta.json'):
            path=directory/('turn-0001.'+suffix)
            raw=path.read_bytes()
            for action in ('rewrite','delete'):
                with self.subTest(suffix=suffix,action=action):
                    original=self.claim('kiana')
                    self.assertEqual(self.totals(original)['observed_logical_tokens_lower_bound'],12)
                    if action=='delete':
                        path.unlink()
                    else:
                        path.write_bytes(raw+b' ')
                    result=self.totals(original)
                    self.assertIsNone(result['observed_logical_tokens_lower_bound'])
                    self.assertIsNone(result['observed_tariff_lower_bound_usd'])
                    path.write_bytes(raw)

    def test_changed_native_config_or_transcript_prefix_cannot_reuse_exact_trace_cache(self):
        for product in ('kiana','codex','claude-code'):
            with self.subTest(product=product):
                self.complete(product,1)
                original=self.claim(product)
                proof=original['original_swe_usage_binding']
                self.assertEqual(self.totals(original)['observed_logical_tokens_lower_bound'],6)
                if product=='claude-code':
                    native=Path(proof['native_session_prefixes'][0]['path'])
                    # Appending to the live transcript preserves its registered first workspace event.
                    with native.open('ab') as log:
                        log.write(b'\n{"type":"progress"}\n')
                    self.assertEqual(self.totals(original)['observed_logical_tokens_lower_bound'],6)
                    native.write_bytes(native.read_bytes().replace(b'/workspace',b'/elsewhere'))
                else:
                    home=self.matrix/self.rows[product][0]['local_trial_id']/'actor/home'
                    native=home/('.kiana/agent/models.json' if product=='kiana' else '.codex/config.toml')
                    native.write_bytes(native.read_bytes().replace(self.rows[product][2].name.encode(),b'other-trial'))
                result=self.totals(original)
                self.assertIsNone(result['observed_logical_tokens_lower_bound'])
                self.assertIsNone(result['observed_tariff_lower_bound_usd'])
                self.assertIsNone(self.claim(product)['trace'])

    def test_foreign_appended_turn_never_inherits_verified_model_route_or_trial(self):
        folder=self.rows['kiana'][2]
        self.complete('kiana',1)
        self.complete('kiana',2)
        for change in ('trial','request_model','response_model','route'):
            with self.subTest(change=change):
                req=folder/'turn-0003.req.json'
                meta_path=folder/'turn-0003.meta.json'
                req.unlink(missing_ok=True)
                meta_path.unlink(missing_ok=True)
                original=self.claim('kiana')
                self.assertEqual(self.totals(original)['observed_logical_tokens_lower_bound'],12)
                self.complete('kiana',3)
                meta=json.loads(meta_path.read_bytes())
                if change=='trial':
                    meta['trial_id']='foreign-tag'
                elif change=='request_model':
                    self.write(req,{'model':'foreign-model'})
                elif change=='response_model':
                    meta['response_summary']['model']='foreign-model'
                else:
                    meta['path']='/v1/responses'
                self.write(meta_path,meta)
                retained=self.totals(original)
                self.assertEqual(retained['observed_logical_tokens_lower_bound'],12)
                self.assertIsNone(retained['complete_logical_tokens_in_bound_captures'])
                fresh=self.totals(self.claim('kiana'))
                self.assertLessEqual(fresh['requests'],2)
                self.assertIn(fresh['observed_logical_tokens_lower_bound'],(None,12))

    def test_raw_request_and_usage_summary_without_recorder_meta_cannot_add_charges(self):
        folder=self.rows['kiana'][2]
        self.complete('kiana',1)
        base=self.totals(self.claim('kiana'))
        summary=self.meta('kiana',2)['response_summary']
        summary['reported_usage']['total_tokens']=6
        self.write(folder/'turn-0002.resp.summary.json',summary)
        fresh=self.totals(self.claim('kiana'))
        self.assertEqual(fresh['requests'],1)
        self.assertEqual(fresh['observed_tariff_lower_bound_usd'],base['observed_tariff_lower_bound_usd'])
        self.assertEqual(fresh['observed_logical_tokens_lower_bound'],6)
        self.assertLessEqual(fresh['requests_with_complete_usage'],1)
        self.assertIsNone(fresh['complete_tariff_usd_in_bound_captures'])

    def test_native_products_original_receipts_plus_partial_request_and_both_ledgers(self):
        for product in self.rows:
            row,r,capture=self.rows[product]
            proof=self.proof(product)
            self.assertEqual((proof['turns_checked'],proof['turns_without_final_recorder_meta']),(2,['turn-0002']))
            self.assertEqual(proof['candidate_attempts_added_by_reconciliation'],0)
            self.assertFalse(proof['score_inferred'])
            item=campaign.read_claim('formal',row,{self.master['path']:self.master['sha256']},self.data,campaign.Inputs())
            self.assertEqual(item['trace'],str(capture))
            m=usage.measured(row,self.wire,{},'price',{},set(),{self.master['path']:self.master['sha256']})
            self.assertEqual(m['requests'],2)
            self.assertEqual(m['status'],'unverified')
            self.assertIsNone(m.get('native_actor_seconds'))
            self.assertIsNone(m.get('complete_tariff_usd'))

    def test_no_receipt_live_evidence_only_binds_in_campaign(self):
        row,_,capture=self.rows['kiana']
        row['status']='started_unconfirmed'
        row['artifacts'].pop('receipt')
        Path(self.matrix/row['local_trial_id']/'receipt.json').unlink()
        item=campaign.read_claim('formal',row,{self.master['path']:self.master['sha256']},self.data,campaign.Inputs())
        self.assertEqual(item['trace'],str(capture))
        self.assertEqual(item['original_swe_usage_binding']['kind'],'original_actor_without_submission')
        self.assertNotIn('receipt_sha256',item)

    def test_copied_actor_url_or_unrelated_claude_session_does_not_bind(self):
        row,r,capture=self.rows['codex']
        cfg=self.matrix/row['local_trial_id']/'actor/home/.codex/config.toml'
        cfg.write_text(cfg.read_text().replace(capture.name,'wrong-trial'))
        with self.assertRaisesRegex(ValueError,'provider route'):
            self.proof('codex')
        row,r,capture=self.rows['claude-code']
        self.write(capture/'turn-0002.req.json',{'model':self.model,'metadata':{'user_id':json.dumps(
                   {'session_id':'c0ffee00-0000-4444-8888-000000000002'})}})
        with self.assertRaisesRegex(ValueError,'actor-owned native session'):
            self.proof('claude-code')

    def test_wrong_request_model_recorder_tag_and_missing_independent_meta(self):
        _,_,capture=self.rows['kiana']
        req=capture/'turn-0002.req.json'
        self.write(req,{'model':'foreign-model'})
        with self.assertRaisesRegex(ValueError,'model differs'):
            self.proof('kiana')
        self.write(req,{'model':self.model})
        meta=capture/'turn-0001.meta.json'
        m=json.loads(meta.read_bytes())
        self.write(meta,{**m,'trial_id':'foreign'})
        with self.assertRaisesRegex(ValueError,'recorder trial'):
            self.proof('kiana')
        meta.unlink()
        with self.assertRaisesRegex(ValueError,'no independent original recorder'):
            self.proof('kiana')

    def test_no_reforged_receipt_redirected_trace_or_competing_local_plan(self):
        row,receipt,capture=self.rows['kiana']
        receipt['attempt']=2
        row['artifacts']['receipt']=self.write(Path(row['artifacts']['receipt']['path']),receipt)
        with self.assertRaisesRegex(ValueError,'interruption identity'):
            self.proof('kiana')
        row,_,capture=self.rows['codex']
        other=capture.with_name('elsewhere')
        capture.rename(other)
        capture.symlink_to(other,target_is_directory=True)
        with self.assertRaisesRegex(ValueError,'redirected'):
            self.proof('codex')
        path=Path(self.local['path'])
        doc=json.loads(path.read_bytes())
        doc['plan']['trials'].append(doc['plan']['trials'][0])
        self.rows['claude-code'][0]['artifacts']['local_protocol']=self.write(path,doc)
        with self.assertRaisesRegex(ValueError,'duplicate'):
            self.proof('claude-code')

    def test_explicit_wrong_tag_never_falls_back_to_orphan_recovery(self):
        row,r,_=self.rows['codex']
        r['wiretap_tag']=self.rows['claude-code'][2].name
        row['artifacts']['receipt']=self.write(Path(row['artifacts']['receipt']['path']),r)
        plans={self.master['path']:self.master['sha256']}
        measured=usage.measured(row,self.wire,{},'price',{},set(),plans)
        self.assertNotIn('requests',measured)
        self.assertIn('conflicts',measured['evidence_issue'])
        item=campaign.read_claim('formal',row,plans,self.data,campaign.Inputs())
        self.assertIsNone(item.get('trace'))


if __name__=='__main__':
    unittest.main()
