import hashlib
import json
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest

import campaign_usage
import compare_formal
from formal_usage import aggregate
from test_compare_formal import cohort
import three_way_summary as summary


class SummaryTests(unittest.TestCase):
    def setUp(self):
        tmp = TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        root = Path(tmp.name)
        args = summary.arguments([])
        for k,v in vars(args).copy().items():
            if isinstance(v,Path):
                setattr(args,k,root/v.name)
        self.args = args
        self.ledger = root/'ledger.json'
        self.report = cohort()
        for row in self.report['trials']:
            if row['task'] == 'swe-0' and row['model'] == summary.MODELS[0]:
                row['status'] = {'codex':'passed','kiana':'failed','claude-code':'missing'}[row['product']]
        self.report['total'].update(passed=1,terminal=2)
        self.ledger.write_text(json.dumps(self.report))
        self.sha = hashlib.sha256(self.ledger.read_bytes()).hexdigest()
        paired = compare_formal.compare(self.report,draws=10)
        paired['source'] = {'path':str(self.ledger),'sha256':self.sha}
        args.paired_json.write_text(json.dumps(paired))
        groups = []
        for track in summary.DESIGN:
            for model in summary.MODELS:
                for cli in summary.PRODUCTS:
                    rows = [r for r in self.report['trials'] if (r['track'],r['model'],r['product']) == (track,model,cli)]
                    closed = [r.copy() for r in rows if r['status'] in summary.CLOSED]
                    if closed and cli == 'codex':
                        closed[0].update(tariff_lower_bound_usd='0.12349', logical_tokens_lower_bound=15)
                    groups.append(dict(track=track,model=model,product=cli,**aggregate(closed,len(rows))))
        self.usage = dict(snapshot_utc='fixture',source_report=str(self.ledger),source_report_sha256=self.sha,
                          total=dict(planned=900,terminal=2,trials_with_actual_billed=0),groups=list(reversed(groups)))
        args.usage_json.write_text(json.dumps(self.usage))
        args.paired_markdown.write_text('paired')
        args.usage_markdown.write_text('usage')
        self.mark()

    def mark(self):
        args = self.args
        outputs={str(p):hashlib.sha256(p.read_bytes()).hexdigest()
                 for p in (args.paired_json,args.usage_json,args.paired_markdown,args.usage_markdown)}
        args.marker.write_text(json.dumps(dict(source={'ledger':str(self.ledger),'ledger_sha256':self.sha},
                                               planned=900,terminal=2,outputs=outputs)))

    def test_order_denominators_pairs_and_unknown_amounts(self):
        summary.publish(self.args)
        text = self.args.markdown.read_text()
        rows = [line for line in text.splitlines() if line.startswith('| 仓库编程 | DeepSeek V4.1 Flash |')]
        self.assertEqual(rows[:3],[
            '| 仓库编程 | DeepSeek V4.1 Flash | Kiana | 0 / 1 / 60 | 1 | 未知 | 未知 |',
            '| 仓库编程 | DeepSeek V4.1 Flash | Codex CLI | 1 / 1 / 60 | 1 | ≥0.1234 | ≥15 |',
            '| 仓库编程 | DeepSeek V4.1 Flash | Claude Code | 0 / 0 / 60 | 0 | 未知 | 未知 |',
        ])
        self.assertEqual(rows[3], '| 仓库编程 | DeepSeek V4.1 Flash | 1/60 (-100.0) | 0/60 | 0/60 |')
        self.assertIn('尚无可核对的独立快照',text)
        self.assertIn('未预设跨轨总榜权重',text)
        self.assertIn('2 个已收到终态，898 个待终结',text)
        self.assertEqual(summary.measured(0,0,money=True),'0.0000')

    def test_terminal_coverage_and_decisive_coverage_are_distinct(self):
        self.assertIn('612 个已收到终态，288 个待终结',summary.closure_text(612,592,446,None))
        text=summary.closure_text(900,880,600,None)
        self.assertIn('900/900 个正式席位均已收到终态',text)
        self.assertIn('20 个交付结果不可判',text)
        self.assertNotIn('待终结',text)
        self.assertIn('6 个有技术排除决定',summary.closure_text(894,874,600,{'excluded':6}))

    def test_original_seal_checks_archive_and_live_trial_identity(self):
        reports=self.ledger.parent
        folder=reports/'formal-900-sealed'
        folder.mkdir()
        self.report['plans']={}
        self.report['read_finished_utc']='2026-01-01T00:00:00Z'
        for index,row in enumerate(self.report['trials']):
            row.update(trial_id=str(index),status='unverified',artifacts={'receipt':{'sha256':'a'*64}})
        def local(name, obj):
            p=folder/name
            p.write_text(json.dumps(obj))
            return {'path':name,'sha256':hashlib.sha256(p.read_bytes()).hexdigest()}
        sealed=local('ledger.json',self.report)
        local('seal.json',{'schema':1,'status':'sealed','sealed_at':'2026-01-01T00:01:00Z','ledger':sealed,'exclusions':[],
                           'public_matrices':{k:local(k+'.json',{}) for k in (summary.DVC,summary.DASK)}})
        self.assertEqual(summary.formal_seal(reports,self.report)['excluded'],0)
        self.report['trials'][0]['status']='passed'
        with self.assertRaisesRegex(summary.SnapshotMismatch,'sealed trial differs'):
            summary.formal_seal(reports,self.report)
        (folder/'ledger.json').write_text('{}')
        self.assertIsNone(summary.verified_optional(summary.formal_seal,reports,self.report))

    def test_progress_binds_original_dispatch_and_receipt_and_waits_for_final_envelope(self):
        data=self.ledger.parent
        root=data/'counterfactuals/kiana-work-ablation-v1'
        root.mkdir(parents=True)
        start=summary.ablation_progress(data,None)
        self.assertEqual((start['planned'],start['dispatches'],start['done']),(360,{},{}))
        seal={'sha256':'a'*64}
        def put(path, obj):
            path.write_text(json.dumps(obj))
            return hashlib.sha256(path.read_bytes()).hexdigest()
        protocol_hash=put(root/'execution-protocol.json',{
            'registration_sha256':campaign_usage.REG_HASH,'wiretap_root':str(data/'wiretap/isolated-actors-dec01'),
            'primary':{'seal_sha256':seal['sha256']}})
        reg=json.loads(campaign_usage.REG.read_bytes())
        cell=reg['ledger']['trials'][0]
        folder=root/cell['result_dir']
        folder.mkdir(parents=True)
        record={**cell,'registration_sha256':campaign_usage.REG_HASH,'wiretap_tag':'kiana__'+cell['trial_id'],
                'execution_protocol_sha256':protocol_hash}
        dispatch_hash=put(folder/'dispatch.json',record)
        self.assertEqual(summary.ablation_progress(data,seal)['dispatches'],{cell['trial_id']:dispatch_hash})
        receipt_hash=put(folder/'receipt.json',{**record,'attempt':1,'dispatch_sha256':dispatch_hash,'status':'completed'})
        progress=summary.ablation_progress(data,seal)
        self.assertEqual(progress['done'],{cell['trial_id']:receipt_hash})
        self.assertIsNone(summary.verified_optional(summary.ablation_progress,data,{'sha256':'f'*64}))
        md=data/'ablation.md'
        md.write_text('snapshot-1')
        analysis=data/'ablation.json'
        sources={'dispatch':{'sha256':dispatch_hash},'receipt':{'sha256':receipt_hash}}
        report={'planned':360,'claimed':1,'terminal_receipts':1,'registration':{'sha256':campaign_usage.REG_HASH},
                'execution_protocol':{'ref':progress['protocol']},'snapshot_utc':'snapshot-1',
                'trials':[{'trial_id':i,'sources':sources if i==cell['trial_id'] else {}}
                          for i in progress['ids']]}
        put(analysis,report)
        self.assertTrue(summary.ablation_analysis_matches(analysis,md,progress))
        report['terminal_receipts']=2
        put(analysis,report)
        self.assertFalse(summary.ablation_analysis_matches(analysis,md,progress))

        final=data/'three-way-final-1260'
        final.mkdir()
        paper=final/'report.md'
        paper.write_text('final')
        put(final/'seal.json',{'schema':'kiana-three-way-final-v1','primary_trials':900,'ablation_trials':360,
                              'report_sha256':hashlib.sha256(paper.read_bytes()).hexdigest()})
        self.assertIsNone(summary.final_report(data,seal,progress))
        finished={**progress,'done':dict.fromkeys(progress['ids'],'verified')}
        self.assertEqual(summary.final_report(data,seal,finished),paper)
        paper.write_text('changed')
        self.assertIsNone(summary.verified_optional(summary.final_report,data,seal,finished))

    def test_double_binding_rejects_mixed_publish_and_preserves_previous_summary(self):
        self.args.markdown.write_text('existing valid summary')
        self.usage['source_report_sha256'] = '0' * 64
        self.args.usage_json.write_text(json.dumps(self.usage))
        with self.assertRaisesRegex(summary.SnapshotMismatch,'indicated publication'):
            summary.publish(self.args)
        self.mark()
        with self.assertRaisesRegex(summary.SnapshotMismatch,'different source ledger'):
            summary.publish(self.args)
        self.ledger.write_text(json.dumps(self.report,indent=2))
        with self.assertRaisesRegex(summary.SnapshotMismatch,'last publication differ'):
            summary.publish(self.args)
        self.assertEqual(self.args.markdown.read_text(),'existing valid summary')

    def test_duplicate_group_and_reversed_pair_fail(self):
        pair = {'left':'codex','right':'kiana','planned_tasks':2,'complete_tasks':0,'mean_difference':None}
        with self.assertRaisesRegex(summary.SnapshotMismatch,'reversed'):
            summary.comparison_cells({'comparisons':[pair]},2)
        self.usage['groups'][1]=self.usage['groups'][0].copy()
        self.args.usage_json.write_text(json.dumps(self.usage))
        self.mark()
        with self.assertRaisesRegex(summary.SnapshotMismatch,'duplicate summary group'):
            summary.publish(self.args)


if __name__ == '__main__':
    unittest.main()
