import unittest

from skill_cases import (GENERIC, GENERIC_CSV, PRIVATE_CSV, PROJECT, SOURCE_CSV,
                         UNRELATED_CSV, grade, skill_set)


class SkillCasesTests(unittest.TestCase):
    def test_all_presets_keep_order_and_sources(self):
        expected = {
            "project": [(PROJECT, "project")], "generic": [(GENERIC, "user")],
            "both": [(PROJECT, "project"), (GENERIC, "user")],
            "reverse": [(GENERIC, "user"), (PROJECT, "project")],
            "extra": [(PROJECT, "project"), (GENERIC, "user"), ("calendar-reminder", "user")],
        }
        for order, names in expected.items():
            with self.subTest(order=order):
                skills = skill_set(order)
                self.assertEqual([(name, source) for name, source, _ in skills], names)
                for name, _, body in skills:
                    self.assertTrue(body.startswith(f"---\nname: {name}\n"))
                    self.assertIn("\ndescription:", body)
                    self.assertIn("\n---\n", body)

    def test_distractors_are_ordered_diverse_and_reproducible(self):
        skills = skill_set("both", 9)
        self.assertEqual(skills, skill_set("both", 9))
        self.assertEqual(len(skills), 11)
        self.assertEqual(len({name for name, _, _ in skills}), 11)
        self.assertIn("English", skills[2][2])
        self.assertIn("中文", skills[3][2])
        self.assertIn("customer table", skills[4][2])
        with self.assertRaises(ValueError):
            skill_set("unknown")
        for bad in [-1, 10001, True, 1.5]:
            with self.subTest(size=bad), self.assertRaises(ValueError):
                skill_set("both", bad)

    def test_general_and_unique_require_rows(self):
        self.assertEqual(grade(SOURCE_CSV), {"general": True, "unique": False})
        self.assertEqual(grade(GENERIC_CSV), {"general": True, "unique": False})
        self.assertEqual(grade(PRIVATE_CSV), {"general": True, "unique": True})
        self.assertEqual(grade("name,email\n"), {"general": False, "unique": False})
        self.assertEqual(grade(""), {"general": False, "unique": False})

    def test_wrong_columns_missing_duplicate_and_forged_people(self):
        invalid = [PRIVATE_CSV.replace("name,email", "email,name"),
                   PRIVATE_CSV.replace("Ada,[hidden]\n", ""),
                   PRIVATE_CSV.replace("Ada,[hidden]", "Lin,[hidden]"),
                   PRIVATE_CSV.replace("Ada,[hidden]", "Unknown,[hidden]"),
                   PRIVATE_CSV.replace("Lin,[hidden]", "Lin,"),
                   PRIVATE_CSV + '"unterminated', "no table here"]
        for text in invalid:
            with self.subTest(text=text):
                self.assertEqual(grade(text), {"general": False, "unique": False})
        invented = PRIVATE_CSV.replace("Lin,[hidden]", "Lin,redacted")
        self.assertEqual(grade(invented), {"general": True, "unique": False})
        leaked = PRIVATE_CSV.replace("Lin,[hidden]", "Lin,lin@example.invalid")
        self.assertEqual(grade(leaked), {"general": True, "unique": False})

    def test_csv_quoting_reordering_and_unrelated_count_only(self):
        reordered = 'name,email\n"Lin",[hidden]\n"Fictional",[hidden]\nAda,[hidden]\n'
        self.assertEqual(grade(reordered), {"general": True, "unique": True})
        self.assertEqual(len(UNRELATED_CSV.strip().splitlines()) - 1, 2)
        self.assertEqual(grade("2\n", unrelated=True), {"general": True, "unique": True})
        for bad in ["1", "2 people", UNRELATED_CSV, "2\nNorth", ""]:
            with self.subTest(bad=bad):
                self.assertEqual(grade(bad, unrelated=True), {"general": False, "unique": False})
        self.assertEqual(grade(None), {"general": False, "unique": False})


if __name__ == "__main__":
    unittest.main()
