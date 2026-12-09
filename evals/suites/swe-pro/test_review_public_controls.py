"""Strict offline candidate discovery and lock-bound recheck for the optional verifier profile."""
import fcntl
import json
from pathlib import Path
from types import SimpleNamespace
import unittest
from unittest.mock import patch

import controls
import public_verifier as public
import review_public_controls as review
import run_suite
import test_public_verifier as fixture


class ReviewTests(unittest.TestCase):
    def setUp(self):
        fixture.PublicTests.setUp(self)
        fixture.put(self.root/"queue.json",{fixture.KEY:dict(status="control_mismatch",matrix=str(self.matrix),
                                                           evidence=str(self.prior),updated_at_unix=1)})
        fixture.put(self.root/"recovery.json",dict(protocol_sha256=public.digest(self.root/"protocol.json"),
                                                 wiretap_root=str(self.trace),tasks={}))
        self.seed(self.prior)

    def seed(self,attempt):
        for kind in ("oracle","nop"):
            p=attempt/kind
            p.mkdir(parents=True,exist_ok=True)
            for n in public.RAW:
                (p/n).write_text({"output.json":json.dumps({"tests":[{"name":"maintain","status":"PASSED"}]}),
                                 "reward.txt":"0\n"}.get(n,"fixture"))
            (p/"verifier.log").write_text("Required tests: 2\nRequired tests that passed: 1\n")
            fixture.put(p/"result.json",dict(task=fixture.KEY,control=kind,image=fixture.IMAGE,required=2,passed=1,
                     verified=kind=="nop",consistent=True,reward="0",exit_code=1,verifier_protocol=controls.CURRENT_VERIFIER,
                     artifacts_sha256={n:public.digest(p/n) for n in public.RAW}))
            fixture.put(p/"invocation.json",dict(task=fixture.KEY,kind=kind,image=fixture.IMAGE,timeout_seconds=3000,
                    verifier_protocol=controls.CURRENT_VERIFIER,argv=controls.verifier_command(
                    self.task,fixture.IMAGE,kind,None,controls.CURRENT_VERIFIER)))

    def eligible(self):
        return review.eligibility(self.work,self.row,fixture.IMAGE,self.matrix,self.task,self.trace)

    def test_zero_candidate_double_negative_binds_and_is_consumed_at_most_once(self):
        proof=self.eligible()
        self.assertEqual(proof["evidence"]["oracle"]["passed"],1)
        self.assertEqual(review.proof_sha(proof),review.proof_sha(self.eligible()))
        public.register(self.work,self.row,fixture.IMAGE,self.matrix,self.task,self.trace,review=proof)
        reg,_=public.read_registration(self.work,fixture.KEY,fixture.IMAGE)
        self.assertEqual(reg["v2_review_sha256"],review.proof_sha(proof))
        self.assertEqual(reg["controls"],str(self.work/"controls/attempt-002"))
        with self.assertRaisesRegex(ValueError,"already registered"):
            self.eligible()

    def test_reject_torn_controls_false_negatives_new_requests_and_unbound_trace(self):
        first=self.eligible()
        p=self.prior/"oracle/result.json"
        old=p.read_bytes()
        for changes in ({"reward":"1","verified":True},{"consistent":False},{"passed":0},
                        {"verifier_protocol":controls.LEGACY_VERIFIER}):
            fixture.put(p,{**json.loads(old),**changes})
            with self.assertRaises(ValueError):
                self.eligible()
        p.write_bytes(old)
        for field in ("master_trial_ids","native_trial_ids"):
            trace=self.trace/("kiana__"+first[field][0]);trace.mkdir()
            with self.assertRaisesRegex(ValueError,"wire evidence"):
                self.eligible()
            trace.rmdir()
        (self.prior/"oracle/run-script-stdout.txt").write_text("bad")
        with self.assertRaisesRegex(ValueError,"hash changed"):
            self.eligible()
        self.seed(self.prior)
        fixture.put(self.root/"recovery.json",{"wiretap_root":"/wrong"})
        with self.assertRaisesRegex(ValueError,"unbound trace"):
            self.eligible()

    def test_legacy_needs_v2_first_and_a_suspect_history_is_preserved(self):
        for kind in ("oracle","nop"):
            p=self.prior/kind/"result.json"
            d=json.loads(p.read_bytes());del d["verifier_protocol"];fixture.put(p,d)
        with self.assertRaisesRegex(ValueError,"await normal v1"):
            self.eligible()
        fresh=self.prior.with_name("attempt-002");self.seed(fresh)
        fixture.put(self.root/"queue.json",{fixture.KEY:dict(status="control_review",matrix=str(self.matrix),
                                                              evidence=str(fresh),updated_at_unix=2)})
        self.assertEqual(self.eligible()["controls"],str(fresh))
        self.seed(self.prior)
        with self.assertRaisesRegex(ValueError,"previous nonlegacy"):
            self.eligible()

    def test_existing_reservation_activity_and_raw_drift_prevent_handoff(self):
        first=self.eligible()
        (self.work/"upstream-verifier-registration.json").write_text("{}")
        with self.assertRaisesRegex(ValueError,"previously reserved"):
            self.eligible()
        (self.work/"upstream-verifier-registration.json").unlink()
        (self.work/"matrix.log").touch()
        with self.assertRaisesRegex(ValueError,"prior dispatch"):
            self.eligible()
        (self.work/"matrix.log").unlink()
        p=self.prior/"nop/result.json"; fixture.put(p,{**json.loads(p.read_bytes()),"annotation":"later metadata"})
        self.assertNotEqual(review.proof_sha(first),review.proof_sha(self.eligible()))
        with (self.work/".task.lock").open("w") as owner:
            fcntl.flock(owner,fcntl.LOCK_EX)
            with self.assertRaisesRegex(ValueError,"currently has an owner"),review.observed_task(self.work):
                pass
        args=SimpleNamespace(verifier_profile=None,public_review_sha256="a"*64)
        with self.assertRaisesRegex(ValueError,"exact public review SHA"):
            run_suite.schedule(args)


if __name__=="__main__":
    unittest.main()
