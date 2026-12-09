import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest
from unittest.mock import patch

import review_nodebb_retained as review


class RetainedWorkspace(unittest.TestCase):
    def setUp(self):
        temp=tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root=Path(temp.name)

    def test_readonly_patch_uses_trusted_seed_ignoring_actor_git_index_and_head(self):
        seed=self.root/'seed'
        seed.mkdir()
        def git(root,*args):
            return subprocess.check_output(['git','-c','user.name=example','-c','user.email=e@example.invalid',
                                           '-C',str(root),*args]).strip()
        git(seed,'init','-q')
        (seed/'a').write_text('base\n')
        git(seed,'add','.')
        git(seed,'commit','-qm','seed')
        actor=self.root/'actor'
        shutil.copytree(seed,actor)
        (actor/'a').write_text('delivered\n')
        git(actor,'add','-A')
        git(actor,'commit','-qm','actor commit')
        (actor/'new').write_bytes(b'\x00binary')
        base_index=(seed/'.git/index').read_bytes()
        actor_index=(actor/'.git/index').read_bytes()
        sha=review.digest(seed/'.git/config')
        with patch.object(review,'SEED_CONFIG',sha):
            data,changed=review.extract(seed,actor,git(seed,'rev-parse','HEAD').decode())
            self.assertEqual(changed,['a','new'])
            self.assertIn(b'+delivered',data)
            self.assertIn(b'GIT binary patch',data)
            with self.assertRaisesRegex(ValueError,'seed commit'):
                review.extract(seed,actor,'0'*40)
        self.assertEqual(base_index,(seed/'.git/index').read_bytes())
        self.assertEqual(actor_index,(actor/'.git/index').read_bytes())

    def test_three_valued_delivery_and_complete_official_labels(self):
        self.assertIsNone(review.ORIGINAL['on_time'])
        self.assertIsNone(review.ORIGINAL['reward'])
        self.assertIsNone(review.ORIGINAL['submitted_at_unix'])
        task=self.root/'task';(task/'tests').mkdir(parents=True)
        (task/'tests/config.json').write_text(json.dumps({'fail_to_pass':['A','B'],'pass_to_pass':[]}))
        grade=self.root/'grade';grade.mkdir()
        for f in review.public_verifier.RAW:(grade/f).write_text('')
        (grade/'output.json').write_text(json.dumps({'tests':[{'name':'A','status':'PASSED'},{'name':'B','status':'FAILED'}]}))
        (grade/'reward.txt').write_text('0\n')
        (grade/'verifier.log').write_text('Required tests: 2\nRequired tests that passed: 1\n')
        refs={f:review.digest(grade/f) for f in review.public_verifier.RAW}
        score=review.outcome(grade,task,1,refs)
        self.assertEqual((score['reward'],score['passed'],score['required']),(0,1,2))
        self.assertEqual(score['passed_labels'],['A'])
        with self.assertRaisesRegex(ValueError,'inconsistent'):
            review.outcome(grade,task,0,refs)
        (grade/'output.json').write_text('{}')
        with self.assertRaisesRegex(ValueError,'incomplete or changed'):
            review.outcome(grade,task,1,refs)

    def test_grade_refuses_missing_official_image_before_creating_verifier(self):
        from contextlib import nullcontext
        from types import SimpleNamespace
        with (patch.object(review,'validate_snapshot',return_value=self.root),patch.object(review,'sufficient_space',return_value=True),
              patch('run_suite.task_dispatch',return_value=nullcontext()),
              patch.object(review.subprocess,'run',return_value=SimpleNamespace(returncode=1,stderr='No such image: official')) as proc,
              patch.object(review,'grade_one') as verifier):
            with self.assertRaisesRegex(ValueError,'no verified local cache'):
                review.grade(self.root)
            verifier.assert_not_called()
            self.assertEqual(proc.call_args.args[0][:3],['docker','image','inspect'])

    def test_cache_is_inside_resource_gate_and_retires_only_new_reference(self):
        from types import SimpleNamespace
        meta={'image_digest':review.IMAGE.split('@')[1],'compressed_layer_bytes':978630918}
        image_id='sha256:'+'a'*64
        image={'image_id':image_id,'repo_digests':[review.IMAGE],'platform':'linux/amd64'}
        cache=self.root/'oci';cache.mkdir()
        with (patch.object(review,'sufficient_space',return_value=True) as disk,
              patch.object(review,'inspect_image',side_effect=[None,image,image,None]),
              patch.object(review.cache_import,'consume',return_value=True) as consume,
              patch.object(review.subprocess,'run',return_value=SimpleNamespace(returncode=0,stdout='')) as docker):
            with review.verifier_image(self.root,cache):
                self.assertEqual(consume.call_args.args[:1],(cache,))
                acquisition=consume.call_args.args[1]
                self.assertTrue(acquisition.is_relative_to(self.root/'image-attempts'))
                self.assertEqual(consume.call_args.args[2:],(review.TASK,review.IMAGE,meta,7200))
                self.assertTrue((acquisition/'admission.json').exists())
                self.assertFalse((acquisition/'finish.json').exists())
            disk.assert_called_once_with(self.root,4*978630918)
            self.assertEqual(docker.call_args.args[0],['docker','image','rm',review.IMAGE])
            self.assertEqual(review.read(acquisition/'finish.json')['reference_disposition'],'retired_exact_imported_reference')

    def test_insufficient_space_and_uncertain_ref_never_remove_or_load(self):
        from types import SimpleNamespace
        with (patch.object(review,'sufficient_space',return_value=False),patch.object(review,'inspect_image',return_value=None),
              patch.object(review.cache_import,'consume') as consume,patch.object(review.subprocess,'run') as docker):
            with self.assertRaisesRegex(ValueError,'disk gate'):
                with review.verifier_image(self.root,self.root):
                    self.fail('disk admission should fail')
            docker.assert_not_called()
            consume.assert_not_called()
        image={'image_id':'sha256:'+'a'*64,'repo_digests':[review.IMAGE],'platform':'linux/amd64'}
        with (patch.object(review,'inspect_image',return_value=image),patch.object(review.subprocess,'run',return_value=SimpleNamespace(
              returncode=0,stdout='still_using_image')) as docker):
            self.assertEqual(review.retire_import(image),'retained_container_use_or_unknown')
            self.assertEqual(docker.call_count,1)
        with patch.object(review,'inspect_image',return_value={**image,'image_id':'sha256:'+'b'*64}),patch.object(review.subprocess,'run') as docker:
            self.assertEqual(review.retire_import(image),'retained_changed_or_shared_image_identity')
            docker.assert_not_called()

    def test_preexisting_digest_skips_load_and_retirement(self):
        image={'image_id':'sha256:'+'a'*64,'repo_digests':[review.IMAGE],'platform':'linux/amd64'}
        with (patch.object(review,'sufficient_space',return_value=True) as disk,patch.object(review,'inspect_image',return_value=image),
              patch.object(review.cache_import,'consume') as consume,patch.object(review,'retire_import') as retire):
            with review.verifier_image(self.root,None):
                pass
            disk.assert_called_once_with(self.root,0)
            consume.assert_not_called()
            retire.assert_not_called()

    def test_uncertain_trace_separate_from_original_submission(self):
        tid='abc'
        with patch.object(review,'WIRE',self.root):
            d=self.root/('kiana__'+tid);d.mkdir()
            (d/'turn-0001.meta.json').write_text(json.dumps({'trial_id':d.name,'turn':1,'status_code':200,'timestamp_unix':99}))
            for n in (1,2):(d/f'turn-{n:04d}.req.json').write_text('not needed')
            info=review.wire('kiana',tid)
            self.assertEqual(info['pending_request_stems'],['turn-0002'])
            self.assertIsNone(info['provider_outage_causality'])
            self.assertIsNone(review.ORIGINAL['submitted_at_unix'])


if __name__=='__main__':
    unittest.main()
