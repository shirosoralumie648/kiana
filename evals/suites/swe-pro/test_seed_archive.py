"""Offline SWE-Pro checkout regression tests against a real Git archive and synthetic invalid members."""
import io
import os
from pathlib import Path
import stat
import subprocess
import sys
import tarfile
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parent))
from run_matrix import seed_from_git_archive


class SeedArchiveTests(unittest.TestCase):
    def setUp(self):
        self.temp = TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name)
        self.archive = self.root/'archive.tar'
        self.seed = self.root/'seed'

    def test_git_tree_preserves_dangling_symlink_and_executable_modes(self):
        project = self.root/'project'
        directory = project/'openlibrary/templates/type/work'
        directory.mkdir(parents=True)
        target = '../../../../../edition/view.html'
        (directory/'view.html').symlink_to(target)
        (project/'plain').write_bytes(b'unchanged bytes\x00\n')
        (project/'script').write_text('#!/bin/sh\nexit 0\n')
        (project/'script').chmod(0o755)
        unusual = 'name with a tab\tand newline\n'
        (project/unusual).symlink_to('/nonexistent-archive-fixture/example')
        env = {'PATH': os.defpath, 'GIT_CONFIG_GLOBAL': os.devnull, 'GIT_CONFIG_NOSYSTEM': '1'}
        git = ['git','-C',str(project),'-c','user.name=Test','-c','user.email=test@example.invalid']
        for cmd in (['init','-q','--template='],['add','.'],['commit','-qm','source']):
            subprocess.run(git+cmd,env=env,check=True)
        with self.archive.open('wb') as stream:
            subprocess.run(git+['archive','--format=tar','HEAD'],env=env,stdout=stream,check=True)
        original_tree = subprocess.check_output(git+['ls-tree','-rz','HEAD'],env=env)

        actual_run = subprocess.run
        checked = []
        def audit_add(cmd, *args, **kwargs):
            if cmd[0]=='git' and 'add' in cmd:
                self.assertFalse(any(p.is_symlink() for p in self.seed.rglob('*')))
                checked.append(cmd)
            return actual_run(cmd,*args,**kwargs)
        with patch.object(subprocess,'run',side_effect=audit_add):
            seed_from_git_archive(self.archive,self.seed)
        self.assertEqual(len(checked),1)
        self.assertEqual(subprocess.check_output(['git','-C',self.seed,'ls-tree','-rz','HEAD'],env=env),original_tree)
        self.assertEqual(os.readlink(self.seed/'openlibrary/templates/type/work/view.html'),target)
        self.assertEqual(os.readlink(self.seed/unusual),'/nonexistent-archive-fixture/example')
        self.assertEqual(self.seed.joinpath('plain').read_bytes(),b'unchanged bytes\x00\n')
        self.assertEqual(stat.S_IMODE((self.seed/'script').stat().st_mode),0o755)
        self.assertEqual(stat.S_IMODE((self.seed/'plain').stat().st_mode),0o644)
        self.assertEqual(subprocess.check_output(['git','-C',self.seed,'status','--porcelain'],env=env), b'')

    def make(self, entries):
        with tarfile.open(self.archive,'w') as t:
            for name,kind in entries:
                info = tarfile.TarInfo(name)
                info.type = kind
                if kind in (tarfile.LNKTYPE,tarfile.SYMTYPE):
                    info.linkname = 'unused-target'
                if kind == tarfile.REGTYPE:
                    info.size = 1
                    t.addfile(info,io.BytesIO(b'x'))
                else:
                    t.addfile(info)

    def test_non_directory_parent_rejected_in_both_archive_orders(self):
        pair = [('alias',tarfile.SYMTYPE),('alias/example.py',tarfile.REGTYPE)]
        for index,entries in enumerate((pair,list(reversed(pair)))):
            with self.subTest(index=index):
                self.make(entries)
                out=self.root/f'out{index}'
                with self.assertRaisesRegex(ValueError,'non-directory as a parent'):
                    seed_from_git_archive(self.archive,out)
                self.assertEqual(list(out.iterdir()),[])

    def test_non_git_members_or_ambiguous_paths_never_reach_the_worktree(self):
        cases = [[('pipe',tarfile.FIFOTYPE)], [('hard',tarfile.LNKTYPE)], [('device',tarfile.CHRTYPE)],
                 [('alias/../item',tarfile.REGTYPE)], [('repo/.git/config',tarfile.REGTYPE)],
                 [('same',tarfile.REGTYPE),('same',tarfile.REGTYPE)]]
        for index,entries in enumerate(cases):
            with self.subTest(entries=entries):
                self.make([('safe',tarfile.REGTYPE),*entries])
                out=self.root/f'out{index}'
                with self.assertRaisesRegex(ValueError,'invalid Git archive member'):
                    seed_from_git_archive(self.archive,out)
                self.assertEqual(list(out.iterdir()),[])

    def test_stage_must_be_new(self):
        self.make([('f',tarfile.REGTYPE)])
        self.seed.mkdir()
        (self.seed/'keep').write_text('previous seed')
        with self.assertRaises(FileExistsError):
            seed_from_git_archive(self.archive,self.seed)
        self.assertEqual((self.seed/'keep').read_text(),'previous seed')

    def test_empty_template_supports_image_local_node_dependencies(self):
        self.make([('index.js',tarfile.REGTYPE)])
        seed_from_git_archive(self.archive,self.seed)
        (self.seed/'node_modules').symlink_to('/node_modules')
        with (self.seed/'.git/info/exclude').open('a') as exclude:
            exclude.write('\n/node_modules\n')
        self.assertEqual(subprocess.check_output(['git','-C',self.seed,'status','--porcelain']),b'')


if __name__ == '__main__':
    unittest.main()
