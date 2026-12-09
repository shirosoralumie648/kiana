"""Exercise admission and the real three verifier entry points without starting Docker."""
from pathlib import Path
import hashlib
import json
import subprocess
from tempfile import TemporaryDirectory
from types import SimpleNamespace
import unittest
from unittest.mock import patch

import controls
import public_verifier as public
import recover_queue
import run_suite as suite
import run_matrix
from eval_manifest import generate_plan

KEY="instance_NodeBB__NodeBB-00c70ce7b0541cfc94afe567921d7668cdc8f4ac-vnan"
IMAGE="ghcr.io/scaleapi/swe-bench_pro-v2@sha256:"+"a"*64


def put(path,data):
    path.parent.mkdir(parents=True,exist_ok=True)
    path.write_text(json.dumps(data))


class PublicTests(unittest.TestCase):
    def setUp(self):
        tmp=TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root=Path(tmp.name)/"suite-v1"
        self.short=hashlib.sha256(KEY.encode()).hexdigest()[:16]
        self.work=self.root/"tasks"/self.short
        self.work.mkdir(parents=True)
        self.matrix=self.work/(self.root.name+"-"+self.short)
        self.source=Path(tmp.name)/"source/v2"
        self.task=self.source/"tasks"/KEY
        self.task.mkdir(parents=True)
        self.toml=self.task/"task.toml"
        self.toml.write_text('[task]\nname="swebench-pro/'+KEY+'"\n[verifier]\nnetwork_mode="public"\n[agent]\nnetwork_mode="no-network"\n')
        (self.source/"SHA256SUMS").write_text(public.digest(self.toml)+"  "+self.toml.relative_to(self.source).as_posix()+"\n")
        self.row=dict(id=KEY,task_tree="t",split="formal")
        self.selected={"tasks":[self.row],"revision":"r","source_checksums_sha256":public.digest(self.source/"SHA256SUMS")}
        self.trace=self.root/"trace"
        self.trace.mkdir()
        self.plan=generate_plan(dict(run_id=self.root.name,products=suite.PRODUCTS,suites=[dict(suite='swe-pro-v2-formal',
            tasks=[KEY],conditions=suite.MODELS,repeats=1)]))
        self.suite={"plan":self.plan,"source":"r","images":{KEY:IMAGE.split("@")[1]},"network":"private-test",
                    "external_matrices":{}}
        put(self.root/"protocol.json",self.suite)
        original=public.json_file
        selected=self.selected
        self.addCleanup(patch.stopall)
        patch.object(public,"json_file",side_effect=lambda p:selected if p==Path(public.__file__).with_name("selection.json") else original(p)).start()
        put(self.task/"tests/config.json",dict(fail_to_pass='["repair"]',pass_to_pass='["maintain"]'))
        self.prior=self.work/"controls/attempt-001"
        self.prior.mkdir(parents=True)

    def register(self):
        public.register(self.work,self.row,IMAGE,self.matrix,self.task,self.trace)
        return public.read_registration(self.work,KEY,IMAGE)

    def pair(self,reg,sha):
        folder=Path(reg["controls"])
        for kind,reward in (("oracle","1"),("nop","0")):
            dest=folder/kind
            dest.mkdir(parents=True)
            tests=[{"name":"maintain","status":"PASSED"},{"name":"repair","status":"PASSED" if kind=="oracle" else "FAILED"}]
            for name in public.RAW:
                data={"output.json":json.dumps(dict(tests=tests)),"reward.txt":reward+"\n"}.get(name,"fixture")
                (dest/name).write_text(data)
            put(dest/"result.json",dict(control=kind,reward=reward,verified=True,consistent=True,
                verifier_registration_sha256=sha,task=KEY,image=IMAGE,verifier_protocol=public.PUBLIC_VERIFIER,
                required=2,passed=2 if kind=="oracle" else 1,exit_code=0 if kind=="oracle" else 1,
                artifacts_sha256={n:public.digest(dest/n) for n in public.RAW}))
            put(dest/"invocation.json",dict(task=KEY,image=IMAGE,kind=kind,verifier_protocol=public.PUBLIC_VERIFIER,
                verifier_registration_sha256=sha,argv=controls.verifier_command(self.task,IMAGE,kind,None,public.PUBLIC_VERIFIER)))
        return folder

    def test_registration_rejects_trace_and_matrix_then_binds_six_original_ids(self):
        self.matrix.mkdir()
        put(self.matrix/"protocol.json",{})
        with self.assertRaisesRegex(ValueError,"already started"):
            self.register()
        (self.matrix/"protocol.json").unlink()
        t=self.plan["trials"][0]
        trace=self.trace/(t["product"]+"__"+public.trial_id(self.matrix.name,t))
        trace.mkdir()
        with self.assertRaisesRegex(ValueError,"prior candidate"):
            self.register()
        trace.rmdir()
        reg,sha=self.register()
        self.assertEqual(reg["master_trial_ids"],[r["trial_id"] for r in self.plan["trials"]])
        self.assertEqual(len(set(reg["native_trial_ids"])),6)
        self.assertEqual(Path(reg["controls"]),self.work/"controls/attempt-002")
        self.assertEqual(self.register(),(reg,sha))
        self.toml.write_text(self.toml.read_text().replace('network_mode="public"','network_mode="no-network"'))
        with self.assertRaisesRegex(ValueError,"no public"):
            public.read_registration(self.work,KEY,IMAGE)

    def test_public_pair_requires_registered_fresh_location_two_matching_receipts_and_raw_tests(self):
        reg,sha=self.register()
        with self.assertRaises(FileNotFoundError):
            public.validated_pair(self.work,KEY,IMAGE)
        folder=self.pair(reg,sha)
        path,records,observed=public.validated_pair(self.work,KEY,IMAGE)
        self.assertEqual((path,observed),(folder,sha))
        self.assertEqual(controls.controls_verifier(records),public.PUBLIC_VERIFIER)
        self.assertFalse(suite.verified_pair(folder,KEY,IMAGE))
        nop=folder/"nop/result.json"
        initial=nop.read_bytes()
        for changes in ({"verifier_registration_sha256":"forged"},{"verifier_protocol":controls.CURRENT_VERIFIER},
                        {"verified":False},{"passed":0}):
            put(nop,{**json.loads(initial),**changes})
            with self.assertRaises(ValueError):
                public.validated_pair(self.work,KEY,IMAGE)
        nop.write_bytes(initial)
        (folder/"oracle/output.json").write_text("{}")
        with self.assertRaisesRegex(ValueError,"artifacts changed"):
            public.validated_pair(self.work,KEY,IMAGE)

    def test_public_verifier_command_keeps_actor_and_host_resources_out(self):
        reg,sha=self.register()
        for kind in ("oracle","nop","patch"):
            argv=controls.verifier_command(self.task,IMAGE,kind,self.root/"candidate.patch" if kind=="patch" else None,public.PUBLIC_VERIFIER)
            self.assertEqual(argv[argv.index("--network")+1],"bridge")
            self.assertEqual((argv[argv.index("--cpus")+1],argv[argv.index("--memory")+1]),("1","4g"))
            self.assertFalse(set(argv)&{"--env","-e","--env-file","--privileged","--publish","--network=host"})
            self.assertTrue(all("readonly" in argv[i+1] for i,flag in enumerate(argv) if flag=="--mount"))
        candidate=self.matrix/reg["native_trial_ids"][0]/"candidate.patch"
        with patch.object(controls.subprocess,"check_output") as docker:
            with self.assertRaisesRegex(ValueError,"requires a registered"):
                run_matrix.replay(self.task,IMAGE,candidate,candidate.parent/"grade",5,public.PUBLIC_VERIFIER)
            with self.assertRaises(FileNotFoundError):
                run_matrix.replay(self.task,IMAGE,candidate,candidate.parent/"grade",5,public.PUBLIC_VERIFIER,registration=self.work)
            with self.assertRaisesRegex(ValueError,"outside its registered"):
                controls.run_control(self.task,IMAGE,"nop",self.prior/"nop",5,registration=self.work)
            docker.assert_not_called()
        args=SimpleNamespace(only_task=None,retry_controls=True,verifier_profile="upstream-public")
        with self.assertRaisesRegex(ValueError,"only-task"):
            suite.schedule(args)

    def test_recovery_and_scheduler_ignore_external_or_old_controls(self):
        reg,sha=self.register()
        task=dict(row=self.row,work=self.work,matrix=self.matrix,image=IMAGE)
        self.assertEqual(recover_queue.control_admission(task,"control_review",None),"backfill")
        folder=self.pair(reg,sha)
        self.assertEqual(recover_queue.control_admission(task,"control_review",None),"backfill")
        (folder/"nop/result.json").unlink()
        self.assertEqual(recover_queue.control_admission(task,"control_review",None),"control_review")
        args=SimpleNamespace(network="private-test",reuse_controls=[self.prior],retry_controls=True)
        with patch.object(suite,"claim_images",return_value={}),patch.object(suite,"retire",return_value=[]), \
                patch.object(suite,"run_control") as control,patch.object(suite,"image_info") as image:
            result=suite.execute(self.row,IMAGE,{},self.work,self.matrix,"tag",args)
        self.assertEqual((result["status"],result["evidence"]),("control_review",str(folder)))
        control.assert_not_called()
        image.assert_not_called()

    def test_clean_controls_and_patch_replay_have_identical_registered_host_profile(self):
        reg,sha=self.register()
        current={}
        commands=[]
        def create(argv,**options):
            commands.append(list(argv))
            return "fixture"
        def docker(argv,**options):
            if argv[1]=="start":
                options["stdout"].write(f"Required tests: 2\nRequired tests that passed: {current['passed']}\n".encode())
                return subprocess.CompletedProcess(argv,0 if current["passed"]==2 else 1)
            return subprocess.CompletedProcess(argv,0)
        def collect(cid,target):
            tests=[dict(name="maintain",status="PASSED"),dict(name="repair",status="PASSED" if current["passed"]==2 else "FAILED")]
            for name in public.RAW:
                (target/name).write_text({"output.json":json.dumps({"tests":tests}),
                                         "reward.txt":str(int(current["passed"]==2))}.get(name,"fixture"))
            return {n:public.digest(target/n) for n in public.RAW}
        fresh=Path(reg["controls"])
        known=self.matrix/reg["native_trial_ids"][0]
        known.mkdir(parents=True)
        candidate=known/"candidate.patch"
        candidate.write_bytes(b"fixture")
        with patch.object(controls.subprocess,"check_output",side_effect=create), \
                patch.object(controls.subprocess,"run",side_effect=docker), \
                patch.object(controls,"collect_verifier_files",side_effect=collect):
            for kind,k in (("oracle",2),("nop",1)):
                current["passed"]=k
                self.assertTrue(controls.run_control(self.task,IMAGE,kind,fresh/kind,5,registration=self.work))
            current["passed"]=2
            self.assertEqual(run_matrix.replay(self.task,IMAGE,candidate,known/"grade",5,public.PUBLIC_VERIFIER,
                                               registration=self.work),1)
        for folder in (fresh/"oracle",fresh/"nop",known/"grade"):
            for filename in ("invocation.json","result.json"):
                doc=json.loads((folder/filename).read_bytes())
                self.assertEqual((doc["verifier_protocol"],doc["verifier_registration_sha256"]),(public.PUBLIC_VERIFIER,sha))
        self.assertTrue(all(cmd[cmd.index("--network")+1]=="bridge" for cmd in commands))
        self.assertEqual(len(commands),3)


if __name__=="__main__":
    unittest.main()
