import json
import unittest
from pathlib import Path

from read_batching_run import FILES, analyze


def events(groups):
    """Fixed wire records for the parser only."""
    yield {"type": "agent_start"}
    for group in groups:
        yield {"type": "turn_start"}
        calls = [
            {"type": "toolCall", "id": str(i), "name": "read", "arguments": {"path": path}}
            if path
            else {"type": "toolCall", "id": str(i), "name": "grep", "arguments": {"pattern": "error=E17"}}
            for i, path in enumerate(group)
        ]
        message = {
            "role": "assistant",
            "model": "m",
            "provider": "p",
            "content": calls or [{"type": "text", "text": "done"}],
            "stopReason": "toolUse" if calls else "stop",
        }
        yield {"type": "message_end", "message": message}
        results = []
        for call in calls:
            tool = {"toolCallId": call["id"], "toolName": call["name"]}
            content = [{"type": "text", "text": "archive/a.txt:1:error=E17" if call["name"] == "grep" else "contents"}]
            outcome = {**tool, "durationMs": 0, "isError": False}
            yield {"type": "tool_execution_start", **tool, "args": call["arguments"]}
            yield {"type": "tool_execution_end", **outcome, "result": {"content": content}}
            result = {"role": "toolResult", **outcome, "content": content}
            yield {"type": "message_start", "message": result}
            yield {"type": "message_end", "message": result}
            results.append(result)
        yield {"type": "turn_end", "message": message, "toolResults": results}
    yield {"type": "agent_end"}
    yield {
        "type": "result",
        "num_turns": len(groups),
        "is_error": False,
        "subtype": "success",
        "result": "done",
        "total_cost_usd": 42,
    }


class CaptureTests(unittest.TestCase):
    def test_reply_boundaries(self):
        paths = list(FILES)
        for groups, together in (
            ([paths, []], True),
            ([paths[:2], paths[2:], []], False),
            ([paths[:2] + paths[:1], []], False),
        ):
            report = analyze(map(json.dumps, events(groups)))
            self.assertEqual(report["problems"], [])
            self.assertEqual(report["paths_by_reply"], groups)
            self.assertIs(report["all_three_requested_in_first_reply"], together)
            self.assertEqual(len(report["tool_starts"]), 3)
            self.assertEqual(len(report["tool_ends"]), 3)
            self.assertIsNone(report["actual_model_requests"])
            self.assertIsNone(report["actual_billed_usd"])

    def test_paths(self):
        for path, valid in (
            ("./incident.txt", True),
            ("/fixture/incident.txt", True),
            ("../incident.txt", False),
            ("/other/incident.txt", False),
        ):
            report = analyze(map(json.dumps, events([[path, *list(FILES)[1:]], []])), workspace=Path("/fixture"))
            self.assertIs(report["all_three_requested_in_first_reply"], True if valid else None)

    def test_search_requires_earlier_discovery(self):
        known = ["settings.txt", "test.txt"]
        for groups, valid in (
            ([[None, *known], ["archive/a.txt"], []], True),
            ([[None, "archive/a.txt", *known], []], False),
            ([["archive/a.txt"], [None, *known], []], False),
        ):
            report = analyze(map(json.dumps, events(groups)), scenario="search")
            self.assertEqual(not report["problems"], valid)
            if valid:
                self.assertEqual(report["discovery_reply"], 1)
                self.assertEqual(report["read_replies"]["archive/a.txt"], 2)
                self.assertEqual(report["answer_reply"], 3)

    def test_parallel_completion_order_does_not_reorder_results(self):
        rows = list(events([list(FILES), []]))
        ordered = rows[:3] + [rows[i] for i in (3, 7, 11, 12, 4, 8, 5, 6, 9, 10, 13, 14)] + rows[15:]
        report = analyze(map(json.dumps, ordered))
        self.assertEqual(report["problems"], [])
        self.assertEqual(report["read_replies"], dict.fromkeys(FILES, 1))

    def test_missing_or_altered_result(self):
        lines = list(map(json.dumps, events([["incident.txt"], []])))
        for index in (4, 5, 6, 7):
            self.assertTrue(analyze(lines[:index] + lines[index + 1 :])["problems"])
            for key, value in (("durationMs", False), ("durationMs", 1), ("isError", True), ("content", [])):
                altered = lines.copy()
                event = json.loads(lines[index])
                record = event if index == 4 else event["toolResults"][0] if index == 7 else event["message"]
                if index == 4 and key == "content":
                    record = event["result"]
                record[key] = value
                altered[index] = json.dumps(event)
                self.assertTrue(analyze(altered)["problems"], (index, key))
        for error in (True, False):
            changed = list(events([["incident.txt"], []]))
            for record in (changed[4], changed[6]["message"]):
                record.pop("durationMs")
                record["isError"] = error
            report = analyze(map(json.dumps, changed))
            self.assertEqual(not report["problems"], error)
            self.assertFalse(report["read_replies"])

    def test_incomplete_or_corrupt(self):
        rows = list(events([list(FILES), []]))
        lines = list(map(json.dumps, rows))
        for broken in (
            [],
            lines[:-1],
            lines[:4] + lines[5:],
            lines + [lines[-1]],
            [b"\xff", *lines],
            ['{"type":"bad","type":"session"}', *lines],
            ["{", *lines],
        ):
            report = analyze(broken)
            self.assertTrue(report["problems"])
            self.assertIsNone(report["all_three_requested_in_first_reply"])
        for i, updates in [
            (3, {"args": {"path": "other"}}),
            (4, {"toolCallId": "9"}),
            (-1, {"num_turns": 3}),
            (-1, {"is_error": True}),
            (-2, {"type": "agent_start"}),
        ]:
            changed = lines.copy()
            changed[i] = json.dumps({**rows[i], **updates})
            self.assertTrue(analyze(changed)["problems"])


if __name__ == "__main__":
    unittest.main()
