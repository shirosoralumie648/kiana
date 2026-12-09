"""Exercise the continue controller and its delivery report without a model or Docker."""
import hashlib
from pathlib import Path
import subprocess
import tempfile
from types import SimpleNamespace
import unittest
from uuid import uuid4

from native_work import NativeProtocolError
from run_native_switch import run_condition
from switch_sensitivity_report import ORDERS, PHASE, WORK, analyze_receipt, summarize


class SensitivityTests(unittest.TestCase):
    def simulate(self, cli='codex', condition='switch', *, stop=None, verifier_error=False):
        phases = [{'id':k,'work':w,'prompt':'public '+k} for k,w in WORK.items()]
        hashes = {p['id']:hashlib.sha256(p['prompt'].encode()).hexdigest() for p in phases}
        sessions = {w:str(uuid4()) for w in ('A','B')}
        seen, prompts = set(), []
        def turn(prompt, channel=None, work=None):
            prompts.append(prompt)
            if stop and prompt == 'public b-done':
                raise stop
            name = work or channel
            session = sessions['A' if work else name]
            resumed = session in seen
            seen.add(session)
            return dict(product=cli, session_id=session, resumed=resumed,
                        work_id=({'A':1,'B':2}[name] if work else None))
        def grade(_, phase):
            if verifier_error and phase=='a-start':
                raise RuntimeError('private verifier diagnostic')
            passed = phase != 'a-start'
            return {'phase':phase,'passed':passed,'checks':[{'id':'private test ID','passed':passed}]}
        with tempfile.TemporaryDirectory() as tmp:
            root=Path(tmp)
            trial=SimpleNamespace(client=SimpleNamespace(product=cli,model='model',turn=turn),work=root,
                                  image='sha',timeout=30,grade=grade)
            raw=run_condition(trial,dict(id='case',phases=phases),condition,root/'receipt.json','tag',
                              checkpoint_policy='continue')
        row=dict(product=cli,model='model',task='case',condition=condition)
        analyze_receipt(row,raw,hashes)
        return row,raw,hashes,prompts

    def test_failed_milestone_does_not_modify_any_subsequent_prompt(self):
        for cli in ('kiana','codex','claude-code'):
            for condition in ORDERS:
                with self.subTest(cli=cli, condition=condition):
                    row,raw,_,prompts=self.simulate(cli,condition)
                    self.assertEqual(prompts,['public '+s for s in ORDERS[condition]])
                    self.assertEqual(raw['reward'],1)
                    self.assertEqual(row['checkpoints'],{'a-start':False,'a-done':True,'b-done':True})
                    self.assertTrue(row['b_acknowledged'] and row['distinct_b'])
                    self.assertEqual(row['switch_return_verified'],True if condition=='switch' else None)
                    self.assertEqual(row['serial_a_continued'],True if condition=='serial' else None)
                    self.assertEqual(summarize([row])['mid_failed_then_final_pass'],1)

    def test_failed_or_timed_out_dispatch_is_not_native_acknowledgment(self):
        for stop,status in ((subprocess.TimeoutExpired('CLI',30),'agent_timeout'),
                            (NativeProtocolError('bad response'),'client_error')):
            row,raw,_,prompts=self.simulate(stop=stop)
            self.assertEqual(prompts,['public a-start','public b-done'])
            self.assertEqual(raw['status'],status)
            self.assertTrue(row['b_attempted'])
            self.assertFalse(row['b_acknowledged'])
            self.assertIsNone(row['switch_return_verified'])
            self.assertIsNone(row['final_pass'])

    def test_verifier_error_stays_ungraded_and_user_gets_remaining_events(self):
        row,_,_,prompts=self.simulate(verifier_error=True)
        self.assertEqual(prompts,['public a-start','public b-done','public final'])
        self.assertTrue(row['final_pass'])
        self.assertIsNone(row['checkpoints']['a-start'])
        self.assertEqual(row['checkpoint_errors']['a-start']['type'],'RuntimeError')
        self.assertEqual(summarize([row])['checkpoints']['a-start']['ungraded'],1)

    def test_receipt_identity_and_prompt_hash_must_bind_to_frozen_cells(self):
        row,raw,hashes,_=self.simulate()
        raw['turns'][-1]['session_id']=str(uuid4())
        analyze_receipt(row,raw,hashes)
        self.assertFalse(row['switch_return_verified'])
        raw['delivery_attempts'][1]['prompt_sha256']='0'*64
        with self.assertRaisesRegex(ValueError,'incorrect prompt'):
            analyze_receipt(row,raw,hashes)


if __name__ == '__main__':
    unittest.main()
