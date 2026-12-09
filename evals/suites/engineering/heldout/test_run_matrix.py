"""Exercise trial dispatch, independent grading and ledger recovery without a model or Docker."""

import json
from pathlib import Path
import sys
import tempfile
import unittest
from types import SimpleNamespace
from unittest.mock import Mock, patch

import run_matrix as matrix

sys.path.insert(0, str(matrix.EVALS / "tools"))
from eval_manifest import generate_plan
import native_work


class HeldoutMatrixTest(unittest.TestCase):
    def test_each_product_gets_only_seed_and_prompt_and_resume_is_idempotent(self):
        for product in matrix.PRODUCTS:
            with self.subTest(product=product), tempfile.TemporaryDirectory() as directory:
                root = Path(directory)
                out = root / "run"
                (out / "trials").mkdir(parents=True)
                task = out / "projects/networkx"
                (task / "source").mkdir(parents=True)
                (task / "prompt.txt").write_text("Request")
                model = matrix.MODELS[0]
                ledger = generate_plan({"run_id": "run", "products": [product], "suites": [
                    {"suite": "engineering-heldout", "tasks": ["networkx"], "conditions": [model], "repeats": 1}]})
                plan = {"ledger": ledger, "image": "sha256:image"}
                args = SimpleNamespace(output=out, wiretap_root=root/"wiretap", network="internal",
                                       base_url="http://gateway")
                trial = Mock()
                trial.client.turn.return_value = {"session_id": "sample"}
                trial.grade.return_value = {"passed": True, "checks": [{"id": "external", "passed": True}]}
                item, = ledger["trials"]
                with patch.object(native_work, "DockerTrial", return_value=trial) as ctor:
                    matrix.run_trial(args,plan,item,task)
                    matrix.run_trial(args,plan,item,task)
                ctor.assert_called_once()
                self.assertEqual(ctor.call_args.args[0],task/"source")
                self.assertEqual(ctor.call_args.args[2:5],(product, model, plan["image"]))
                self.assertEqual(ctor.call_args.args[-3:],(5400,"internal","high"))
                trial.client.turn.assert_called_once_with("Request",work="A" if product=="kiana" else None)
                trial.grade.assert_called_once_with(task)
                receipt=json.loads((out/"trials"/item["trial_id"]/"receipt.json").read_text())
                self.assertEqual((receipt["status"],receipt["reward"]),("completed",1))
                self.assertTrue(Path(receipt["evidence"]).is_file())
                self.assertEqual(matrix.refresh(out,ledger)["first"]["outcomes"],{"passed":1})


if __name__=="__main__":
    unittest.main()
