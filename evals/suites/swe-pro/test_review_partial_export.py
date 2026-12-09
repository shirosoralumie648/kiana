import os
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest

import review_partial_export as review


class PartialExportTests(unittest.TestCase):
    def test_requires_the_entire_nonempty_original_as_a_strict_prefix(self):
        with TemporaryDirectory() as tmp:
            root=Path(tmp)
            part=root/'partial'
            full=root/'full'
            part.write_bytes(b'a'*(1<<20)+b'b')
            full.write_bytes(part.read_bytes()+b'c')
            proof=review.prefix(part,full)
            self.assertEqual(proof['original_sha256'],review.ref(part)['sha256'])
            self.assertEqual(proof['full_sha256'],review.ref(full)['sha256'])
            self.assertEqual(proof['recovered_tail_bytes'],1)
            self.assertEqual(proof['full_prefix_sha256'],proof['original_sha256'])
            full.write_bytes(b'a'*(1<<20)+b'xc')
            with self.assertRaisesRegex(ValueError,'original bytes differ'):
                review.prefix(part,full)
            for same in (b'',b'whole'):
                part.write_bytes(same)
                full.write_bytes(same)
                with self.assertRaisesRegex(ValueError,'empty, as long as'):
                    review.prefix(part,full)

    def test_tree_detects_same_size_rewrites_and_link_targets_without_following(self):
        with TemporaryDirectory() as tmp:
            root=Path(tmp)/'workspace'
            root.mkdir()
            file=root/'file'
            file.write_bytes(b'left')
            target=root/'link'
            target.symlink_to('/absent-target')
            first=review.tree(root)
            stamp=file.stat()
            file.write_bytes(b'next')
            os.utime(file,ns=(stamp.st_atime_ns,stamp.st_mtime_ns))
            self.assertNotEqual(review.tree(root)['tree_sha256'],first['tree_sha256'])
            file.write_bytes(b'left')
            self.assertEqual(review.tree(root),first)
            target.unlink()
            target.symlink_to('/also-absent')
            self.assertNotEqual(review.tree(root)['tree_sha256'],first['tree_sha256'])


    def test_patch_application_oom_has_no_functional_score(self):
        events={'events':[{'action':'oom'}],'exit_code':137}
        status=review.unknown_grade({'exit_code':137},events,b'Killed git apply --binary',False)
        self.assertEqual(status['disposition'],'official_v2_oom_during_full_patch_application')
        self.assertIsNone(status['reward'])
        self.assertIsNone(status['passed'])
        self.assertEqual(review.unknown_grade({'exit_code':137},events,b'Killed the test',False)
                         ['disposition'],'official_v2_unscored')
        with self.assertRaisesRegex(ValueError,'return code differs'):
            review.unknown_grade({'exit_code':1},events,b'Killed git apply --binary',False)

    def test_retired_original_image_claim_requires_byte_exact_initial_identity(self):
        with TemporaryDirectory() as tmp:
            root=Path(tmp)
            claim=root/'image_ownership.json'
            values=dict(base='base-digest',base_preexisted=False,actor='actor-original',
                        pending_cleanup=['actor-original','base-digest'])
            review.emit(claim,values)
            pins=dict(images={'actor':{'original':'actor-original'},'official':{'original':'base-digest'}},
                      ownership_sha256=review.file_sha256(claim))
            for pending in (['base-digest'],[],['other'],['base-digest','actor-original']):
                claim.unlink()
                review.emit(claim,{**values,'pending_cleanup':pending})
                if pending in ([],['base-digest']):
                    self.assertEqual(review.ownership_evidence(root,pins)['initial_sha256'],pins['ownership_sha256'])
                else:
                    with self.assertRaisesRegex(ValueError,'image ownership differs'):
                        review.ownership_evidence(root,pins)
            claim.unlink()
            review.emit(claim,{**values,'base_preexisted':True,'pending_cleanup':[]})
            with self.assertRaisesRegex(ValueError,'image ownership differs'):
                review.ownership_evidence(root,pins)
