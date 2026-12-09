from contextlib import ExitStack, redirect_stdout
import io
import json
import os
import subprocess
import sys
import zipfile
from pathlib import Path
from tempfile import TemporaryDirectory
from types import SimpleNamespace
import unittest
from unittest.mock import patch

import three_way_final as final
import execute
from test_compare_formal import cohort


def put(path, value):
    path.parent.mkdir(parents=True, exist_ok=True)
    raw = final.encoded(value)
    path.write_bytes(raw)
    return final.sha(raw)


def fixture(data):
    # Use the real preregistered designs. All original results and source paths live in this temp directory.
    reg = json.loads(final.REGISTRATION.read_bytes())
    work = reg['ledger']['trials']
    wire = data/'wiretap/isolated-actors-dec01'
    wire.mkdir(parents=True)
    eng_plan = final.ablation.register.ENGINEERING+'/plan.json'
    reg['plan_inputs'] = {eng_plan:put(data/eng_plan,dict(wiretap_root=str(wire)))}
    reg['bootstrap']['draws'] = 10
    registration = data/'registration.json'
    pin = put(registration,reg)
    ledger = cohort()
    ledger.update(plans={}, read_finished_utc='2026-01-01T00:00:00+00:00')
    cols = ('track','task','model','condition','repeat')
    matched = {(r['track'],r['task'],r['model'],r['condition'] if r['track']=='switch' else 'project',r['repeat']):
               r['primary_trial_id'] for r in work}
    names = dict(switch=sorted(reg['fixtures']['switch']),engineering=[*sorted(reg['fixtures']['engineering']),
                 final.formal_report.DVC, final.formal_report.DASK])
    reports = {}
    for i,row in enumerate(ledger['trials']):
        if row['track'] in names:
            row['task'] = names[row['track']][int(row['task'].split('-')[-1])]
        key = tuple(row[k] for k in cols)
        trial_id = matched.get(key) if row['product']=='kiana' else None
        trial_id = trial_id or final.sha(str(i).encode())
        run = data/'runs'/row['task']
        row.update(trial_id=trial_id, local_trial_id=trial_id, run=str(run), status='passed',
                   raw_status='completed',actual_cost_usd=None)
        receipt = run/trial_id/'receipt.json'
        put(receipt,dict(status='completed',trial_id=trial_id,wiretap_tag=row['product']+'__'+trial_id))
        row['artifacts'] = {'receipt':final.source(receipt)}
        if row['task'] in (final.formal_report.DVC,final.formal_report.DASK):
            scored = {k:row[k] for k in ('trial_id','product','model','repeat')}
            scored.update(status='submitted', resolved=True, on_time_pass=True)
            grade = run/trial_id/'scored.json'
            put(grade,scored)
            row['artifacts']['scored'] = final.source(grade)
            reports.setdefault(run,[]).append(scored)
    ledger['total'] = final.formal_report.summarize(ledger['trials'])
    for path, rows in reports.items():
        put(path/'report.json',dict(rows=rows, planned=18, scored=18, on_time_passes=18))
    folder = data/'reports/formal-900-sealed'
    primary = final.seal_formal.publish(folder,lambda:ledger,issue=True)
    root = data/reg['result_root']
    context = SimpleNamespace(registration=reg, trace_root=wire)
    # The archived execution sources are checked as bytes by the production analysis.
    code_hashes = {}
    for name in ('execute.py','switch_runner.py','engineering_runner.py','observation.py','arms.py'):
        rel = 'suites/engineering/heldout/ablation/'+name
        f = root/'execution-code'/rel
        f.parent.mkdir(parents=True,exist_ok=True)
        f.write_bytes((final.seal_formal.ABLATION/name).read_bytes())
        code_hashes[rel] = final.source(f)['sha256']
    proto = dict(run_id=reg['ledger']['run_id'],registration_sha256=pin,primary=primary,wiretap_root=str(wire),
                 runtime=dict(image=reg['image_id'],binary_sha256=reg['actor_cli']['expected_sha256'],
                              binary_version=reg['actor_cli']['expected_version'],internal_network=reg['network']),
                 runtime_sources=code_hashes)
    protocol_hash = put(root/'execution-protocol.json',proto)
    return SimpleNamespace(reg=reg,root=root,context=context,registration=registration,pin=pin,
                           primary=ledger,proto_hash=protocol_hash,work=work)


class PublicationTests(unittest.TestCase):
    def test_source_archive_runs_without_the_original_checkout_or_system_packages(self):
        _, original = final.analysis_bundle()
        with TemporaryDirectory() as tmp:
            root = Path(tmp)
            with zipfile.ZipFile(io.BytesIO(original)) as archive:
                archive.extractall(root)
            # An extracted 3.10 bundle must supply both the TOML parser and the original license.
            script = """
import hashlib
from pathlib import Path
from unittest.mock import patch
import three_way_final as final
system_license = Path('/usr/share/doc/python3-toml/copyright')
is_file = Path.is_file
with patch.object(Path, 'is_file', lambda path: path != system_license and is_file(path)):
    _, bundled = final.analysis_bundle()
print(hashlib.sha256(bundled).hexdigest())
"""
            env = {'PYTHONPATH':os.pathsep.join(map(str,(root/'evals/tools',root/'vendor')))}
            result = subprocess.run([sys.executable,'-B','-S','-c',script], cwd=root, env=env,
                                    capture_output=True,text=True,check=True)
            self.assertEqual(result.stdout.strip(), final.sha(original))

    def test_pending_cli_writes_nothing(self):
        with TemporaryDirectory() as tmp:
            data = Path(tmp)
            stdout = io.StringIO()
            with redirect_stdout(stdout):
                self.assertEqual(final.main(['--data-root',tmp,'--publish']),3)
            self.assertEqual(json.loads(stdout.getvalue())['status'],'pending')
            self.assertEqual(list(data.iterdir()),[])

    def test_complete_originals_unknowns_integrity_and_no_overwrite(self):
        with TemporaryDirectory() as tmp, ExitStack() as mocks:
            data = Path(tmp)
            f = fixture(data)
            mocks.enter_context(patch.object(final,'REGISTRATION',f.registration))
            mocks.enter_context(patch.object(final.ablation,'PIN',f.pin))
            mocks.enter_context(patch.object(execute,'PIN',f.pin))
            # The primary synthetic plans do not implement a Docker runner; their sealed rows, artifacts and
            # two public reports are still checked by the real seal_formal.verify on every publication.
            mocks.enter_context(patch.object(final.seal_formal,'rebuild',return_value=f.primary))
            dest = data/'reports/three-way-final-1260'
            p = final.publish(data,True)
            self.assertEqual((p['status'],p['ablation_receipts_present']),('pending',0))
            self.assertFalse(dest.exists())

            def unavailable(*args):
                raise RuntimeError('synthetic failure before a grade or observation was available')

            handlers = dict(switch=unavailable,engineering=unavailable)
            result = execute.dispatch(f.context,f.root,None,None,f.proto_hash,handlers=handlers,collector=unavailable)
            self.assertEqual(result['new_terminal'],360)
            first = f.root/f.work[0]['result_dir']
            receipt = json.loads((first/'receipt.json').read_bytes())
            self.assertEqual(receipt['status'],'unclassified_error')
            self.assertIsNone(receipt['reward'])
            self.assertFalse(json.loads((first/'evidence.json').read_bytes())['capture_complete'])
            proto = f.root/'execution-protocol.json'
            original = proto.read_bytes()
            wrong = json.loads(original)
            wrong['primary']['seal_sha256'] = '0'*64
            proto.chmod(0o600)
            put(proto,wrong)
            with self.assertRaisesRegex(ValueError,'different primary seal'):
                final.publish(data,True)
            proto.write_bytes(original)
            self.assertFalse(dest.exists())

            published = final.publish(data,True)
            self.assertEqual((published['status'],published['primary_trials'],published['ablation_trials']),
                             ('published',900,360))
            seal = json.loads((dest/'seal.json').read_bytes())
            self.assertEqual(seal['report_sha256'],final.source(dest/'report.md')['sha256'])
            main = (dest/'report.md').read_text()
            for name in ('primary-paired.md','primary-usage.md'):
                self.assertIn(']('+name+')',main)
                self.assertEqual(seal['files'][name],final.source(dest/name)['sha256'])
                self.assertNotIn('formal-900-live',(dest/name).read_text())
            pair_table = (dest/'primary-paired.md').read_text().split('## 全部任务逐轮对照',1)[1]
            usage_table = (dest/'primary-usage.md').read_text().split('## 全计划成本与逐题用量',1)[1]
            self.assertEqual(sum(line.startswith('| ') and not line.startswith('| 任务 |') for line in pair_table.splitlines()),180)
            self.assertEqual(sum(line.startswith('| ') and not line.startswith('| 任务 |') for line in usage_table.splitlines()),540)
            self.assertIn('| swe-0 | 通过 | 通过 | 通过 | 平 | 平 | 平 |',pair_table)
            self.assertIn('原生中位 / P90',usage_table)
            self.assertIn('账户实付为 未知',usage_table)
            work = json.loads((dest/'work-analysis.json').read_bytes())
            self.assertEqual(work['states'],{'unclassified_error':360})
            self.assertEqual(len(work['trials']),360)
            self.assertTrue({'arm','model','primary_trial_id','protocol_status','worker_peak','stages','checks',
                             'complete_generation_tokens'} <= work['trials'][0].keys())
            with zipfile.ZipFile(dest/'analysis-source.zip') as archive:
                manifest = json.loads(archive.read('sources.json'))
                for name in ('evals/tools/engineering_results.py','evals/tools/three_way_final.py',
                             'evals/tools/formal_usage.py','evals/suites/engineering/heldout/ablation/analyze.py'):
                    self.assertEqual(archive.read(name),(Path(final.__file__).resolve().parents[2]/name).read_bytes())
                self.assertTrue(all(final.sha(archive.read(n))==h for n,h in manifest['files'].items()))
                self.assertFalse(any('turn-' in n or n.endswith('.env') for n in archive.namelist()))
            self.assertIsNone(work['verified_generation_tokens']['known_tokens_lower_bound'])
            self.assertTrue(all(g['endpoints']['on_time_full']['unknown']==g['planned'] for g in work['groups']))
            summary = json.loads((dest/'summary.json').read_bytes())
            self.assertIsNone(summary['primary_meter']['actual_billed_usd'])
            self.assertEqual(final.publish(data,True),published)
            observed = first/'evidence.json'
            observed.chmod(0o600)
            original = observed.read_bytes()
            observed.write_bytes(original+b' ')
            with self.assertRaisesRegex(ValueError,'failed verification'):
                final.publish(data,True)
            observed.write_bytes(original)
            target = dest/'report.md'
            target.chmod(0o600)
            target.write_bytes(b'conflicting report')
            with self.assertRaisesRegex(ValueError,'conflicts'):
                final.publish(data,True)
            self.assertEqual(target.read_bytes(),b'conflicting report')

    def test_no_replacement_even_for_an_empty_destination(self):
        with TemporaryDirectory() as tmp:
            root = Path(tmp)
            old, stage = root/'output',root/'stage'
            old.mkdir()
            stage.mkdir()
            (stage/'seal.json').write_text('new')
            self.assertFalse(final.rename_new(stage,old))
            self.assertTrue(stage.is_dir())
            self.assertEqual(list(old.iterdir()),[])

    def test_capture_hash_and_mutation_after_metering(self):
        with TemporaryDirectory() as tmp:
            wire = Path(tmp)
            folder = wire/'kiana__trial'
            capture = folder/'turn-001.meta.json'
            put(capture,{'trial_id':folder.name,'turn':1})
            meter = final.FinalMeter()
            meter(folder,{})
            row = dict(trial_id='trial',receipt=dict(sha256='0'*64),trace=str(folder))
            observed, = final.trace_index(dict(trials=[row]),wire,meter)
            self.assertEqual(observed['capture_files'],1)
            self.assertEqual(observed['capture_manifest_sha256'],
                             final.sha(final.encoded([(capture.name,final.source(capture)['sha256'])])))
            before = capture.stat()
            put(capture,{'trial_id':folder.name,'turn':2})
            os.utime(capture,ns=(before.st_atime_ns,before.st_mtime_ns))
            self.assertEqual((capture.stat().st_size,capture.stat().st_mtime_ns),(before.st_size,before.st_mtime_ns))
            with patch.object(final.formal_usage,'fingerprint',return_value='constant'), \
                    self.assertRaisesRegex(ValueError,'capture bytes changed after metering'):
                final.trace_index(dict(trials=[row]),wire,meter)

    def test_parser_cannot_consume_rewritten_bytes(self):
        with TemporaryDirectory() as tmp:
            path = Path(tmp)/'trace'
            request = path/'turn-001.req.json'
            put(request,{'model':'A'})
            original = final.formal_usage.analyze_trace

            def race(view, profiles):
                before = request.stat()
                put(request,{'model':'B'})
                os.utime(request,ns=(before.st_atime_ns,before.st_mtime_ns))
                return original(view,profiles)

            with patch.object(final.formal_usage,'analyze_trace',side_effect=race), \
                    self.assertRaisesRegex(RuntimeError,'capture bytes changed during metering'):
                final.FinalMeter()(path,{})


    def test_equal_count_cannot_substitute_metered_original_id(self):
        row = dict(trial_id='original',status='passed',artifacts={'receipt':{'path':'r','sha256':'x'}})
        with self.assertRaisesRegex(ValueError,'identities differ'):
            final.bound_usage(dict(trials=[row]),dict(trials=[dict(row,trial_id='other')]))

    def test_task_cost_time_and_reviewed_exclusion_scope(self):
        model = final.formal_report.MODELS[0]
        def row(n,status):
            return dict(track='engineering',condition='project',model=model,product='kiana',
                        task='click',trial_id=str(n),repeat=n,status=status)
        seats = [row(1,'passed'),row(2,'timeout'),row(3,'control_invalid')]
        observed = [dict(seats[0],logical_tokens_lower_bound=12,logical_tokens_complete=12,
                         tariff_lower_bound_usd='0.125',complete_tariff_usd='0.125',actual_billed_usd=0,
                         native_actor_seconds=30),dict(seats[1],native_actor_seconds=90)]
        ledger = dict(trials=seats)
        # Fill the other product seats so this stratum is a complete three-product table.
        for cli in ('codex','claude-code'):
            ledger['trials'].extend(dict(row(i,'timeout'),trial_id=cli+str(i),product=cli) for i in (1,2,3))
        total = final.formal_usage.aggregate(observed,900)
        group = dict(track='engineering',model=model,product='kiana',**final.formal_usage.aggregate(observed,3))
        group['complete_over_all_planned'] = final.summarize_cost(group)
        usage = dict(total=total,groups=[group],trials=observed,source_report='/sealed/ledger.json',
                     complete_over_all_planned=final.summarize_cost(total),snapshot_utc='frozen')
        detail = final.usage_detail(ledger,usage,{'3':{}})
        self.assertIn('| click | kiana | 1 / 1 / 1 / 3 | ≥12 | ≥0.1250 | ≥0.1250 | 未知 | 60.00 / 90.00 | 2 / 3 |',detail)
        self.assertIn('无成功交付',detail)
        self.assertIn('[正式快照](/sealed/ledger.json)',detail)
        self.assertIn('[网关费率](tariff.json)',detail)

    def test_task_pairs_keep_original_unscored_repeat(self):
        ledger = cohort()
        for n,r in enumerate(ledger['trials']):
            r.update(trial_id=str(n),status='passed')
        a,b,c = ledger['trials'][:3]
        a['status'], b['status'] = 'control_invalid','failed'
        paired = final.compare_formal.compare(ledger,draws=10)
        table = final.paired_detail(ledger,paired,{a['trial_id']:{}}).split('## 全部任务逐轮对照',1)[1]
        self.assertIn('| swe-0 | 技术排除 | 未通过 | 通过 | 不可判 | 不可判 | 负 |',table)

    def test_complete_cost_is_withheld_for_unmetered_exclusion(self):
        total = final.formal_usage.aggregate([dict(status='passed',logical_tokens_lower_bound=8,logical_tokens_complete=8,
                                            tariff_lower_bound_usd='0.5',complete_tariff_usd='0.5',actual_billed_usd=0)],2)
        result = final.summarize_cost(total)
        self.assertEqual((result['logical_tokens_lower_bound'],result['tariff_lower_bound_usd']),(8,'0.5'))
        self.assertEqual([result[key] for key in ('actual_billed_usd','complete_tariff_usd','logical_tokens_complete')],
                         [None,None,None])


if __name__ == '__main__':
    unittest.main()
