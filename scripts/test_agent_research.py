"""Offline regression tests. No calls to arXiv or any inference provider."""
import json
import unittest
from datetime import date
from pathlib import Path
from tempfile import TemporaryDirectory
from unittest.mock import patch

import agent_research as research

BEGIN = date(2025, 1, 1)
END = date(2025, 1, 31)
SAMPLE = b'''<feed xmlns="http://www.w3.org/2005/Atom" xmlns:os="http://a9.com/-/spec/opensearch/1.1/">
 <os:totalResults>1</os:totalResults><os:startIndex>0</os:startIndex>
 <entry><id>https://arxiv.org/abs/2501.12345v3</id>
 <title>Multi-agent  coordination
 and verification</title>
 <summary>Personal assistant asks for clarification.</summary>
 <category term="cs.AI"/><published>2025-01-23T13:00:00Z</published>
 <updated>2026-06-05T10:00:00Z</updated></entry></feed>'''


def row():
    return research.parse(SAMPLE, BEGIN, END, 0)[1][0]


class ResearchIndex(unittest.TestCase):
    def test_ranges_partition_inclusive_days_at_leap_and_year_boundaries(self):
        start, end = date(2023, 7, 1), date(2025, 2, 12)
        parts = list(research.ranges(start, end))
        self.assertEqual(parts[0][0], start)
        self.assertEqual(parts[-1], (date(2025, 2, 1), end))
        self.assertEqual(sum((hi-lo).days+1 for lo, hi in parts), (end-start).days+1)
        for (_, left), (right, _) in zip(parts, parts[1:]):
            self.assertEqual(left + research.DAY, right)
        self.assertTrue(any(lo <= date(2024, 2, 29) <= hi for lo, hi in parts))

    def test_atom_uses_first_submission_and_keeps_version(self):
        item = row()
        self.assertEqual(item["id"], "2501.12345v3")
        self.assertEqual(item["title"], "Multi-agent coordination and verification")
        self.assertEqual(item["categories"], ["cs.AI"])
        with self.assertRaises(ValueError):
            research.parse(SAMPLE, date(2025, 1, 25), END, 0)

    def test_rejects_partial_pages_wrong_offset_and_bad_ids(self):
        for doc in [SAMPLE.replace(b">1</os:", b">2</os:"), SAMPLE.replace(b">0</os:", b">1</os:"),
                    SAMPLE.replace(b"2501.12345v3", b"api.errors#")]:
            with self.assertRaises(ValueError):
                research.parse(doc, BEGIN, END, 0)

    def test_incomplete_and_duplicate_pagination_cannot_be_reported(self):
        with TemporaryDirectory() as tmp, patch.object(research, "PAGE_SIZE", 1):
            archive = research.Archive(Path(tmp), False)
            for count in (2, 3):
                with patch.object(archive, "page", side_effect=[(2, [row()]), (count, [row()])]):
                    with self.assertRaises(ValueError):
                        archive.collect(BEGIN, END)

    def test_cache_is_checked_and_offline_mode_does_not_open_the_network(self):
        with TemporaryDirectory() as tmp, patch.object(research, "urlopen") as network:
            cache = Path(tmp)
            offline = research.Archive(cache, False)
            with self.assertRaises(ValueError):
                offline.collect(BEGIN, END)
            network.assert_not_called()
            network.return_value.__enter__.return_value.read.return_value = SAMPLE
            fetched = research.Archive(cache, True).collect(BEGIN, END)
            self.assertEqual(fetched, offline.collect(BEGIN, END))
            self.assertEqual(set(fetched), {"2501.12345"})
            path = next((cache / "pages").glob("*.json"))
            path.write_bytes(path.read_bytes().replace(b"Multi-agent", b"corrupted"))
            with self.assertRaises(ValueError):
                offline.collect(BEGIN, END)
            network.assert_called_once()

    def test_overlapping_tags_and_curated_coverage_are_distinct(self):
        data = {"2501.12345": row()}
        stats = research.report(data, {"2501.12345", "2501.00001"}, BEGIN, END)
        self.assertEqual(stats["count"],1)
        self.assertEqual(stats["overlapping_topics"], {"teams":1, "coordination":1, "personal":1})
        self.assertEqual(stats["curated_matches"], 1)
        self.assertEqual(stats["curated_missing"], ["2501.00001"])
        self.assertEqual(len(list(research.selection(data, ["personal","teams"], ["ASKS"]))), 1)
        self.assertEqual(len(list(research.selection(data, ["teams","context"]))), 0)

    def test_curated_ids_are_checked_and_cannot_change_keyword_totals(self):
        with TemporaryDirectory() as tmp:
            archive = research.Archive(Path(tmp), False)
            with patch.object(archive, "_read", return_value=(1, [row()])):
                curated = archive.curated({"2501.12345"}, BEGIN, END)
                self.assertEqual(set(curated), {"2501.12345"})
                self.assertFalse(archive.curated({"2501.12345"}, BEGIN, date(2025, 1, 10)))
                for key in ("2501.00001", "bad"):
                    with self.assertRaises(ValueError):
                        archive.curated({key}, BEGIN, END)
                stats = research.report({}, set(curated), BEGIN, END)
                self.assertEqual(stats["count"], 0)
                self.assertEqual(stats["curated_missing"], ["2501.12345"])

    def test_catalog_does_not_export_abstracts_or_interpret_titles_as_markup(self):
        paper = row()
        paper["title"] = '</script><img src="x" onerror="boom()">'
        html = research.catalog({"2501.12345": paper}, {"2501.12345"}, BEGIN, END).decode()
        self.assertNotIn("<img", html)
        self.assertNotIn("Personal assistant asks", html)
        data = html.split('type="application/json">')[1].split("</script>")[0]
        self.assertEqual(json.loads(data)["rows"][0][2], paper["title"])
        self.assertNotIn("SCRIPT_HASH",html)
        self.assertNotIn("CATALOG_DATA",html)


if __name__ == "__main__":
    unittest.main()
