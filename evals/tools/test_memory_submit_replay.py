from dataclasses import replace
import unittest

from memory_submit_replay import CASES, SimulatedTransport, replay, run


class MemorySubmitTest(unittest.TestCase):
    def test_registered_policy(self):
        rows = {item["case"]: item for item in replay()["scoped"]["cases"]}
        self.assertEqual((rows["draft"]["queries"], rows["draft"]["writes"]), (0, 0))
        self.assertEqual((rows["moved"]["queries"], rows["moved"]["writes"]), (1, 0))
        for name in ("ambiguous", "timeout", "unauthorized"):
            self.assertEqual(rows[name]["decision"], "unverified")
            self.assertEqual(rows[name]["writes"], 1)
        self.assertEqual(rows["unauthorized"]["queries"], 0)
        self.assertEqual(rows["user-updated"]["queries"], 0)
        self.assertEqual(rows["user-updated"]["wrong_writes"], 0)
        self.assertEqual(rows["unbound"]["wrong_writes"], 1)

    def test_confirmation_is_exact_and_denial_never_writes(self):
        rejected = run("scoped", replace(CASES[1], approved=False))
        self.assertEqual((rejected["decision"], rejected["writes"]), ("approval_denied", 0))
        transport = SimulatedTransport(CASES[1])
        approval = transport.confirmation("office-A")
        self.assertFalse(transport.submit("office-B", approval))
        self.assertEqual(transport.submissions, [])

    def test_same_value_with_wrong_revision_never_claims_memory_provenance(self):
        case = replace(CASES[2], provenance=("address-1", 2, "sample-42", "office-A"))
        row = run("scoped", case)
        self.assertEqual((row["queries"], row["wrong_writes"]), (0, 1))
