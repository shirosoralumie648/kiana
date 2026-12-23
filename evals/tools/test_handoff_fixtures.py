from pathlib import Path
from tempfile import TemporaryDirectory
import unittest

import handoff_fixtures as fixtures


class HandoffFixturesTests(unittest.TestCase):
    def test_all_fixed_candidates_and_independent_checks(self):
        self.assertEqual(len(fixtures.cards()), 4)
        for case_id, card in fixtures.cards().items():
            with self.subTest(case=case_id):
                expected = {name for requirement in card["requirements"]
                            for name in requirement["independent_checks"]}
                initial = fixtures.grade(case_id, "initial")
                good = fixtures.grade(case_id, "correct")
                missing = fixtures.grade(case_id, "missing")
                self.assertEqual(set(initial["checks"]), expected)
                self.assertFalse(initial["passed"])
                self.assertTrue(good["passed"])
                self.assertTrue(all(good["checks"].values()))
                self.assertFalse(missing["passed"])
                self.assertEqual({name for name, passed in missing["checks"].items() if not passed},
                                 fixtures.MISSING_CHECKS[case_id])
                self.assertEqual(good["case"], case_id)
                self.assertEqual(missing["variant"], "missing")

    def test_materialization_isolated_and_no_overwrite(self):
        with TemporaryDirectory() as name:
            base = Path(name)
            paths = {key: fixtures.materialize(base, key, "initial") for key in fixtures.FILES}
            for key, path in paths.items():
                self.assertEqual({item.name for item in path.iterdir()}, {fixtures.FILES[key]})
                self.assertEqual((path / fixtures.FILES[key]).read_text(),
                                 fixtures.cards()[key]["workspace"][fixtures.FILES[key]])
            first = next(iter(fixtures.FILES))
            original = (paths[first] / fixtures.FILES[first]).read_bytes()
            with self.assertRaises(FileExistsError):
                fixtures.materialize(base, first, "initial")
            self.assertEqual((paths[first] / fixtures.FILES[first]).read_bytes(), original)
            other = fixtures.materialize(base, first, "correct")
            self.assertNotEqual(other, paths[first])
            self.assertEqual((paths[first] / fixtures.FILES[first]).read_bytes(), original)

    def test_rejects_unknown_identifiers_and_path_escape(self):
        with TemporaryDirectory() as name:
            base = Path(name)
            for case, variant in [("../escape", "initial"), ("invoice-compat-01/../../x", "initial"),
                                  ("invoice-compat-01", "../escape"),
                                  ("invoice-compat-01", "model-result")]:
                with self.subTest(case=case, variant=variant):
                    with self.assertRaises(ValueError):
                        fixtures.materialize(base, case, variant)
            self.assertEqual(list(base.iterdir()), [])
            with self.assertRaises(ValueError):
                fixtures.materialize(Path("/"), "invoice-compat-01", "initial")
            with self.assertRaises(ValueError):
                fixtures.grade("../escape", "correct")

    def test_rejects_symlink_case_and_destination(self):
        with TemporaryDirectory() as name, TemporaryDirectory() as outside:
            base, other = Path(name), Path(outside)
            (base / "invoice-compat-01").symlink_to(other, target_is_directory=True)
            with self.assertRaises(ValueError):
                fixtures.materialize(base, "invoice-compat-01", "initial")
            self.assertEqual(list(other.iterdir()), [])
            (base / "invoice-compat-01").unlink()
            folder = base / "invoice-compat-01"
            folder.mkdir()
            (folder / "initial").symlink_to(other, target_is_directory=True)
            with self.assertRaises(FileExistsError):
                fixtures.materialize(base, "invoice-compat-01", "initial")
            self.assertEqual(list(other.iterdir()), [])

    def test_pinned_cards_detect_tampering(self):
        from unittest.mock import patch
        with TemporaryDirectory() as name:
            fake = Path(name) / "cards.json"
            fake.write_text(fixtures.CARDS.read_text() + " ")
            with patch.object(fixtures, "CARDS", fake):
                with self.assertRaisesRegex(ValueError, "integrity"):
                    fixtures.cards()

    def test_single_character_task_card_change_fails_without_overwriting(self):
        from unittest.mock import patch
        original = fixtures.CARDS.read_bytes()
        altered = original.replace(b'"schema_version": 1', b'"schema_version": 2', 1)
        self.assertNotEqual(altered, original)
        self.assertEqual(len(altered), len(original))
        with TemporaryDirectory() as name:
            fake = Path(name) / "cards.json"
            fake.write_bytes(altered)
            with patch.object(fixtures, "CARDS", fake):
                with self.assertRaisesRegex(ValueError, "integrity"):
                    fixtures.cards()
                with self.assertRaisesRegex(ValueError, "integrity"):
                    fixtures.materialize(Path(name), "invoice-compat-01", "initial")
            self.assertEqual(fake.read_bytes(), altered)
            self.assertEqual(list(Path(name).iterdir()), [fake])
        self.assertEqual(fixtures.CARDS.read_bytes(), original)


if __name__ == "__main__":
    unittest.main()
