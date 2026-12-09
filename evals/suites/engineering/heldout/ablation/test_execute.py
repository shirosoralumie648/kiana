"""Offline tests for sealed primary evidence, independent IDs and at-most-once dispatch."""
import copy
import json
from pathlib import Path
import tempfile
from types import SimpleNamespace
import unittest
from unittest.mock import Mock, patch

import execute
import primary_gate as gate


def put(path,data):
    path.parent.mkdir(parents=True,exist_ok=True)
    path.write_text(json.dumps(data))
    return {"path":str(path),"sha256":gate.sha(path)}


class PrimarySealTests(unittest.TestCase):
    def setUp(self):
        temp=tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root=Path(temp.name)
        self.seal=self.root/"seal.json"
        self.ledger=self.root/"immutable.json"
        manifest=put(self.root/"plan.json",{"images":{"task":"sha256:"+"f"*64}})
        receipt=put(self.root/"completed.json",{"status":"completed"})
        trials=[]
        for track,count in gate.EXPECTED.items():
            for i in range(count):
                trials.append(dict(track=track,trial_id=track+str(i),task="task",model="model",product="kiana",
                              repeat=1,condition="single",status="passed",manifest=manifest["path"],artifacts={"receipt":receipt}))
        self.primary={"trials":trials,"total":{"planned":900},"plans":{manifest["path"]:manifest["sha256"]},
                      "read_finished_utc":"2020-01-01T00:00:01Z"}

    def seal_report(self,*,exclusions=(),archive=None):
        ref=put(self.ledger,self.primary if archive is None else archive)
        put(self.seal,{"schema":1,"status":"sealed","sealed_at":"2020-01-01T00:00:03Z",
                       "ledger":{"path":self.ledger.name,"sha256":ref["sha256"]},"exclusions":list(exclusions)})

    def review(self,pair=(0,0)):
        row=self.primary["trials"][0]
        row.update(status="control_invalid",artifacts={})
        for kind,value,expected in zip(("oracle","nop"),pair,(1,0)):
            raw=dict(task=row["task"],control=kind,reward=str(value),verified=value==expected,
                     image=gate.formal_report.REGISTRY+"@sha256:"+"f"*64,required=2,passed=value*2,exit_code=0 if value else 1)
            row["artifacts"][kind]=put(self.root/"controls"/kind/"result.json",raw)
        decision=dict(schema=1,decision="technically_excluded",reviewer="test technical reviewer",rationale="test fixture",
                     reviewed_at="2020-01-01T00:00:02Z",trial_ids=[row["trial_id"]],track="swe",task="task",
                     controls=row["artifacts"].copy())
        return put(self.root/"review.json",decision)

    def test_all_original_ids_including_terminal_unknown_can_seal(self):
        self.primary["trials"][0]["status"]="unverified"
        self.seal_report()
        got=gate.validate(self.seal,self.primary)
        self.assertEqual(got["cells"],900)
        self.assertEqual(got["dispositions"],{"passed":899,"unverified":1})
        self.assertEqual(got["ledger_sha256"],gate.sha(self.ledger))

    def test_missing_duplicate_and_unresolved_do_not_seal(self):
        for status in ("running","overdue","awaiting_grade","missing","stale","control_invalid","control_review","started_unconfirmed"):
            with self.subTest(status=status):
                self.primary["trials"][0]["status"]=status
                self.seal_report()
                with self.assertRaisesRegex(ValueError,"unresolved"):
                    gate.validate(self.seal,self.primary)
        snapshot=copy.deepcopy(self.primary)
        snapshot["trials"][0]["trial_id"]=snapshot["trials"][1]["trial_id"]
        self.seal_report(archive=snapshot)
        with self.assertRaisesRegex(ValueError,"duplicate"):
            gate.validate(self.seal,self.primary)

    def test_source_divergence_or_terminal_claim_on_running_raw_receipt_rejected(self):
        self.seal_report()
        self.primary["trials"][0]["status"]="failed"
        with self.assertRaisesRegex(ValueError,"identity changed"):
            gate.validate(self.seal,self.primary)
        self.primary["trials"][0].update(status="unverified",artifacts={"receipt":put(self.root/"active.json",{"status":"running"})})
        self.seal_report()
        with self.assertRaisesRegex(ValueError,"receipt is not terminal"):
            gate.validate(self.seal,self.primary)
        self.ledger.write_text("[]")
        with self.assertRaisesRegex(ValueError,"digest mismatch"):
            gate.validate(self.seal,self.primary)

    def test_technically_reviewed_original_controls_can_close_a_cell(self):
        review=self.review()
        self.seal_report(exclusions=[review])
        self.assertEqual(gate.validate(self.seal,self.primary)["dispositions"],{"technically_excluded":1,"passed":899})
        self.seal_report(exclusions=[review,review])
        with self.assertRaisesRegex(ValueError,"duplicate"):
            gate.validate(self.seal,self.primary)

    def test_no_generic_waiver_or_valid_controls_or_cross_attempt(self):
        review=self.review((1,0))
        self.seal_report(exclusions=[review])
        with self.assertRaisesRegex(ValueError,"allow scoring"):
            gate.validate(self.seal,self.primary)
        ref=self.review()
        rec=json.loads(Path(ref["path"]).read_bytes())
        other=put(self.root/"other"/"oracle"/"result.json",json.loads(Path(rec["controls"]["oracle"]["path"]).read_bytes()))
        rec["controls"]["oracle"]=other
        self.seal_report(exclusions=[put(self.root/"review.json",rec)])
        with self.assertRaisesRegex(ValueError,"outside"):
            gate.validate(self.seal,self.primary)
        self.primary["trials"][0]["artifacts"]["oracle"]=other
        self.seal_report(exclusions=[put(self.root/"review.json",rec)])
        with self.assertRaisesRegex(ValueError,"different control attempts"):
            gate.validate(self.seal,self.primary)

    def test_verified_seal_opens_separate_protocol_only_once_with_fake_actor(self):
        self.seal_report()
        context=SimpleNamespace(trace_root=self.root/"wire",registration={"ledger":{"trials":[
            dict(track="engineering",task="fixture",trial_id="new-id",result_dir="engineering/new-id",primary_trial_id="swe0")
        ]},"fixtures":{"engineering":{"fixture":{}}}})
        context.trace_root.mkdir()
        input_file=self.root/"offline.py"
        input_file.write_text("# offline fixture")
        fake_env=self.root/"offline.env"
        fake_env.write_text("ANTHROPIC_AUTH_TOKEN=offline-fixture\n")
        args=SimpleNamespace(data_root=self.root,track=None,binary=input_file,execute=True,primary_seal=self.seal,
                             env_file=fake_env,limit=None)
        with (patch.dict(execute.os.environ,{},clear=False),
              patch.object(execute,"inputs",return_value=context),
              patch.object(execute,"authoritative",return_value=self.primary),
              patch.object(execute.seal_formal,"public_matrices",return_value=({gate.formal_report.DVC:{},gate.formal_report.DASK:{}},[])),
              patch.object(execute,"runtime_preflight",return_value={"image":"test-only"}),
              patch.object(execute,"runtime_sources",return_value={"tools/offline.py":input_file}),
              patch.object(execute,"run_engineering",return_value={"status":"unclassified_error","reward":None}) as handler,
              patch("observation.collect",return_value={"protocol_status":"unverified"})):
            result=execute.run(args)
            self.assertTrue(result["seal_valid"])
            self.assertEqual(result["dispatch"],{"started":1,"new_terminal":1})
            registered=self.root/execute.register.RESULTS
            protocol=json.loads((registered/"execution-protocol.json").read_bytes())
            self.assertEqual(protocol["registration_sha256"],execute.PIN)
            self.assertEqual(protocol["primary"]["seal_sha256"],gate.sha(self.seal))
            self.assertEqual((registered/"execution-code/tools/offline.py").read_bytes(),input_file.read_bytes())
            self.assertEqual(execute.run(args)["dispatch"],{"existing_terminal":1})
            input_file.write_text("# changed")
            with self.assertRaisesRegex(ValueError,"frozen execution"):
                execute.run(args)
            handler.assert_called_once()

    def test_legacy_seal_waits_for_both_public_official_final_matrices(self):
        self.seal_report()
        with patch.object(execute.seal_formal,"public_matrices",return_value=({},[gate.formal_report.DASK])):
            with self.assertRaisesRegex(ValueError,"both original public engineering matrices"):
                execute.validated_seal(self.seal,self.primary)

    def test_new_public_refs_invoke_publisher_reverification(self):
        self.seal_report()
        record=json.loads(self.seal.read_bytes())
        record["public_matrices"]={}
        put(self.seal,record)
        with patch.object(execute.seal_formal,"verify",side_effect=ValueError("incomplete public matrices")) as verifier:
            with self.assertRaisesRegex(ValueError,"incomplete public matrices"):
                execute.validated_seal(self.seal,self.primary)
            verifier.assert_called_once_with(self.seal.parent,self.primary)


class DispatchTests(unittest.TestCase):
    def setUp(self):
        temp=tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.base=Path(temp.name)
        self.root=self.base/"results"
        self.root.mkdir()
        self.trace=self.base/"wire"
        self.trace.mkdir()
        self.cells=[dict(track="engineering",trial_id=id_,result_dir="engineering/"+id_,
                         primary_trial_id=group,task="fixture",arm_position=n)
                    for group,ids in (("a",("a1","a2")),("b",("b1","b2"))) for n,id_ in enumerate(ids,1)]
        self.context=SimpleNamespace(registration={"ledger":{"trials":self.cells},"fixtures":{"engineering":{"fixture":{}}}},
                                     trace_root=self.trace)
        def fake_handler(cell,fixture,context,directory):
            path=directory/"grade.json"
            put(path,{"passed":True})
            return dict(status="completed",reward=1,on_time_full=True,evidence=str(path))
        self.handler=Mock(side_effect=fake_handler)
        self.collect=Mock(return_value={"protocol_status":"verified"})

    def run_cells(self,limit=None):
        return execute.dispatch(self.context,self.root,None,limit,"frozen",handlers={"engineering":self.handler},collector=self.collect)

    def test_cannot_replay_completed_and_does_not_invent_paid_zero(self):
        self.assertEqual(self.run_cells(limit=1),{"started":1,"new_terminal":1})
        path=self.root/"engineering/a1/receipt.json"
        r=json.loads(path.read_bytes())
        self.assertTrue(r["profile_reviewed_on_time_full"])
        self.assertIsNone(r["actual_cost_usd"])
        self.assertEqual(r["raw_result_sha256"],gate.sha(Path(r["evidence"])))
        self.assertEqual(self.run_cells(),{"existing_terminal":1,"started":3,"new_terminal":3})
        self.assertEqual(self.run_cells(),{"existing_terminal":4})
        self.assertEqual(self.handler.call_count,4)
        self.assertEqual(self.collect.call_count,4)
        (path.parent/"evidence.json").write_text("{}")
        self.assertEqual(self.run_cells(),{"interrupted_or_ambiguous":1,"later_arms_held":1,"existing_terminal":2})
        self.assertEqual(self.handler.call_count,4)

    def test_interruption_or_prior_wire_holds_only_the_affected_group(self):
        self.handler.side_effect=KeyboardInterrupt
        with self.assertRaises(KeyboardInterrupt):
            self.run_cells()
        self.assertTrue((self.root/"engineering/a1/dispatch.json").is_file())
        self.assertFalse((self.root/"engineering/a1/receipt.json").exists())
        (self.trace/"kiana__b1").mkdir()
        self.assertEqual(self.run_cells(),{"interrupted_or_ambiguous":1,"later_arms_held":2,"prior_wire_without_receipt":1})
        self.assertEqual(self.handler.call_count,1)

    def test_raw_grade_and_unverified_or_deviant_profile_remain_distinct(self):
        self.collect.side_effect=[ValueError(),{"protocol_status":"deviation"}]
        self.run_cells(2)
        for id_,expected in (("a1","unverified"),("a2","deviation")):
            raw=json.loads((self.root/"engineering"/id_/"receipt.json").read_bytes())
            self.assertEqual((raw["reward"],raw["on_time_full"],raw["profile_reviewed_on_time_full"]),(1,True,None))
            self.assertEqual(raw["protocol_status"],expected)

    def test_absent_seal_blocks_before_credentials_docker_or_output(self):
        args=SimpleNamespace(data_root=self.base,track=None,binary=self.base/"unneeded",execute=True,primary_seal=None)
        with patch.object(execute,"inputs",return_value=self.context),patch.object(execute,"runtime_preflight") as live:
            with self.assertRaisesRegex(ValueError,"primary-900 seal"):
                execute.run(args)
            args.execute=False
            with patch.object(execute,"runtime_sources",return_value={}) as sources:
                self.assertEqual(execute.run(args)["selected"],4)
                sources.assert_called_once()
            live.assert_not_called()
        self.assertFalse((self.base/execute.register.RESULTS).exists())

    def test_digest_bound_image_and_internal_bridge_are_required(self):
        context=SimpleNamespace(image="sha256:f",network="private",binary_sha256="abc",trace_root=self.trace,
                                registration={"actor_cli":{"expected_version":"kiana 0.1.0"}})
        def output(image,internal,cli):
            return patch.object(execute.subprocess,"check_output",side_effect=[image,internal,cli])
        cli="/bin/kiana\nabc  /bin/kiana\nkiana 0.1.0"
        with output("sha256:f","true",cli) as calls:
            self.assertEqual(execute.runtime_preflight(context)["binary_sha256"],"abc")
            argv=calls.call_args.args[0]
            self.assertEqual(argv[argv.index("--network")+1],"none")
        for image,internal,txt in (("sha256:other","true",cli),("sha256:f","false",cli),("sha256:f","true",cli.replace("abc","def"))):
            with output(image,internal,txt),self.assertRaises(ValueError):
                execute.runtime_preflight(context)


if __name__=="__main__":
    unittest.main()
