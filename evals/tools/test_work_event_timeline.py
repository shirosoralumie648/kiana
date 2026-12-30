import unittest

from work_event_timeline import ScheduledEvent, Timeline, Trigger


class TimelineTests(unittest.TestCase):
    def test_clock_boundaries_and_script_order_are_repeatable(self):
        events = [
            ScheduledEvent("later", Trigger("ticket_finished", "1"), True),
            ScheduledEvent("clock", Trigger("time", 3 * 86400 * 1000), True),
            ScheduledEvent("call", Trigger("model_calls", 2), True),
        ]

        def run():
            timeline = Timeline(events)
            self.assertEqual(timeline.due(), [])
            timeline.model_calls(2)
            timeline.boundary("ticket_finished", "1")
            timeline.advance(3 * 86400 * 1000)
            self.assertEqual(timeline.due(), ["later", "clock", "call"])
            self.assertEqual(timeline.due(), [])
            return timeline.records()

        self.assertEqual(run(), run())

    def test_silent_offer_is_not_evidence_of_a_change(self):
        timeline = Timeline([ScheduledEvent("file", Trigger("time", 0), False)])
        self.assertEqual(timeline.due(), ["file"])
        self.assertEqual(timeline.records(), {})
        with self.assertRaises(ValueError):
            timeline.record("file", action_at_ms=0, evidence="")
        timeline.record("file", action_at_ms=0, evidence="fixture change receipt")
        self.assertEqual(timeline.records()["file"]["action_at_ms"], 0)
        self.assertIsNone(timeline.records()["file"]["processed_at_ms"])

    def test_evidence_and_time_cannot_be_invented_by_scheduler(self):
        timeline = Timeline([ScheduledEvent("notice", Trigger("time", 1), True)])
        with self.assertRaises(ValueError):
            timeline.record("notice", action_at_ms=0, evidence="not offered")
        timeline.advance(1)
        self.assertEqual(timeline.due(), ["notice"])
        with self.assertRaises(ValueError):
            timeline.record("notice", action_at_ms=1, evidence="sent", affected_tickets=["1"])
        with self.assertRaises(ValueError):
            timeline.record("notice", action_at_ms=2, evidence="sent")
        with self.assertRaises(ValueError):
            timeline.advance(0)
        with self.assertRaises(ValueError):
            timeline.record("notice", action_at_ms=1, evidence="sent", processed_at_ms=1)
        timeline.record("notice", action_at_ms=1, evidence="receipt", processed_at_ms=1, processing_evidence="processed", affected_tickets=["1"])
        with self.assertRaises(ValueError):
            timeline.record("notice", action_at_ms=1, evidence="duplicate")

    def test_duplicate_ids_and_invalid_counters_fail(self):
        event = ScheduledEvent("x", Trigger("model_calls", 1), True)
        with self.assertRaises(ValueError):
            Timeline([event, event])
        timeline = Timeline([event])
        timeline.model_calls(1)
        with self.assertRaises(ValueError):
            timeline.model_calls(0)
        with self.assertRaises(ValueError):
            Trigger("time", True)


if __name__ == "__main__":
    unittest.main()
