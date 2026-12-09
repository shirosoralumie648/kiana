"""Exported patch shape, edge cases and digest-bound reuse for SWE-Pro."""
import hashlib
import json
from pathlib import Path
import subprocess
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch

import swe_patch_structure as structure
import swe_results as swe


class PatchStructureTests(unittest.TestCase):
    def setUp(self):
        temp=TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root=Path(temp.name)
        self.path=self.root/'candidate.patch'
        repo=self.root/'repo'
        repo.mkdir()
        def git(*args):
            return subprocess.check_output(['git','-C',str(repo),*args],stderr=subprocess.DEVNULL)
        git('init','-q')
        (repo/'before.txt').write_text('seed\n')
        git('add','.')
        git('-c','user.name=fixture','-c','user.email=f@example.invalid','commit','-qm','base')
        (repo/'core.123').write_bytes(bytes(range(128))*40)
        (repo/'core.321').write_text('ordinary text file\n')
        (repo/'core.9.bak').write_bytes(bytes(range(128)))
        (repo/'sub').mkdir()
        (repo/'sub'/'core.77').write_bytes(bytes(range(128)))
        (repo/'z.txt').write_bytes(b'diff --git a/core.777 b/core.777\nnew file mode 100644\nGIT binary patch\n')
        git('add','-A')
        self.export=git('diff','--cached','--binary','--no-ext-diff','HEAD')
        self.path.write_bytes(self.export)
        self.header=b'diff --git a/core.123 b/core.123\n'
        self.start=self.export.index(self.header)
        self.end=self.export.index(b'\ndiff --git ',self.start)+1
        self.section=self.export[self.start:self.end]

    def test_real_git_diff_chunk_boundaries_exact_sections_and_fake_headers(self):
        for n in (1,2,11,19,1024,1<<20):
            sha,out=structure.scan(self.path,block_size=n)
            self.assertEqual(sha,hashlib.sha256(self.export).hexdigest())
            self.assertEqual(out['sections'],[dict(path='core.123',offset=self.start,bytes=self.end-self.start)])
            self.assertEqual(out['section_bytes'],len(self.section))
        quoted=self.section.replace(self.header,b'diff --git "a/core.123" "b/core.123"\n',1)
        self.path.write_bytes(quoted)
        self.assertEqual(structure.scan(self.path,3)[1]['section_bytes'],len(quoted))
        # An existing binary or a path rename never qualifies as an added root regular file.
        self.path.write_bytes(self.section.replace(b'new file mode 100644\n',b'',1))
        self.assertEqual(structure.scan(self.path)[1]['sections'],[])

    def test_truncated_framing_duplicate_paths_and_empty_patch(self):
        broken=(self.section[:-2],self.section.split(b'\n\nliteral 0\n')[0]+b'\n',
                self.section.replace(b'GIT binary patch\nliteral',b'GIT binary patch\nunknown',1),
                self.section.replace(b'index 000',b'index 111',1),self.section+self.section)
        for data in broken:
            self.path.write_bytes(data)
            self.assertEqual(structure.scan(self.path,5)[1]['state'],'unverified')
        self.path.write_bytes(b'')
        sha,out=structure.scan(self.path)
        self.assertTrue(structure.reusable(out,sha,0))
        self.assertEqual(out['sections'],[])

    def test_hash_once_then_reuse_only_matching_valid_structure(self):
        sha=hashlib.sha256(self.export).hexdigest()
        pin={'path':str(self.path),'sha256':sha,'bytes':len(self.export)}
        cache={}
        with patch.object(swe,'file_sha256',side_effect=AssertionError('second full read')):
            first=swe.patch_reference(self.path,pin,structures=cache,submitted_sha=sha)
        with patch.object(structure,'scan',side_effect=AssertionError('repeat structural scan')):
            second=swe.patch_reference(self.path,pin,structures=cache,submitted_sha=sha)
        self.assertEqual(first,second)
        result=first['root_core_binary_diff']
        self.assertFalse(structure.reusable({**result,'method':'wrong'},sha,len(self.export)))
        self.assertFalse(structure.reusable({**result,'section_bytes':0},sha,len(self.export)))
        self.assertFalse(structure.reusable(result,'0'*64,len(self.export)))
        self.assertFalse(structure.reusable(result,sha,len(self.export)+1))
        report={'selection':{'sha256':'selection'},'suite_protocol':{'sha256':'suite'},
                'tasks':[{'trials':[{'patch':pin,'root_core_binary_diff':result}]}]}
        dest=self.root/'report.json'
        dest.write_text(json.dumps(report))
        self.assertEqual(structure.previous_results(dest,'suite','selection'),cache)
        self.assertEqual(structure.previous_results(dest,'old','selection'),{})
        dest.write_text('truncated')
        self.assertEqual(structure.previous_results(dest,'suite','selection'),{})

    def test_denominators_include_unverified_and_ungraded_patches(self):
        sha,score=structure.scan(self.path)
        cell={'model':swe.MODELS[0],'product':'codex','patch':{'sha256':sha,'bytes':len(self.export)},
              'grade':{'full':True},'root_core_binary_diff':score}
        rows=[cell,{**cell,'grade':None},{**cell,'root_core_binary_diff':{'state':'unverified'}},
              {**cell,'patch':None,'root_core_binary_diff':{'state':'unarchived'}}]
        g=next(g for g in swe.core_binary_groups(rows) if g['planned'])
        self.assertEqual((g['planned'],g['archived'],g['structure_verified'],g['no_verified_archive'],
                          g['archived_structure_unknown'],g['matching_patches'],g['matching_full'],g['matching_graded'],
                          g['section_bytes']),(4,3,2,1,1,2,1,1,2*len(self.section)))
        self.assertEqual(swe.core_binary_md({},swe.PRODUCTS),[])
