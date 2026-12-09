"""No Docker, gateway, or model calls. Exercise disk admission and the native scheduler's real locks."""
import fcntl
import json
from concurrent.futures import ThreadPoolExecutor
from contextlib import contextmanager
from pathlib import Path
from tempfile import TemporaryDirectory
from threading import Event
from types import SimpleNamespace
import unittest
from unittest.mock import patch

import recover_queue as rq


def put(path, data):
    path.parent.mkdir(parents=True,exist_ok=True)
    path.write_text(json.dumps(data))


class RecoveryTests(unittest.TestCase):
    def setUp(self):
        tmp=TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root=Path(tmp.name)
        self.args=SimpleNamespace(output=self.root,wiretap_root=self.root/'trace',phase='all',reuse_controls=[],
            docker_disk=self.root,reserve_gib=8,data_reserve_gib=5,actor_staging_gib=2)
        self.args.wiretap_root.mkdir()
        self.ledger={'tasks':{},'space':{},'diagnostics':{},'backfill_streak':0}
        self.free=40*rq.GIB
        self.image=patch.object(rq.suite,'image_info',return_value=None).start()
        self.disk=patch.object(rq.shutil,'disk_usage',side_effect=lambda p:SimpleNamespace(free=self.free)).start()
        self.execute=patch.object(rq.suite,'run_task',return_value={'status':'matrix_incomplete'}).start()
        self.addCleanup(patch.stopall)

    def task(self,key,split='formal'):
        work=self.root/'tasks'/key
        return dict(row={'id':key,'task_tree':'tree','split':split},work=work,matrix=work/('matrix-'+key),
                    image='repo@sha256:'+key,meta={'compressed_layer_bytes':rq.GIB},tag='actor:'+key,external=None)

    def scan(self,*tasks):
        return rq.tick(self.args,tasks,self.ledger,lambda:None)

    def native_plan(self,t):
        return rq.suite.generate_plan(dict(run_id=t['matrix'].name,products=rq.suite.PRODUCTS,suites=[
            dict(suite='swe-pro-v2-'+t['row']['split'],tasks=[t['row']['id']],conditions=rq.suite.MODELS,repeats=1)]))

    def test_complete_pull_and_actor_headroom_required(self):
        t=self.task('a')
        self.free=13*rq.GIB   # Pull alone (4G + 8G) fits. Staging (2G) cannot also fit.
        for __ in range(3):
            self.assertEqual(self.scan(t)[0],'waiting')
        self.execute.assert_not_called()
        self.assertEqual(self.ledger['space']['a']['docker_at_least'],14*rq.GIB)
        self.free=14*rq.GIB
        self.assertEqual(self.scan(t)[0],'dispatched')
        self.assertEqual(self.execute.call_count,1)
        self.assertEqual(self.scan(t)[0],'exhausted')  # a control/build failure is not a disk retry
        self.execute.assert_called_once()

    def test_reclaimed_layers_do_not_retrigger_the_same_failed_admission(self):
        t=self.task('a')
        self.execute.return_value={'status':'awaiting_actor_disk','matrix':str(t['matrix']),
                                    'docker_free_bytes':7*rq.GIB,'estimated_build_bytes':2*rq.GIB}
        self.free=20*rq.GIB
        self.assertEqual(self.scan(t)[0],'dispatched')
        self.assertEqual(self.ledger['tasks']['a']['disk_gate']['docker_at_least'],23*rq.GIB)
        for free in (20,21,22):
            self.free=free*rq.GIB
            self.assertEqual(self.scan(t)[0],'waiting')
        self.execute.assert_called_once()
        self.free=23*rq.GIB
        self.assertEqual(self.scan(t)[0],'dispatched')
        self.assertEqual(self.execute.call_count,2)

    def test_data_pressure_gate_does_not_repeat_with_same_preflight(self):
        t=self.task('a')
        self.execute.return_value={'status':'awaiting_disk','docker_free_bytes':self.free,'estimated_pull_bytes':0}
        self.assertEqual(self.scan(t)[0],'dispatched')
        self.assertEqual(self.scan(t)[0],'waiting')
        self.execute.assert_called_once()

    def test_real_locks_yield_to_legacy_dispatch_and_native(self):
        t=self.task('a')
        for name,state in (('.suite.lock','legacy_owner'),('.dispatch.lock','dispatch_busy')):
            with (self.root/name).open('a') as other:
                fcntl.flock(other,fcntl.LOCK_EX)
                self.assertEqual(self.scan(t)[0],state)
        t['matrix'].mkdir(parents=True)
        with (t['matrix']/'.lock').open('a') as other:
            fcntl.flock(other,fcntl.LOCK_EX)
            self.assertEqual(self.scan(t)[1]['native_active'],1)
        with (t['work']/'.task.lock').open('a') as other:
            fcntl.flock(other,fcntl.LOCK_EX)
            self.assertEqual(self.scan(t)[1]['task_busy'],1)
        self.execute.assert_not_called()

    def mark_backfill(self, *tasks):
        put(self.root/'queue.json', {
            task['row']['id']: {'status': 'awaiting_disk', 'matrix': str(task['matrix'])}
            for task in tasks
        })

    @contextmanager
    def contested_dispatch(self, *tasks):
        """Run one tick while a different open file description owns the real dispatch flock."""
        waiting = Event()
        def persist():
            if (self.ledger.get('dispatch_wait') or {}).get('state') == 'waiting':
                waiting.set()

        self.args.queue_for_dispatch = True
        with ThreadPoolExecutor(max_workers=1) as executor:
            with (self.root/'.dispatch.lock').open('a') as owner:
                fcntl.flock(owner, fcntl.LOCK_EX)
                future = executor.submit(rq.tick, self.args, tasks, self.ledger, persist)
                yield future, waiting
            # Release the real flock before waiting for the worker to finish.

    def test_queued_backfill_waits_for_handoff_then_dispatches_exactly_once(self):
        first, second, forward = self.task('first'), self.task('second'), self.task('forward')
        self.mark_backfill(first, second)
        self.ledger['backfill_streak'] = 2
        with (self.root/'.scheduler.lock').open('a') as primary:
            fcntl.flock(primary, fcntl.LOCK_EX)
            with self.contested_dispatch(forward, first, second) as (future, waiting):
                self.assertTrue(waiting.wait(3), 'a disk-ready backfill did not queue')
                self.assertEqual(self.ledger['dispatch_wait']['task'], 'first')
                self.assertFalse(future.done())
                self.execute.assert_not_called()
            with self.contested_dispatch(second, forward) as (next_future, next_waiting):
                self.assertNotEqual(next_future.result(timeout=3)[0], 'dispatched')
                self.assertFalse(next_waiting.is_set(), 'primary has not advanced since the last handoff')
        self.assertEqual(future.result()[0], 'dispatched')
        self.execute.assert_called_once()
        self.assertEqual(self.execute.call_args.args[0]['id'], 'first')
        self.assertNotIn('second', self.ledger['tasks'])
        self.assertNotIn('forward', self.ledger['tasks'])

    def test_queued_backfill_rechecks_new_native_receipts(self):
        task = self.task('completed-elsewhere')
        self.mark_backfill(task)
        with self.contested_dispatch(task) as (future, waiting):
            self.assertTrue(waiting.wait(3))
            plan = self.native_plan(task)
            put(task['matrix']/'protocol.json', dict(plan=plan, effort='high',
                official_image=task['image'], task_tree=task['row']['task_tree']))
            for cell in plan['trials']:
                put(task['matrix']/cell['trial_id']/'receipt.json', dict(trial_id=cell['trial_id'],
                    attempt=1, status='completed', reward=1, cost_usd=None))
        self.assertEqual(future.result()[1]['receipted'], 1)
        self.execute.assert_not_called()

    def test_queued_backfill_rereads_global_queue(self):
        task = self.task('needs-review')
        onward = self.task('untouched')
        self.mark_backfill(task)
        with self.contested_dispatch(task, onward) as (future, waiting):
            self.assertTrue(waiting.wait(3))
            put(self.root/'queue.json', {'needs-review': {
                'status': 'matrix_incomplete', 'matrix': str(task['matrix'])
            }})
        status,counts=future.result()
        self.assertEqual((status,counts['needs_review']),('handoff_deferred',1))
        self.execute.assert_not_called()
        self.assertEqual(self.scan(task,onward)[0],'dispatched')
        self.assertEqual(self.execute.call_args.args[0]['id'],'untouched')

    def test_timestamp_free_primary_completions_release_fairness_gate(self):
        first,second=self.task('first'),self.task('second')
        external=self.task('external')
        external['external']='/registered-owner'
        self.args.queue_for_dispatch=True
        self.mark_backfill(first,second)
        tasks=[first,second,external]
        with (self.root/'.scheduler.lock').open('a') as owner:
            fcntl.flock(owner,fcntl.LOCK_EX)
            self.assertEqual(self.scan(*tasks)[0],'dispatched')
            queue=rq.read_if(self.root/'queue.json')
            queue['external']={'status':'receipted','receipts':6}
            put(self.root/'queue.json',queue)
            self.assertEqual(self.scan(*tasks)[0],'yield_to_primary')
            queue['primary-task']={'status':'receipted','receipts':6}
            put(self.root/'queue.json',queue)
            self.assertEqual(self.scan(*tasks)[0],'dispatched')

    def test_queued_backfill_rechecks_disk_under_lock(self):
        task = self.task('disk-pressure')
        self.mark_backfill(task)
        with self.contested_dispatch(task) as (future, waiting):
            self.assertTrue(waiting.wait(3))
            self.free = 12 * rq.GIB
        self.assertEqual(future.result()[1]['insufficient_space'], 1)
        self.assertEqual(self.ledger['space']['disk-pressure']['docker_free'], self.free)
        self.execute.assert_not_called()

    def test_lock_contention_skips_queue_without_a_ready_backfill(self):
        task = self.task('a')
        for reason in ('no-backlog', 'insufficient-space'):
            with self.subTest(reason=reason):
                if reason == 'insufficient-space':
                    self.mark_backfill(task)
                    self.free = 12 * rq.GIB
                with self.contested_dispatch(task) as (future, waiting):
                    self.assertNotEqual(future.result(timeout=3)[0], 'dispatched')
                    self.assertFalse(waiting.is_set())
        self.execute.assert_not_called()

    def test_possible_layer_reclaim_only_admits_a_waiter_until_disk_is_rechecked(self):
        task, owner = self.task('backlog'), self.task('owner')
        self.mark_backfill(task)
        put(owner['work']/'image_ownership.json', {
            'base': owner['image'], 'base_preexisted': True, 'actor': owner['tag'],
            'pending_cleanup': [owner['tag']]
        })
        self.image.side_effect = lambda ref: ('owner-image', 3 * rq.GIB) if ref == owner['tag'] else None
        with (owner['work']/'.task.lock').open('a') as owner_lock:
            fcntl.flock(owner_lock, fcntl.LOCK_EX)
            for reclaimed in (False, True):
                with self.subTest(reclaimed=reclaimed):
                    self.free = 12 * rq.GIB
                    with self.contested_dispatch(task, owner) as (future, waiting):
                        self.assertTrue(waiting.wait(3))
                        self.assertEqual(self.ledger['dispatch_wait']['current_owner'], 'owner')
                        self.execute.assert_not_called()
                        if reclaimed:
                            self.free += 3 * rq.GIB
                    self.assertEqual(future.result()[0] == 'dispatched', reclaimed)
        self.execute.assert_called_once()
        self.assertEqual(self.execute.call_args.args[0]['id'], 'backlog')

    def test_owned_unpacked_base_and_actor_estimate_qualify_only_for_a_ticket(self):
        task,owner=self.task('backlog'),self.task('openlibrary')
        self.mark_backfill(task)
        self.free=9*rq.GIB
        ownership=owner['work']/'image_ownership.json'
        claim=dict(base=owner['image'],actor=owner['tag'],base_preexisted=False,
                   pending_cleanup=[owner['tag'],owner['image']])
        put(ownership,claim)
        self.image.side_effect=lambda ref: ('small-manifest',rq.GIB) if ref in claim['pending_cleanup'] else None
        with (owner['work']/'.task.lock').open('a') as stream:
            fcntl.flock(stream,fcntl.LOCK_EX)
            with self.contested_dispatch(task,owner) as (future,waiting):
                self.assertTrue(waiting.wait(3))
                self.assertEqual(self.ledger['dispatch_wait']['potential_release_bytes'],6*rq.GIB)
            self.assertEqual(future.result()[1]['insufficient_space'],1)
            for update in ({'base_preexisted':True},{'pending_cleanup':[owner['tag']]}):
                put(ownership,{**claim,**update})
                with self.contested_dispatch(task,owner) as (future,waiting):
                    self.assertEqual(future.result(timeout=3)[0],'dispatch_busy')
                    self.assertFalse(waiting.is_set())
        self.execute.assert_not_called()

    def test_backfill_then_forward_strata_without_preempting_primary(self):
        a,b,c,n=[self.task(k) for k in ('a','b','c','new')]
        put(self.root/'queue.json',{t['row']['id']:{'status':'awaiting_disk','matrix':str(t['matrix'])} for t in (a,b,c)})
        with (self.root/'.scheduler.lock').open('a') as primary:
            fcntl.flock(primary,fcntl.LOCK_EX)
            self.assertEqual(self.scan(n)[0],'primary_owns_forward_pass')
            self.assertEqual(self.scan(n,a,b,c)[0],'dispatched')
        self.assertEqual(self.scan(n,a,b,c)[0],'dispatched')
        self.assertEqual(self.scan(n,a,b,c)[0],'dispatched')
        self.assertEqual([call.args[0]['id'] for call in self.execute.call_args_list],['a','b','new'])

    def test_external_failed_controls_and_torn_attempt_are_preserved(self):
        ext,control,torn,wire,unbound=[self.task(k) for k in ('ext','control','torn','wire','unbound')]
        ext['external']='/independent'
        put(control['work']/'controls/attempt-001/oracle/result.json',{'verified':False})
        plan=self.native_plan(torn)
        put(torn['matrix']/'protocol.json',{'plan':plan,'effort':'high','official_image':torn['image'],'task_tree':'tree'})
        cell=plan['trials'][0]; attempt=torn['matrix']/cell['trial_id']
        attempt.mkdir()
        put(attempt/'submitted.json',{'patch_sha256':'keep'})
        c=self.native_plan(wire)['trials'][1]
        (self.args.wiretap_root/(c['product']+'__'+c['trial_id'])).mkdir()
        (unbound['matrix']/'unidentified-evidence').mkdir(parents=True)
        state,counts=self.scan(ext,control,torn,wire,unbound)
        self.assertEqual(state,'exhausted')
        self.assertEqual((counts['native_unfinished'],counts['control_review'],counts['external_owner'],
                          counts['unbound_matrix_review']),(2,1,1,1))
        self.assertTrue((attempt/'submitted.json').exists())
        self.assertFalse((attempt/'receipt.json').exists())
        self.execute.assert_not_called()

    def test_targeted_sidecar_can_supersede_stale_legacy_queue_status(self):
        t=self.task('a'); key=t['row']['id']
        put(self.root/'queue.json',{key:{'status':'matrix_incomplete','matrix':str(t['matrix'])}})
        put(t['work']/'targeted_run.json',dict(task=key,image=t['image'],matrix=str(t['matrix']),status='awaiting_actor_disk'))
        self.assertEqual(self.scan(t)[0],'dispatched')
        self.assertEqual(self.execute.call_count,1)
        self.assertEqual(rq.suite.read(self.root/'queue.json')[key]['status'],'matrix_incomplete')

    def controls(self, t, attempt, protocol=None, passed=False):
        dest=t['work']/'controls'/f'attempt-{attempt:03d}'
        for kind in ('oracle','nop'):
            record=dict(task=t['row']['id'], image=t['image'], control=kind, verified=passed or kind=='nop',
                        reward='1' if kind=='oracle' and passed else '0')
            if protocol is not None:
                record['verifier_protocol']=protocol
            put(dest/kind/'result.json',record)
        return dest

    def test_latest_v1_failure_allows_one_v2_pair_and_keeps_original(self):
        t=self.task('flipt')
        original=self.controls(t,1)
        before=rq.suite.sha(original/'oracle/result.json')
        put(self.root/'queue.json',{'flipt':{'status':'awaiting_disk','matrix':str(t['matrix'])}})
        def fail_v2(*params):
            self.assertTrue(params[6].retry_controls)
            self.assertEqual(params[6].reuse_controls,[])
            self.controls(t,2,rq.CURRENT_VERIFIER)
            return {'status':'control_mismatch'}
        self.execute.side_effect=fail_v2
        self.assertEqual(self.scan(t)[0],'dispatched')
        self.assertEqual(self.scan(t)[1]['control_review'],1)
        self.execute.assert_called_once()
        attestation=self.ledger['control_upgrades']['flipt']
        self.assertEqual((attestation['from']['version'],attestation['to']['version'],attestation['status']),(1,2,'recorded'))
        self.assertEqual(before,rq.suite.sha(original/'oracle/result.json'))
        self.assertEqual(attestation['previous_sha256']['oracle'],before)

    def test_latest_failed_v2_and_partial_v2_are_held_even_with_older_gold(self):
        t=self.task('a')
        self.controls(t,1,passed=True)
        latest=self.controls(t,2,rq.CURRENT_VERIFIER)
        put(self.root/'queue.json',{'a':{'status':'awaiting_actor_disk','matrix':str(t['matrix'])}})
        self.assertEqual(self.scan(t)[1]['control_review'],1)
        (latest/'nop/result.json').unlink()
        self.assertEqual(self.scan(t)[1]['control_review'],1)
        self.execute.assert_not_called()

    def test_no_version_upgrade_of_bound_or_already_claimed_matrix(self):
        t=self.task('a')
        self.controls(t,1)
        self.ledger['control_upgrades']={'a':{'status':'reserved'}}
        self.assertEqual(self.scan(t)[1]['control_review'],1)
        self.ledger['control_upgrades'].clear()
        put(t['matrix']/'protocol.json',{'plan':self.native_plan(t),'effort':'high','official_image':t['image'],'task_tree':'tree'})
        self.assertEqual(self.scan(t)[1]['control_review'],1)
        self.execute.assert_not_called()

    def test_frozen_evidence_mismatch_does_not_block_forward_tasks(self):
        wrong,valid=self.task('wrong'),self.task('valid')
        put(wrong['matrix']/'protocol.json',{'plan':{'unexpected':True}})
        self.assertEqual(self.scan(wrong,valid)[0],'dispatched')
        self.assertIn('wrong',self.ledger['diagnostics'])
        self.assertEqual(self.execute.call_args.args[0]['id'],'valid')

    def test_source_identity_checked_against_both_models_and_three_products(self):
        a,b=self.task('a','calibration'),self.task('b')
        rows=[a['row'],b['row']]
        pairs=[dict(suite='swe-pro-v2-'+r['split'],tasks=[r['id']],conditions=rq.suite.MODELS,repeats=1) for r in rows]
        plan=rq.suite.generate_plan(dict(run_id=self.root.name,products=rq.suite.PRODUCTS,suites=pairs))
        selection=self.root/'selection.json'
        put(selection,dict(revision='fixed',tasks=rows))
        lock={r['id']:dict(image_digest='sha256:'+r['id'],compressed_layer_bytes=10) for r in rows}
        protocol=dict(plan=plan,source='fixed',effort='high',timeout=3000,tools_image='frozen-tools',network='internal',
                      gateway='http://gateway',images={k:v['image_digest'] for k,v in lock.items()},external_matrices={})
        put(self.root/'protocol.json',protocol)
        self.args.checkout=self.root
        self.args.image_lock=self.root/'image-lock'
        with patch.object(rq.suite,'SELECTION',selection), patch.object(rq.suite,'verify_inputs'), \
                patch.object(rq.suite,'read_lock',return_value=lock):
            tasks,sha=rq.load_protocol(self.args)
            self.assertEqual(len(tasks),2)
            self.assertEqual(sha,rq.suite.sha(self.root/'protocol.json'))
            self.assertEqual((self.args.base_url,self.args.network,self.args.timeout),('http://gateway','internal',3000))
            protocol['plan']['trials'].pop()
            put(self.root/'protocol.json',protocol)
            with self.assertRaisesRegex(ValueError,'trial identities'):
                rq.load_protocol(self.args)


if __name__=='__main__':
    unittest.main()
