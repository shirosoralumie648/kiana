"""Single-cell engineering arms with the frozen session parser and fake process/grade I/O."""
import json
from pathlib import Path
import subprocess
import tempfile
from types import SimpleNamespace
import unittest

import register
import native_work as native
from arms import ARMS, DELEGATE, PLAIN, settings
from engineering_runner import run_cell
from harbor_snapshot import file_sha256, task_sha256


class EngineeringTests(unittest.TestCase):
    def setUp(self):
        temp=tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root=Path(temp.name)
        self.trace=self.root/"trace"
        self.trace.mkdir()
        self.project=self.root/"project"
        (self.project/"source").mkdir(parents=True)
        (self.project/"source/file.py").write_text("enabled = True\n")
        self.prompt="Implement the test-fixture feature."
        (self.project/"prompt.txt").write_text(self.prompt)
        fixture={"path":"project","tree_sha256":task_sha256(self.project/"source")}
        for name,key in (("prompt.txt","prompt"),("grader.py","grader"),("control.json","control"),("identity.json","identity")):
            p=self.project/name
            if not p.exists():
                p.write_text("{}")
            fixture[key+"_sha256"]=file_sha256(p)
        self.fixture=fixture
        self.cells=[dict(track="engineering",product="kiana",condition="delivery",arm=arm,trial_id=str(i),
                         result_dir=f"engineering/{i}",task="fixture",model="test/model") for i,arm in enumerate(ARMS["engineering"])]
        self.reg=dict(ledger={"trials":self.cells},fixtures={"engineering":{"fixture":fixture}},
                      image_id="sha256:fixed",network="internal",gateway="http://local",
                      actor_cli={"expected_sha256":"test-cli"},actor_effort="high",arms={a:settings(a) for a in ARMS["engineering"]},
                      helpers={"common_native_work_sha256":file_sha256(Path(native.__file__))},
                      wall_clock={"engineering":{"seconds":5400}},result_root="separate")
        self.seen=[]
        self.grade_result={"checks":[{"id":"replay","passed":True}],"passed":True}
        self.turn_error=None
        self.grade_error=None
        self.grade_input=[]
        def build(seed,output,product,model,image,url,limit,network,effort):
            self.assertEqual((seed,image,network,effort,limit),(self.project/"source","sha256:fixed","internal","high",5400))
            output.mkdir()
            trial=SimpleNamespace(extra_env={})
            def invoke(argv,stdin):
                self.assertIsNone(stdin)
                self.seen.append((list(argv),dict(trial.extra_env)))
                self.assertIsNotNone(trial.deadline)
                sid=argv[argv.index("--session-id")+1]
                def ack(result,n):
                    return {"type":"result","subtype":"success","session_id":sid,"result":result,"num_turns":n}
                if argv[-1].startswith("/work create "):
                    events=[ack("Created work 1 (Evaluation task A)",0)]
                else:
                    self.assertEqual(argv[-1],self.prompt)
                    if self.turn_error is not None:
                        raise self.turn_error
                    events=([ack("Active work: 1",0)]*2 if argv[-2]=="/work focus" else [])+[ack("done",1)]
                return SimpleNamespace(stdout=json.dumps(events),returncode=0)
            trial.client=native.NativeClient(product,model,invoke,effort)
            def grade(task):
                self.assertIsNone(trial.deadline)
                self.assertTrue((output.parent/"actor-outcome.json").is_file())
                self.grade_input.append(task)
                if self.grade_error is not None:
                    raise self.grade_error
                return self.grade_result
            trial.grade=grade
            return trial
        self.context=SimpleNamespace(native=native,registration=self.reg,data_root=self.root,trace_root=self.trace,binary_sha256="test-cli",
                image=self.reg["image_id"],network=self.reg["network"],base_url=self.reg["gateway"],trial_factory=build)

    def claimed(self,cell):
        p=self.root/self.reg["result_root"]/cell["result_dir"]
        p.mkdir(parents=True,exist_ok=True)
        (p/"dispatch.json").write_text(json.dumps(cell))
        return p

    def test_three_registered_arms_share_grader_have_separate_identities_and_native_work_attestation(self):
        for cell in self.cells:
            self.seen.clear()
            p=self.claimed(cell)
            r=run_cell(cell,self.fixture,self.context,p)
            self.assertEqual((r["status"],r["on_time_full"],r["checks_passed"],r["checks_total"]),("completed",True,1,1))
            self.assertEqual(r["grade_sha256"],file_sha256(Path(r["evidence"])))
            self.assertEqual(r["turn"]["work_id"],None if cell["arm"]==PLAIN else 1)
            self.assertGreaterEqual(r["actor_seconds"],0)
            self.assertGreaterEqual(r["grade_seconds"],0)
            actual=self.seen[-1][0]
            self.assertEqual("task" in actual[actual.index("--tools")+1].split(","),cell["arm"]==DELEGATE)
            journal=(p/"engineering-events.jsonl").read_text()
            self.assertNotIn(self.prompt,journal)
            self.assertEqual(sum(json.loads(ln)["state"]=="started" for ln in journal.splitlines()),len(self.seen))
            self.assertEqual(len(self.seen),1 if cell["arm"]==PLAIN else 2)
            with self.assertRaises(FileExistsError):
                run_cell(cell,self.fixture,self.context,p)
        self.assertEqual(self.grade_input,[self.project]*3)

    def test_timeout_retains_post_timeout_artifact_but_never_on_time(self):
        self.turn_error=subprocess.TimeoutExpired("kiana",5400)
        cell=self.cells[0]
        r=run_cell(cell,self.fixture,self.context,self.claimed(cell))
        self.assertEqual((r["status"],r["reward"],r["on_time_full"]),("agent_timeout",1,False))

    def test_protocol_exception_does_not_blame_product_and_keeps_available_grade(self):
        self.turn_error=native.NativeProtocolError("private details")
        cell=self.cells[0]
        r=run_cell(cell,self.fixture,self.context,self.claimed(cell))
        self.assertEqual((r["status"],r["reward"],r["on_time_full"]),("unclassified_error",1,None))
        self.assertNotIn("private details",json.dumps(r))

    def test_verifier_failure_keeps_actor_outcome(self):
        self.grade_error=RuntimeError("private detail")
        cell=self.cells[0]
        r=run_cell(cell,self.fixture,self.context,self.claimed(cell))
        self.assertEqual((r["actor_status"],r["status"],r["reward"]),("completed","unclassified_error",None))
        self.assertEqual(Path(r["evidence"]).name,"actor-outcome.json")

    def test_changed_inputs_and_prior_wire_are_rejected_before_invocation(self):
        cell=self.cells[0]
        p=self.claimed(cell)
        (self.trace/("kiana__"+cell["trial_id"])).mkdir()
        with self.assertRaisesRegex(ValueError,"trace"):
            run_cell(cell,self.fixture,self.context,p)
        (self.trace/("kiana__"+cell["trial_id"])).rmdir()
        (self.project/"prompt.txt").write_text("substituted")
        with self.assertRaisesRegex(ValueError,"input changed"):
            run_cell(cell,self.fixture,self.context,p)
        self.assertEqual(self.seen,[])

    def test_grader_inconsistent_summary_retains_raw_evidence_and_unknown_score(self):
        self.grade_result={"passed":True,"checks":[{"id":"required","passed":False}]}
        cell=self.cells[0]
        r=run_cell(cell,self.fixture,self.context,self.claimed(cell))
        self.assertEqual((r["actor_status"],r["status"],r["reward"],r["on_time_full"]),("completed","unclassified_error",None,None))
        self.assertEqual(json.loads(Path(r["evidence"]).read_bytes()),self.grade_result)

if __name__=="__main__":
    unittest.main()
