#!/usr/bin/env python3
"""Build a separate, offline index of DBLP publications and arXiv title matches.

The input is the December 2026 XML snapshot from Dagstuhl (CC0). No network
requests, external entity resolution, model use or inferred publication status.
"""
from __future__ import annotations

import argparse
from collections import Counter, defaultdict
from datetime import date
import gzip
from hashlib import md5, sha256
from html.entities import entitydefs
import json
from pathlib import Path
import re
import unicodedata
import xml.etree.ElementTree as ET

import agent_research as research

SOURCE = "https://doi.org/10.4230/dblp.xml.2026-12-01"
MD5 = "26d5927e5bb46929ebc2ddb85c2c7448"
START, END = date(2022, 1, 1), date(2026, 12, 14)
ARCHIVE = "agent-publications-20261201.json.gz"
# DBLP doesn't supply abstracts. A title match with arXiv is an independent
# route into this index even if the publication has no matching keyword.
DIRECT = re.compile(
    r"\b(?:agentic|agentbench|swe bench|computer use agents?|function calling|context engineering|"
    r"(?:coding|code generation|software|software engineering|personal|intelligent personal|"
    r"generative|language|autonomous web|web|gui|computer|browser|conversational|llm|llms) agents?|"
    r"personal assistants?|agent (?:memory|memories|orchestration|delegation|workflow|workflows))\b")
MODEL = re.compile(
    r"\b(?:llms?|lmms?|mllms?|vlms?|language models?|foundation models?|"
    r"generative ai|large multimodal models?|chatgpt|gpt [345])\b")
MECHANISM = re.compile(
    r"\b(?:agents?|multiagents?|tool (?:use|usage|learning|calling|selection|retrieval|invocation)|"
    r"program repair|repository level|code repair|long term memory|personalization|"
    r"proactive assistance|context (?:switching|compression|management)|user preferences?)\b")
TEAM = re.compile(r"\b(?:multi ?agents?|agents?)\b")
MANAGEMENT = re.compile(
    r"\b(?:coordination|delegation|handoffs?|task allocation|task decomposition|"
    r"orchestration|project management|project managers?)\b")
RECORDS = {"article", "inproceedings", "proceedings", "book", "incollection",
           "phdthesis", "mastersthesis", "www", "person", "data"}
VENUES = {"article": "journal", "inproceedings": "booktitle"}


def title_key(text):
    """Keep punctuation such as + and #. Ignore DBLP's terminal full stop."""
    return research.normalized(unicodedata.normalize("NFKC", text).casefold()).removesuffix(".")


def keywords(key):
    text = re.sub(r"[\W_]+", " ", key)
    return bool(DIRECT.search(text) or MODEL.search(text) and MECHANISM.search(text)
                or TEAM.search(text) and MANAGEMENT.search(text))


def publications(stream):
    # The snapshot declares an external DTD. Supply the Latin-1 entity names
    # locally and release each top-level record so the tree remains bounded.
    parser = ET.XMLParser()
    parser.entity.update(entitydefs)
    events = ET.iterparse(stream, events=("start", "end"), parser=parser)
    _, root = next(events)
    if root.tag != "dblp":
        raise ValueError("expected a DBLP snapshot")
    for event, record in events:
        if event != "end" or record.tag not in RECORDS:
            continue
        if record.tag in VENUES:
            yield record
        root.clear()


def field(record, name):
    node = record.find(name)
    return research.normalized("".join(node.itertext())) if node is not None else ""


def scan(stream, records):
    by_title = defaultdict(list)
    for row in records.values():
        by_title[title_key(row["title"])].append(row["id"])
    corpus, found, totals = {}, set(), Counter()
    for entry in publications(stream):
        year = entry.findtext("year", "")
        if not (len(year) == 4 and str(START.year) <= year <= str(END.year) and year.isdecimal()):
            continue
        key = entry.attrib["key"]
        if key.startswith("journals/corr/") or "informal" in entry.get("publtype", "").split():
            continue
        venue = field(entry, VENUES[entry.tag])
        title = field(entry, "title")
        if not title or not venue or venue.casefold() == "corr":
            continue
        totals[entry.tag] += 1
        normalized = title_key(title)
        arxiv = sorted(by_title.get(normalized, ()))
        matched = keywords(normalized)
        if not arxiv and not matched:
            continue
        if key in corpus:
            raise ValueError(f"duplicate DBLP key: {key}")
        doi = next((url[16:] for url in (node.text or "" for node in entry.findall("ee"))
                    if re.fullmatch(r"https://doi\.org/10\.[0-9]{4,9}/\S+", url)), "")
        corpus[key] = dict(title=title, venue=venue, year=year, type=entry.tag, doi=doi,
                           arxiv=arxiv, keywords=matched)
        found.add(normalized)
    rows = list(corpus.values())
    shared = [r for r in rows if r["arxiv"]]
    report = dict(source=SOURCE, start_year=START.year, end_year=END.year, eligible=dict(totals),
                  arxiv_through=END.isoformat(), arxiv_records=len(records),
                  arxiv_ids_titles_sha256=sha256(research.encode(sorted(
                      [r["id"], r["title"]] for r in records.values()))).hexdigest(),
                  patterns=[p.pattern for p in (DIRECT, MODEL, MECHANISM, TEAM, MANAGEMENT)],
                  count=len(rows), types=dict(Counter(r["type"] for r in rows)),
                  years=dict(Counter(r["year"] for r in rows)), unique_titles=len(found),
                  with_doi=sum(bool(r["doi"]) for r in rows),
                  keyword_hits=sum(r["keywords"] for r in rows),
                  only_by_title=sum(not r["keywords"] for r in shared),
                  arxiv_title_matches=len(shared), distinct_shared_titles=len(found & by_title.keys()),
                  multiple_arxiv_ids=sum(len(r["arxiv"]) > 1 for r in shared),
                  unmatched_records=len(rows) - len(shared),
                  unmatched_titles=len(found - by_title.keys()),
                  metadata_sha256=sha256(research.encode(corpus)).hexdigest())
    return report, corpus


def build(path, cache):
    # Compare with the checksum published by Dagstuhl before parsing XML.
    official, local = md5(usedforsecurity=False), sha256()
    with path.open("rb") as file:
        while block := file.read(1024 * 1024):
            official.update(block)
            local.update(block)
        if official.hexdigest() != MD5:
            raise ValueError("wrong or incomplete DBLP release")
        file.seek(0)
        _, _, records = research.collect(research.Archive(cache, False), START, END)
        with gzip.GzipFile(fileobj=file) as stream:
            report, corpus = scan(stream, records)
    report.update(snapshot_md5=MD5, snapshot_sha256=local.hexdigest())
    data = research.encode(dict(report=report, corpus=corpus))
    research.write(cache / ARCHIVE, gzip.compress(data, mtime=0))
    return report, corpus


def load(path):
    data = json.loads(gzip.decompress(path.read_bytes()))
    report, corpus = data["report"], data["corpus"]
    if (report["snapshot_md5"] != MD5 or report["count"] != len(corpus)
            or report["metadata_sha256"] != sha256(research.encode(corpus)).hexdigest()):
        raise ValueError("DBLP index verification failed")
    return report, corpus


def catalog(corpus):
    rows = [[key, row["year"], row["title"], research.topics(dict(title=row["title"], abstract="")),
             bool(row["arxiv"]), row["venue"], row["type"], row["doi"], row["arxiv"]]
            for key, row in corpus.items()]
    rows.sort(key=lambda r: (-int(r[1]), r[5], r[2], r[0]))
    return research.render_catalog(rows=rows, publications=True, start=str(START.year),
                                   through="2026-12-01")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--xml", type=Path, help="rebuild from the official dblp-2026-12-01.xml.gz")
    parser.add_argument("--cache", type=Path, default=research.LOCAL)
    parser.add_argument("--output", type=Path, help="also write a standalone .html catalog")
    args = parser.parse_args()
    if args.output and args.output.suffix != ".html":
        parser.error("--output must be an .html file")
    report, corpus = build(args.xml, args.cache) if args.xml else load(args.cache / ARCHIVE)
    if args.output:
        research.write(args.output, catalog(corpus))
    print(json.dumps(report, sort_keys=True, indent=2))


if __name__ == "__main__":
    main()
