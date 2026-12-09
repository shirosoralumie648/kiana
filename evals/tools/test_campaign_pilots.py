import hashlib
import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

import campaign_pilots as pilots


def write(path, obj):
    path.parent.mkdir(parents=True, exist_ok=True)
    raw = json.dumps(obj).encode()
    path.write_bytes(raw)
    return hashlib.sha256(raw).hexdigest()


def wire(trace, turn=1, *, body=True, time=15, tag=None):
    stem = f"turn-{turn:04d}"
    trace.mkdir(parents=True, exist_ok=True)
    write(trace/(stem+".meta.json"), {"trial_id": tag or trace.name, "turn": turn, "timestamp_unix": time,
          "method": "POST" if body else "GET", "request_bytes": 1 if body else 0, "status_code": 200})
    if body:
        # Receipt binding uses filenames and redacted metadata only.
        (trace/(stem+".req.json")).write_bytes(b"unreadable as JSON")


class PilotTests(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.root = Path(folder.name)

    def test_named_inventory_and_unknowns(self):
        unrelated = self.root/"wiretap"/"isolated-actors-dec01"/"ad-hoc"
        wire(unrelated)
        rows = pilots.claims(self.root)
        self.assertEqual(len(rows), 63)
        self.assertEqual(len({r["cell_id"] for r in rows}), 63)
        self.assertTrue(all(r["trace"] is None and r["binding_status"] == "unbound" for r in rows))

    def test_switch_receipt_and_pinned_manifest(self):
        name = "switch-schema-update-cal-a"
        run = self.root/"runs"/name
        item = {"product": "kiana", "condition": "serial"}
        tag = name+"__kiana__serial"
        plan = {"model": "frozen-model", "task": pilots.SWITCH[name], "image": "frozen-image", "trials": [item]}
        sha = write(run/"plan.json", plan)
        rec = {**item, "model": plan["model"], "image": plan["image"], "task": plan["task"],
               "status": "checkpoint_failed", "wiretap_tag": tag}
        receipt = run/"kiana"/"serial"/"receipt.json"
        write(receipt, rec)
        trace = self.root/"wiretap"/"isolated-actors-dec01"/tag
        wire(trace)
        with patch.dict(pilots.PINS, {name: {"plan.json": sha}}, clear=True):
            row = next(r for r in pilots.claims(self.root) if r["cell_id"] == tag)
            self.assertEqual((row["status"], row["trace"], row["in_progress"]), ("checkpoint_failed", str(trace), False))
            self.assertTrue(all(set(ref) == {"path", "sha256"} for ref in row["sources"]))
            write(receipt, {**rec, "wiretap_tag": tag+"-other"})
            self.assertIsNone(next(r for r in pilots.claims(self.root) if r["cell_id"] == tag)["trace"])
            write(run/"plan.json", {**plan, "model": "changed"})
            self.assertEqual({r["reason"] for r in pilots.claims(self.root)}, {"frozen_plan_sha_mismatch"})

    def test_legacy_harbor_generic_tag_must_bind_entire_private_run_window(self):
        run = self.root/"runs"/pilots.CONNECT
        prod = "codex"
        rows = [pilots.harbor(run.name,p) for p in pilots.PRODUCTS]
        cell = next(r for r in rows if r["product"] == prod)
        task = cell["task"]
        dataset = self.root/"dataset"
        meta = {"run_id": run.name, "trial_plan": "trial_plan.json", "dataset": str(dataset), "k": 1}
        plan = {"schema_version": 1, "run_id": run.name, "trials": rows}
        plans = {"run_manifest.json": meta, "trial_plan.json": plan}
        trial = task+"__aa"
        result = run/"jobs"/prod/"job-1"/trial/"result.json"
        doc = {"id": "test", "task_id":{"path":str(dataset/task)}, "agent_info":{"name":prod},
               "trial_name":trial, "started_at":"1970-01-01T00:00:10Z","finished_at":"1970-01-01T00:00:20Z",
               "config":{"agent":{"base_url":"http://example/trial/codex/v1"}}}
        write(result, doc)
        trace = run/"wiretap"/prod
        wire(trace,body=False)
        wire(trace,2)
        self.assertEqual(pilots.bind_harbor(run,plans,cell,[]), ("completed",trace))
        wire(trace,2,time=25)
        with self.assertRaisesRegex(ValueError, "outside_actor_window"):
            pilots.bind_harbor(run,plans,cell,[])
        wire(trace,2)
        (trace/"turn-0003.req.raw").touch()
        with self.assertRaisesRegex(ValueError, "unattributable"):
            pilots.bind_harbor(run,plans,cell,[])
        (trace/"turn-0003.req.raw").unlink()
        write(run/"jobs"/prod/"job-2"/trial/"result.json",doc)
        with self.assertRaisesRegex(ValueError, "nonunique_harbor_result"):
            pilots.bind_harbor(run,plans,cell,[])

    def test_effort_echo_must_match_observed_http_turn(self):
        g = pilots.PROBE
        run = self.root/"runs"/g
        _, cid, cell = next(pilots.slots(g))
        key = [cell["level"], cell["model"], cell["product"]]
        rec = {"requested":key[0],"model":key[1],"product":key[2],"status":"completed",
               "requests":[{"turn":"turn-0001","http_status":200}]}
        plan = {"plan.json":{"cells":[key]}}
        write(run/cid/"probe.json",rec)
        trace = self.root/"wiretap"/"isolated-actors-dec01"/cid
        wire(trace)
        self.assertEqual(pilots.bind(self.root,run,plan,cid,cell,[]),("completed",trace))
        wire(trace,tag="another-trial")
        with self.assertRaisesRegex(ValueError, "wiretap_identity_mismatch"):
            pilots.bind(self.root,run,plan,cid,cell,[])
        wire(trace)
        target = trace/"turn-0001.req.json"
        target.unlink()
        target.symlink_to(self.root/"unrelated")
        with self.assertRaisesRegex(ValueError,"redirected_trace_artifact"):
            pilots.bind(self.root,run,plan,cid,cell,[])

    def test_queue_private_wire_pointer(self):
        name = "queue-product-work-cal-a"
        run = self.root/"runs"/name
        cells = [r for _,_,r in pilots.slots(name)]
        cell = cells[0]
        cid = cell["trial_id"]
        plan = {"manifest.json": {"plan":{"schema_version":1,"run_id":name,"trials":cells}}}
        aux = run/(cid+".wiretap.json")
        write(run/(cid+".json"),{"trial_id":cid,"attempt":1,"status":"completed","wiretap_evidence":str(aux),
                                    "evidence":str(run/cid/"external_grade.json")})
        trace = self.root/"wiretap"/"native-cal-dec01"/(cell["product"]+"__"+cid)
        wire(trace)
        write(aux,{"trial_dir":str(trace)})
        self.assertEqual(pilots.bind(self.root,run,plan,cid,cell,[]),("completed",trace))
        write(aux,{"trial_dir":str(self.root/"wrong-directory")})
        with self.assertRaisesRegex(ValueError,"queue_wire_pointer_mismatch"):
            pilots.bind(self.root,run,plan,cid,cell,[])


if __name__ == "__main__":
    unittest.main()
