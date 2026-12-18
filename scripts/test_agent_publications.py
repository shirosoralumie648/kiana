"""Small offline fixtures for the DBLP publication index."""
import gzip
from io import BytesIO
import json
from pathlib import Path
import tempfile
import unittest
import xml.etree.ElementTree as ET

import agent_publications as pubs

HEADER = b'<?xml version="1.0" encoding="ISO-8859-1"?><!DOCTYPE dblp SYSTEM "dblp.dtd"><dblp>'
ITEM = b'''<inproceedings key="conf/test/1"><title>LLM <i>agents</i> \xe0 Z&uuml;rich.</title>
<year>2024</year><booktitle>ACL &amp; EMNLP</booktitle>
<ee>https://example.org/</ee><ee>https://doi.org/10.1234/example.1</ee></inproceedings>'''
OTHER = b'''<article key="journals/example/2"><title>An unexpected result.</title>
<year>2025</year><journal>Proc. ABC</journal></article>'''


def scan(items, candidates=()):
    data = {i: dict(id=ident, title=title) for i, (ident, title) in enumerate(candidates)}
    return pubs.scan(BytesIO(HEADER + items + b"</dblp>"), data)


class PublicationIndex(unittest.TestCase):
    def test_entity_decoding_nested_titles_and_doi(self):
        report, corpus = scan(ITEM + OTHER)
        self.assertEqual(report["eligible"], {"article": 1, "inproceedings": 1})
        self.assertEqual(report["keyword_hits"], 1)
        row = corpus["conf/test/1"]
        self.assertEqual(row["title"], "LLM agents à Zürich.")
        self.assertEqual(row["venue"], "ACL & EMNLP")
        self.assertEqual(row["doi"], "10.1234/example.1")

    def test_overlapping_titles_are_not_merged_or_claimed_unique(self):
        report, corpus = scan(ITEM + OTHER + OTHER.replace(b"example/2", b"example/3"), [
            ("2501.22222v1", "An Unexpected Result"), ("2501.33333v2", "AN unexpected   result.")])
        self.assertEqual(report["count"], 3)
        self.assertEqual(report["unique_titles"], 2)
        self.assertEqual(report["distinct_shared_titles"], 1)
        self.assertEqual(report["unmatched_titles"], 1)
        self.assertEqual(report["arxiv_title_matches"], 2)
        self.assertEqual(report["multiple_arxiv_ids"], 2)
        self.assertEqual(report["only_by_title"], 2)
        self.assertEqual(corpus["journals/example/2"]["arxiv"], ["2501.22222v1","2501.33333v2"])
        self.assertNotEqual(pubs.title_key("C++"), pubs.title_key("C"))

    def test_excludes_repositories_informal_records_and_out_of_period(self):
        items = (ITEM.replace(b"2024", b"2021") + ITEM.replace(b"2024", b"2027")
                 + ITEM.replace(b"conf/test/", b"journals/corr/")
                 + ITEM.replace(b'key=', b'publtype="informal survey" key=')
                 + OTHER.replace(b"Proc. ABC", b"CoRR"))
        report, corpus = scan(items, [("2501.33333v2", "An unexpected result")])
        self.assertEqual(report["eligible"], {})
        self.assertEqual(corpus, {})

    def test_concepts_can_match_across_hyphens_and_word_boundaries(self):
        for item in ("LLM-based Tool-Use", "Multi-agent task allocation",
                     "Computer Use Agents", "Context Engineering", "Memory for language agents"):
            self.assertTrue(pubs.keywords(pubs.title_key(item)), item)
        for item in ("Autonomous vehicles", "A chemical agent.", "Agents for an epidemic"):
            self.assertFalse(pubs.keywords(pubs.title_key(item)), item)

    def test_rejects_duplicate_keys_truncated_xml_and_wrong_archive(self):
        with self.assertRaises(ValueError):
            scan(ITEM + ITEM)
        with self.assertRaises(ET.ParseError):
            list(pubs.publications(BytesIO(HEADER + ITEM)))
        with tempfile.TemporaryDirectory() as temp:
            path = Path(temp) / "partial.gz"
            path.write_bytes(gzip.compress(HEADER + ITEM))
            with self.assertRaisesRegex(ValueError, "incomplete"):
                pubs.build(path, Path(temp))
            self.assertFalse((Path(temp) / pubs.ARCHIVE).exists())

    def test_cached_record_digest_and_safe_html(self):
        report, corpus = scan(ITEM.replace(b"LLM", b"&lt;/script&gt;&lt;img&gt; LLM"))
        report["snapshot_md5"] = pubs.MD5
        with tempfile.TemporaryDirectory() as temp:
            path = Path(temp) / "index.gz"
            def save():
                path.write_bytes(gzip.compress(pubs.research.encode(dict(report=report, corpus=corpus))))
            save()
            self.assertEqual(pubs.load(path), (report, corpus))
            html = pubs.catalog(corpus).decode()
            self.assertNotIn("<img>", html)
            data = json.loads(html.split('type="application/json">')[1].split("</script>")[0])
            self.assertTrue(data["publications"])
            self.assertEqual(data["rows"][0][5], "ACL & EMNLP")
            corpus["conf/test/1"]["title"] = "Replaced"
            save()
            with self.assertRaises(ValueError):
                pubs.load(path)


if __name__ == "__main__":
    unittest.main()
