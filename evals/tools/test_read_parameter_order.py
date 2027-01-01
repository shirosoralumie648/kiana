import re
import unittest

from read_parameter_order import (
    PROPERTY_ORDER,
    RANGES,
    declaration_pair,
    evaluate_output,
    expected_output,
    only_properties_order_differs,
    read_output,
    run_offline,
    run_trial,
    summarize,
    trial_tasks,
    validate_arguments,
)


class ReadParameterOrderTests(unittest.TestCase):
    def test_pdf_image_remains_an_optional_boolean_in_both_orders(self):
        for schema in declaration_pair():
            self.assertEqual(schema["properties"]["pdfImage"]["type"], "boolean")
            self.assertNotIn("pdfImage", schema["required"])
            args = {"path": "chart.pdf", "pages": "2"}
            self.assertEqual(validate_arguments(schema, args), (True, None))
            for value in (True, False):
                self.assertEqual(validate_arguments(schema, {**args, "pdfImage": value}), (True, None))
            for value in ("true", 1, 0, None, [], {}):
                with self.subTest(first=next(iter(schema["properties"])), value=value):
                    self.assertEqual(validate_arguments(schema, {**args, "pdfImage": value}),
                                     (False, "pdfImage must be a boolean"))

    def test_fixed_declaration_and_reversed_variant(self):
        base, reversed_schema = declaration_pair()
        self.assertEqual(list(base["properties"]), PROPERTY_ORDER)
        self.assertEqual(list(reversed_schema["properties"]), PROPERTY_ORDER[::-1])
        self.assertEqual(base["required"], reversed_schema["required"])
        self.assertTrue(only_properties_order_differs(base, reversed_schema))
        # 说明串错或增加必填不是合法对照。
        swapped = {
            **reversed_schema,
            "properties": {
                **reversed_schema["properties"],
                "path": {**reversed_schema["properties"]["path"],
                         "description": "Line number to start reading from (1-indexed)"},
            },
        }
        extra_required = {**reversed_schema, "required": ["path", "offset"]}
        self.assertFalse(only_properties_order_differs(base, swapped))
        self.assertFalse(only_properties_order_differs(base, extra_required))

    def test_offline_replay_pairs_six_ranges_and_two_argument_orders(self):
        report = run_offline()
        self.assertEqual(report["pairs"], 12)
        self.assertEqual(len(report["rows"]), 12)
        self.assertTrue(report["all_pairs_identical"])
        self.assertTrue(report["missing_path_rejected"])
        self.assertTrue(report["swap_reads_one_extra_line"])
        self.assertEqual(report["target_lines"], 20)
        self.assertEqual(report["swapped_lines"], 21)
        self.assertEqual({row["range"] for row in report["rows"]},
                         {name for name, _, _ in RANGES})
        self.assertEqual({row["arg_order"] for row in report["rows"]},
                         {"path-offset-limit", "path-limit-offset"})

    def test_missing_path_is_rejected_by_both_declarations(self):
        base, reversed_schema = declaration_pair()
        for schema in (base, reversed_schema):
            for args in ({"offset": 21, "limit": 20},
                         {"limit": 20, "offset": 21}):
                result = read_output(schema, args)
                self.assertFalse(result["valid"])
                self.assertIn("path", result["error"])

    def test_swapping_offset_and_limit_reads_one_extra_line(self):
        base, reversed_schema = declaration_pair()
        target = read_output(base, {"path": "range.txt", "offset": 21, "limit": 20})
        swapped = read_output(base, {"path": "range.txt", "offset": 20, "limit": 21})
        self.assertEqual(target["lines"], expected_output(21, 20))
        self.assertEqual(swapped["lines"], expected_output(20, 21))
        self.assertEqual(len(swapped["lines"]), len(target["lines"]) + 1)
        self.assertIn("20\tline 20", swapped["lines"])
        self.assertNotIn("20\tline 20", target["lines"])
        self.assertEqual(target, read_output(reversed_schema, {
            "path": "range.txt", "offset": 21, "limit": 20}))
        self.assertEqual(swapped, read_output(reversed_schema, {
            "path": "range.txt", "offset": 20, "limit": 21}))

    def test_outcomes_distinguish_rejected_and_wrong_range(self):
        base, _ = declaration_pair()
        self.assertEqual(evaluate_output(
            base, {"path": "range.txt", "offset": 21, "limit": 20}, 21, 20)["outcome"],
            "correct")
        self.assertEqual(evaluate_output(
            base, {"path": "range.txt", "offset": 20, "limit": 21}, 21, 20)["outcome"],
            "semantic_wrong")
        self.assertEqual(evaluate_output(
            base, {"offset": 21, "limit": 20}, 21, 20)["outcome"], "rejected")
        self.assertEqual(evaluate_output(base, None, 21, 20)["outcome"], "invalid_output")

    def test_trial_tasks_rotate_arms_and_require_complete_unique_pairs(self):
        tasks = list(trial_tasks())
        self.assertEqual(len(tasks), len(RANGES) * 3 * 2)
        keys = {(name, arm, pass_index) for pass_index, name, _, _, arm in tasks}
        self.assertEqual(len(keys), len(tasks))
        first_pass = [arm for pass_index, _, _, _, arm in tasks if pass_index == 0][:3]
        second_pass = [arm for pass_index, _, _, _, arm in tasks if pass_index == 1][:3]
        self.assertEqual(first_pass, ["original", "reversed", "original_repeat"])
        self.assertEqual(second_pass, ["original_repeat", "reversed", "original"])

        trial = run_trial(FakeChat())
        summary = trial["summary"]
        self.assertEqual(summary["original"]["correct"], 12)
        self.assertEqual(summary["original_repeat"]["correct"], 12)
        self.assertEqual(summary["reversed"]["semantic_wrong"], 12)
        self.assertEqual(summary["reversed"]["rejected"], 0)
        self.assertEqual(summary["original"]["failed_requests"], 0)
        self.assertEqual(summary["original"]["prompt_tokens"], 12 * 11)
        rows = trial["rows"]
        with self.assertRaises(ValueError):
            summarize(rows + [rows[0]])
        with self.assertRaises(ValueError):
            summarize(rows[:-1])


class FakeChat:
    model = "fake-loopback"

    def call(self, system, prompt, schema, limit=24, seed=1):
        match = re.search(r"Read lines (\d+)-(\d+)", prompt)
        offset = int(match.group(1))
        count = int(match.group(2)) - offset + 1
        if list(schema["properties"]) == list(reversed(PROPERTY_ORDER)):
            value = {"path": "range.txt", "offset": offset + 1, "limit": count}
        else:
            value = {"path": "range.txt", "offset": offset, "limit": count}
        return value, {"status": "ok", "prompt_tokens": 11, "output_tokens": 7}


if __name__ == "__main__":
    unittest.main()
