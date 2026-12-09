import hashlib
import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

import review_grade as review
import evo_grade_review as proof


class ReviewTests(unittest.TestCase):
    def setUp(self):
        temp=tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root=Path(temp.name)

    def test_terminal_causes_are_specific_to_source_and_completed_stage(self):
        root=self.root
        src='owner/image'
        up=root/'upstream.log'
        up.write_text('docker.errors.APIError: 500 Server Error for images/create?tag=latest&fromImage=owner%2Fother')
        self.assertIsNone(review.original_cause(root,src))
        up.write_text(up.read_text().replace('other','image'))
        self.assertEqual(review.original_cause(root,src),'registry_500')
        log=root/'logs/one/run_instance.log'
        log.parent.mkdir(parents=True)
        log.write_text('>>>>> Patch Apply Failed:')
        self.assertIsNone(review.original_cause(root,src))
        up.write_text('>>>>> Patch Apply Failed:')
        self.assertIsNone(review.original_cause(root,src))
        up.write_text(up.read_text()+'\nAll instances run.')
        self.assertEqual(review.original_cause(root,src),'patch_apply_failed')
        (log.parent/'report.json').write_text('{}')
        self.assertIsNone(review.original_cause(root,src))

    def test_tls_failure_requires_exact_environment_source_trace_phase_and_original_identity(self):
        directory = self.root / ('grade-' + proof.DASK_ENV_TID)
        paths = proof.grading_paths(directory, proof.dask_orphan.TASK)
        spec = {**proof.DASK_ENV_SPEC, 'image': 'test/image'}
        paths['task'].parent.mkdir(parents=True)
        paths['task'].write_text(json.dumps(spec))
        env_commit = spec['environment_setup_commit']
        log = ('Traceback (most recent call last):\n'
               '  File "/checkout/SWE-bench/evaluate_instance.py", line 53, in pull_and_retag_instance_images\n'
               '  File "/checkout/swebench/harness/test_spec/test_spec.py", line 216, in make_test_spec\n'
               '  File "/checkout/swebench/harness/test_spec/python.py", line 34, in get_environment_yml_by_commit\n'
               "requests.exceptions.SSLError: HTTPSConnectionPool(host='raw.githubusercontent.com', port=443): "
               f"Max retries exceeded with url: /dask/dask/{env_commit}/continuous_integration/environment-3.10.yaml "
               "(Caused by SSLError(SSLEOFError(8, '[SSL: UNEXPECTED_EOF_WHILE_READING] EOF occurred')))\n")
        paths['upstream_log'].write_text(log)
        digest = hashlib.sha256(log.encode()).hexdigest()
        with patch.object(proof, 'DASK_ENV_LOG_SHA', digest):
            self.assertEqual(review.original_cause(directory, spec['image'], spec), proof.DASK_ENV_TLS)
            self.assertTrue(proof.failed_as(paths, proof.DASK_ENV_TLS))
            altered = directory.with_name('grade-wrong-seat')
            directory.rename(altered)
            self.assertIsNone(review.original_cause(altered, spec['image'], spec))
            altered.rename(directory)
            for key, wrong in [('repo','other/repo'),('instance_id','another_release'),('base_commit','f'*40),
                               ('environment_setup_commit','f'*40)]:
                with self.subTest(field=key):
                    self.assertIsNone(review.original_cause(directory, spec['image'], {**spec, key:wrong}))
            for before, after in [(env_commit,spec['base_commit']),('raw.githubusercontent.com','github.com'),
                                  ('environment-3.10','environment-3.11'),('/dask/dask/','/other/dask/'),
                                  ('SSLEOFError','SSLCertVerificationError'),('in make_test_spec','in score_tests')]:
                with self.subTest(before=before):
                    paths['upstream_log'].write_text(log.replace(before, after))
                    self.assertFalse(proof.setup_tls_eof(directory, spec))
            paths['upstream_log'].write_text(log)
            for stage in ('run_log','merged_patch','report','script'):
                paths[stage].parent.mkdir(parents=True, exist_ok=True)
                paths[stage].touch()
                with self.subTest(stage=stage):
                    self.assertFalse(proof.setup_tls_eof(directory, spec))
                paths[stage].unlink()
        self.assertIsNone(review.original_cause(directory, spec['image'], spec))

    def test_exact_raw_patch_and_test_package(self):
        directory=self.root/'official'
        instance='task';change='code\r\nlines';package={'test_patch':'test\n'}
        location=directory/'logs/run_evaluation/candidate-AA/candidate-AA'/instance
        location.mkdir(parents=True)
        (location/'run_instance.log').write_text('log')
        (location/'patch.diff').write_text('test\ncode\nlines\n')
        (directory/'output_final').mkdir()
        (directory/'output_final'/(instance+'.json')).write_text(json.dumps(package))
        (directory/'candidate-AA').mkdir()
        preds=directory/'candidate-AA/preds.json'
        preds.write_text(json.dumps({instance:{'model_patch':change}}))
        (directory/'upstream.log').write_text('log')
        result=review.graded_inputs(directory,instance,package,change)
        self.assertEqual(set(result),{'task','preds','merged_patch','upstream_log','run_log'})
        (location/'patch.diff').write_text('code\n')
        with self.assertRaisesRegex(ValueError,'merged patch'):
            review.graded_inputs(directory,instance,package,change)
        preds.write_text(json.dumps({instance:{'model_patch':'other'}}))
        with self.assertRaisesRegex(ValueError,'prediction'):
            review.graded_inputs(directory,instance,package,change)

    def test_discover_holds_unknown_skips_original_and_completed_reviews(self):
        root=self.root/'run';root.mkdir()
        data=self.root/'dataset'; task=data/'verifier/task/task.json';task.parent.mkdir(parents=True)
        task.write_text(json.dumps({'image':'owner/image'}))
        jobs=[{'trial_id':k,'model':'workbuddy/glm-5.3-flash','product':'kiana','repeat':i}
              for i,k in enumerate(('scored','reviewed','known','unclassified'),1)]
        plan={'instance':'task','jobs':jobs}
        (root/'scored').mkdir();(root/'scored/scored.json').write_text('{}')
        old=root/'grading-reviews/reviewed/attempt-001';old.mkdir(parents=True);(old/'result.json').write_text('{}')
        for j in jobs[2:]:
            d=root/('grade-'+j['trial_id']);d.mkdir()
            (d/'upstream.log').write_text('docker.errors.APIError: 500 Server Error for images/create?fromImage=owner%2Fimage'
                                          if j['trial_id']=='known' else 'unexplained')
        with patch.object(review,'DATASET',data):
            found,unknown,closed=review.discover(root,plan)
            self.assertEqual(found,[('glm-5.3-flash','kiana',3,'registry_500')]);self.assertFalse(unknown or closed)
            (root/'report.json').write_text(json.dumps({'rows':[dict(j,status='infra_review') for j in jobs]}))
            _,unknown,closed=review.discover(root,plan)
            self.assertTrue(closed);self.assertEqual(unknown,[('unclassified','infra_review')])

    def test_image_alias_conflict_is_rejected_before_mutation(self):
        image=review.IMAGE_IDS['dvc']
        gold=self.root/'report.json';gold.write_text(json.dumps({'task':{'resolved':True}}))
        report={'report':str(gold),'sha256':hashlib.sha256(gold.read_bytes()).hexdigest()}
        (self.root/'run_instance.log').write_text('Environment image sweb.env.py.x86_64.abc123:latest found')
        plan={'instance':'task','controls':[report],'image':'actor'}
        base={'Id':image,'RootFS':{'Layers':['layer']},'Os':'linux','Architecture':'amd64','RepoDigests':['source@sha256:x']}
        with patch.object(review,'inspect_image',side_effect=[base,{'Id':'actor','RootFS':{'Layers':['layer','tool']}},
                                                              base,{'Id':'unrelated'}]):
            with self.assertRaisesRegex(ValueError,'different image'):
                review.image_registration('dvc',{'image':'source'},plan)


if __name__=='__main__':
    unittest.main()
