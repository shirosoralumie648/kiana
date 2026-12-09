import json
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch

import supervise


class SupervisorTests(unittest.TestCase):
    def test_primary_pending_never_invokes_actor_or_creates_result_root(self):
        with TemporaryDirectory() as tmp, patch.object(supervise, 'invoke') as run:
            data = Path(tmp)
            run.return_value = '{"status":"pending","unresolved":351}'
            self.assertFalse(supervise.release(data, data/'state'))
            run.assert_called_once()
            self.assertEqual(run.call_args.args[0].name, 'seal_formal.py')
            self.assertEqual(json.loads((data/'state').read_bytes())['unresolved'], 351)
            self.assertFalse(supervise.observe(data, data/'analysis'))
            self.assertFalse((data/'counterfactuals').exists())

    def test_completed_release_requires_independently_read_terminals(self):
        with TemporaryDirectory() as tmp, patch.object(supervise, 'invoke') as run:
            data = Path(tmp)
            report = data/'reports/kiana-work-ablation-v1.json'
            report.parent.mkdir()
            output = ('{"status":"sealed"}', '{"seal_valid":true,"selected":360,"dispatch":{"existing_terminal":360}}')
            for n in (359, 360):
                run.side_effect = output
                report.write_text(json.dumps(dict(terminal_receipts=n)))
                self.assertEqual(supervise.release(data, data/'state'), n == 360)
                self.assertEqual(run.call_args.args[-1], data/'reports/formal-900-sealed/seal.json')

    def test_final_observer_waits_for_both_complete_inputs(self):
        with TemporaryDirectory() as tmp, patch.object(supervise, 'invoke') as run:
            data = Path(tmp)
            state = data/'final-state.json'
            run.return_value = '{"status":"pending","reason":"incomplete registered observations"}'
            self.assertFalse(supervise.finalize(data, state))
            self.assertEqual(json.loads(state.read_bytes())['state'], 'awaiting_final_evidence')
            self.assertEqual(run.call_args.args[0].name, 'three_way_final.py')
            self.assertEqual(run.call_args.args[1:], ('--data-root', data, '--publish'))
            self.assertEqual(run.call_args.kwargs, {'allowed': (0, 2, 3)})
            run.return_value = '{"status":"invalid","reason":"source digest changed"}'
            with self.assertRaisesRegex(ValueError, 'source digest changed'):
                supervise.finalize(data, state)
            run.return_value = '{"status":"published","primary_trials":900,"ablation_trials":359}'
            with self.assertRaisesRegex(ValueError, 'unexpected final'):
                supervise.finalize(data, state)
            run.return_value = '{"status":"published","primary_trials":900,"ablation_trials":360}'
            self.assertTrue(supervise.finalize(data, state))
            self.assertEqual(json.loads(state.read_bytes())['state'], 'complete')
