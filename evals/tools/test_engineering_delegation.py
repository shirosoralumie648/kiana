import json
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest

import engineering_delegation as d


MAIN='c0ffee00-0000-4444-8888-000000000001'
CHILD='c0ffee00-0000-4444-8888-000000000002'


class DelegationTests(unittest.TestCase):
    def setUp(self):
        tmp=TemporaryDirectory();self.addCleanup(tmp.cleanup);self.root=Path(tmp.name)

    def lines(self,path,rows):
        path.parent.mkdir(parents=True,exist_ok=True);path.write_text(''.join(json.dumps(r)+'\n' for r in rows));return path

    def test_nested_offers_are_not_calls_and_task_tracking_is_not_creation(self):
        self.assertTrue(d.offers([{'type':'namespace','name':'multi_agent_v1','tools':[{'name':'spawn_agent'}]}],'codex'))
        self.assertFalse(d.offers([{'name':'TaskStop'},{'name':'TaskCreate'}],'claude-code'))
        self.assertFalse(d.offers([{'type':'namespace','name':'another_namespace','tools':[{'name':'spawn_agent'}]}],'codex'))
        self.assertEqual(d.peak([(0,1),(1,2)]),1)

    def test_tool_error_can_coexist_with_a_real_child_link_and_unknown_lifetime(self):
        f=self.root/'actor/home/.kiana/agent/sessions/parent.jsonl'
        self.lines(f,[{'type':'session','id':MAIN}, {'type':'custom','customType':'kiana.subagent.spawned',
                  'data':{'parentSessionId':MAIN,'childSessionId':CHILD}}, {'type':'message','message':{'role':'assistant',
                  'content':[{'type':'toolCall','name':'task','id':'call-1'},{'type':'toolCall','name':'task','id':'call-2'}]}},
                  {'type':'message','message':{'role':'toolResult','toolName':'task','toolCallId':'call-1','isError':True}},
                  {'type':'message','message':{'role':'toolResult','toolName':'task','toolCallId':'not-created','isError':False}}])
        n,_,_,reach,children=d.native(self.root,'kiana',MAIN,set())
        self.assertEqual((n['native_create_calls'],len(n['matched_results']),n['matched_results'][0]['status']),(2,1,'error'))
        self.assertEqual((reach,children),({MAIN,CHILD},{CHILD}));self.assertIsNone(n['verified_worker_peak'])
        self.assertEqual(d.native(self.root,'kiana',None,set())[4],set())

    def test_claude_explicit_zero_requires_matching_terminal_session(self):
        self.lines(self.root/'actor/home/.claude/projects/-workspace/session.jsonl',[{'type':'assistant','sessionId':MAIN,'message':{'content':[]}}]);terminal={'type':'result','session_id':MAIN,'subagent_stats':{'spawned':0}}
        f=self.lines(self.root/'actor/turn-001.stdout',[terminal]);n=d.native(self.root,'claude-code',MAIN,set())[0]
        self.assertEqual(n['verified_worker_peak'],0)
        self.lines(f,[{**terminal,'session_id':CHILD}]);n=d.native(self.root,'claude-code',MAIN,set())[0]
        self.assertIsNone(n['verified_worker_peak'])

    def test_codex_spawn_and_native_result_are_independently_bound_to_sender(self):
        f=self.root/'actor/home/.codex/sessions/main.jsonl'
        self.lines(f,[{'type':'session_meta','payload':{'id':MAIN}},
            {'type':'response_item','payload':{'type':'function_call','call_id':'call','name':'spawn_agent'}},
            {'type':'event_msg','payload':{'type':'collab_agent_spawn_end','call_id':'call','sender_thread_id':CHILD,'new_thread_id':MAIN}},
            {'type':'event_msg','payload':{'type':'item_completed','item':{'type':'CollabAgentToolCall','id':'call',
                'tool':'spawn_agent','sender_thread_id':MAIN,'receiver_thread_ids':[CHILD],'status':'completed'}}},
            {'type':'response_item','payload':{'type':'function_call_output','call_id':'call','output':'not inspected'}}])
        n=d.native(self.root,'codex',MAIN,set())[0]
        self.assertEqual(n['child_session_links'],[(MAIN,CHILD)])
        self.assertEqual(n['matched_results'],[{'call_id':'call','status':'success'}]);self.assertIsNone(n['verified_worker_peak'])

    def test_http_overlap_and_offered_tools_do_not_claim_child_ownership(self):
        folder=self.root/'wire';folder.mkdir();t='wire';model='m';owners={('child-call','read'):{CHILD},('shared','read'):{MAIN,CHILD}}
        for i,calls in enumerate(([{'name':'read','id':'child-call'}],[{'name':'read','id':'shared'}],[],[{'name':'task','id':'x'}]),1):
            v={'trial_id':t,'turn':i,'method':'POST','path':'/v1/messages','duration_ms':500,'timestamp_unix':2+i*.01,
               'response_summary':{'model':model,'tool_calls':calls}}
            (folder/f'turn-{i:04d}.meta.json').write_text(json.dumps(v));(folder/f'turn-{i:04d}.req.json').write_text(json.dumps({'model':model,'tools':[{'name':'task'}]}))
        w=d.wire(folder,t,'kiana',model,owners,{}, {MAIN,CHILD},{CHILD})
        self.assertEqual([r['turn'] for r in w['exact_child_requests']],['turn-0001'])
        self.assertEqual(len(w['wire_creation_events']),1);self.assertEqual(w['observed_http_request_peak'],4)
        self.assertEqual(w['requests_without_unique_session'],3)
        self.assertEqual(w['tool_offer_evidence']['turn'],'turn-0001')

    def test_cache_reuse_binds_plan_analysis_receipt_native_transcript_and_request_evidence(self):
        tag='cell';run=self.root/'runs/heldout-engineering-high-a';trial=run/'trials'/tag;p=trial/'receipt.json';f=trial/'actor/home/.kiana/agent/sessions/main.jsonl';self.lines(f,[{'type':'session','id':MAIN}]);p.write_text('{}');wire=self.root/'wiretap/isolated-actors-dec01/kiana__cell';wire.mkdir(parents=True);m=wire/'turn-0001.meta.json';m.write_text('{}')
        row=dict(run=str(run),trial_id=tag,product='kiana',status='failed',artifacts={'receipt':{'path':str(p),'sha256':d.digest(p.read_bytes())}})
        key=lambda:d.cache_key(row,'plan','code',self.root)
        a=key();f.write_text('{}');b=key();m.write_text('{"turn":1}');c=key();self.assertEqual(len({a,b,c}),3)
        self.assertNotEqual(c,d.cache_key(row,'another-plan','code',self.root));row['status']='running';self.assertIsNone(key())


if __name__=='__main__':unittest.main()
