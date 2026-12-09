"""Exercise identity generation and native arm settings without model, container or credentials."""
import copy
import json
from collections import Counter, defaultdict
from pathlib import Path
from types import SimpleNamespace
import unittest

import register as reg
from arms import ARMS, BASE_TOOLS, CONFIG, DELEGATE, DELEGATION_TOOLS, PLAIN, WORK, configure, settings
from native_work import NativeClient


class IdentityTests(unittest.TestCase):
    def test_complete_primary_join_and_rotation(self):
        ids = set()
        source_ids = set()
        counts = Counter()
        for track, tasks in (("switch", [f"s{i}" for i in range(12)]), ("engineering", list(reg.PROJECTS))):
            cond = list(reg.ORDERS) if track == "switch" else ["delivery"]
            suites = ([dict(suite="work-switch-formal-v1/"+m, tasks=tasks, conditions=cond, repeats=3) for m in reg.MODELS]
                      if track == "switch" else [dict(suite="engineering-heldout", tasks=tasks, conditions=list(reg.MODELS), repeats=3)])
            source = reg.generate_plan(dict(run_id="original-"+track, products=sorted(reg.PRODUCTS), suites=suites))
            primaries = reg.source_map(source, track, tasks)
            blocks = list(reversed(primaries))
            rows = reg.expand(track, tasks, primaries, blocks)
            with self.assertRaisesRegex(ValueError, "schedule"):
                reg.expand(track, tasks, primaries, blocks[1:]+[blocks[-1]])
            incomplete = copy.deepcopy(source)
            incomplete["trials"].pop()
            with self.assertRaisesRegex(ValueError, "primary"):
                reg.source_map(incomplete, track, tasks)
            counts[track] = len(rows)
            order = defaultdict(list)
            first = Counter()
            per_task = defaultdict(set)
            for row in rows:
                self.assertNotIn(row["trial_id"], ids)
                ids.add(row["trial_id"])
                source_ids.add(row["primary_trial_id"])
                self.assertEqual(row["result_dir"],track+"/"+row["trial_id"])
                key = row["task"], row["model"], row["condition"], row["repeat"]
                self.assertEqual(row["primary_trial_id"],primaries[key])
                order[key].append(row["arm"])
                if row["arm_position"] == 1:
                    first[row["arm"]] += 1
                    per_task[key[:3]].add(row["arm"])
            self.assertEqual(set(first.values()), {72} if track == "switch" else {8})
            self.assertTrue(all(set(lst) == set(ARMS[track]) for lst in order.values()))
            self.assertTrue(all(arms == set(ARMS[track]) for arms in per_task.values()))
        self.assertEqual(counts,{"switch":288, "engineering":72})
        self.assertEqual(len(source_ids),168)
        self.assertFalse(ids & source_ids)

    def test_checked_in_registration_matches_real_data_when_available(self):
        path = reg.HERE/"registration.json"
        root = Path("/data/kiana-evals")
        binary = Path("/data/cargo-target/release/kiana")
        if not (root/reg.SWITCH/"plan.json").is_file() or not binary.exists():
            self.skipTest("real primary freeze not installed")
        actual = reg.read(path)
        self.assertEqual(reg.build(root,binary,actual["registered_at"]),actual)


class ArmTests(unittest.TestCase):
    def fixture(self, arm):
        calls = []
        works = {}
        def invoke(argv, _):
            calls.append(list(argv))
            sid = argv[argv.index("--session-id")+1]
            def event(result, n):
                return dict(type="result",subtype="success",session_id=sid,result=result,num_turns=n)
            if argv[-1].startswith("/work create "):
                label = argv[-1].split()[-1]
                self.assertNotIn(label,works)
                works[label] = len(works)+1
                events = [event(f"Created work {works[label]} (Evaluation task {label})",0)]
            elif argv[-2] == "/work focus":
                focus = argv[-3].split()[-1]
                events = [event("Active work: "+focus,0)]*2+[event("done",1)]
            else:
                events = [event("done",1)]
            return SimpleNamespace(returncode=0,stdout=json.dumps(events))
        trial = SimpleNamespace(extra_env={},client=NativeClient("kiana",reg.MODELS[0],invoke,"high"))
        return configure(trial,"engineering",arm),calls

    def test_plain_and_work_share_main_session_and_work_ids_resume_across_events(self):
        for arm in ARMS["engineering"]:
            trial,calls = self.fixture(arm)
            events = [trial.client.turn("message",work=label) for label in ("A","B","A")]
            self.assertEqual(len({e["session_id"] for e in events}),1)
            self.assertEqual([e["resumed"] for e in events],[False,True,True])
            self.assertEqual([e["work_id"] for e in events],[None]*3 if arm==PLAIN else [1,2,1])
            self.assertEqual(len(calls),3 if arm==PLAIN else 5)
            self.assertEqual(trial.extra_env["KIANA_CONTINUITY_WORK"],"0" if arm==PLAIN else "1")
            for argv in calls:
                tools = argv[argv.index("--tools")+1].split(",")
                self.assertEqual(tools,list(BASE_TOOLS)+(list(DELEGATION_TOOLS) if arm==DELEGATE else []))
                self.assertEqual("--exclude-tools" in argv,arm!=DELEGATE)
                self.assertEqual(json.loads(argv[argv.index("--config-json")+1]),CONFIG)
                self.assertEqual(argv[argv.index("--thinking")+1],"high")
                for flag in ("--no-memory","--no-extensions","--no-mcp","--offline"):
                    self.assertIn(flag,argv)
            with self.assertRaises(ValueError):
                trial.client.turn("message",channel="B",work="B")

    def test_unregistered_treatment_never_constructed(self):
        with self.assertRaises(ValueError):
            configure(None,"switch",DELEGATE)
        with self.assertRaises(ValueError):
            settings("single-worker")
        a,b=settings(PLAIN),settings(WORK)
        self.assertEqual(a["cli_flags"],b["cli_flags"])
        self.assertEqual({k for k in a["env"] if a["env"][k]!=b["env"][k]},{"KIANA_CONTINUITY_WORK"})


if __name__=="__main__":
    unittest.main()
