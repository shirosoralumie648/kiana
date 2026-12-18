#!/usr/bin/env python3
"""Build a local bibliography of language-agent research with the arXiv Atom API.

Use fetch for an explicit, bounded date interval. Search and report only read
validated local pages. No PDF download, account, model call or background job.
"""
from __future__ import annotations

import argparse
from base64 import b64encode
from collections import Counter
from datetime import date, datetime, timedelta, timezone
from hashlib import sha256
import json
from pathlib import Path
import re
import sys
from tempfile import NamedTemporaryFile
import time
from urllib.error import HTTPError, URLError
from urllib.parse import urlencode
from urllib.request import Request, urlopen
import xml.etree.ElementTree as ET

ROOT = Path(__file__).resolve().parents[1]
LOCAL = ROOT / "reference_paper" / "agent-survey"
CURATED = ROOT / "docs" / "wiki" / "reference" / "agent-papers.sha256"
API = "https://export.arxiv.org/api/query"
PAGE_SIZE = 500
# https://info.arxiv.org/help/api/tou.html — one connection, >= 3s between requests.
INTERVAL = 3.5
ATOM = "{http://www.w3.org/2005/Atom}"
SEARCH = "{http://a9.com/-/spec/opensearch/1.1/}"
ID = re.compile(r"(\d{4}\.\d{4,5})v([1-9]\d*)")
TITLE = (
    'ti:agent OR ti:agents OR ti:agentic OR ti:multiagent OR ti:"multi-agent" '
    'OR ti:"function calling" OR ti:"tool use" OR ti:"computer use" '
    'OR ti:"context engineering" OR ti:"program repair" OR ti:"repository-level" '
    'OR ti:"long-term memory" OR ti:"personal assistant"'
)
LANGUAGE = (
    'abs:LLM OR abs:LLMs OR abs:"language model" OR abs:"language models" '
    'OR abs:"foundation models" OR abs:"coding agent"'
)
DIRECT = (
    'abs:"software engineering agents" OR abs:"software engineering agent" '
    'OR abs:"coding agent" OR abs:"coding agents" OR abs:"personal agent" '
    'OR abs:"personal agents" OR abs:"LLM agent" OR abs:"LLM agents" '
    'OR abs:"language agent" OR abs:"language agents" OR ti:"SWE-bench" OR ti:AgentBench'
)
QUERY = f"((({TITLE}) AND ({LANGUAGE})) OR ({DIRECT}))"
DAY = timedelta(days=1)


def ranges(start: date, through: date):
    """Split by *first submitted* date, inclusive of both UTC calendar days."""
    while start <= through:
        # Shorter slices for recent, denser submission periods. Stable month
        # boundaries let an interrupted or extended harvest reuse closed pages.
        months = 12 if start.year <= 2023 else 3 if start.year == 2024 else 1
        end_month = ((start.month - 1) // months + 1) * months
        limit = date(start.year + end_month // 12, end_month % 12 + 1, 1) - DAY
        stop = min(through, limit)
        yield start, stop
        start = stop + DAY


def page_url(start: date, stop: date, offset: int) -> str:
    query = f"{QUERY} AND submittedDate:[{start:%Y%m%d}0000 TO {stop:%Y%m%d}2359]"
    return API + "?" + urlencode(dict(search_query=query, sortBy="submittedDate",
                                      sortOrder="ascending", start=offset, max_results=PAGE_SIZE))


def normalized(text: str) -> str:
    return " ".join(text.split())


def parse(data: bytes, start: date, stop: date, offset: int):
    root = ET.fromstring(data)
    total = int(root.findtext(SEARCH + "totalResults", "-1"))
    if root.tag != ATOM + "feed" or total < 0 or int(root.findtext(SEARCH + "startIndex", "-1")) != offset:
        raise ValueError("unexpected Atom feed or page offset")
    records = []
    for item in root.findall(ATOM + "entry"):
        def field(name):
            return normalized(item.findtext(ATOM + name, ""))
        ident = field("id").rsplit("/", 1)[-1]
        published = field("published")
        title = field("title")
        if not ID.fullmatch(ident) or not title or not start <= date.fromisoformat(published[:10]) <= stop:
            raise ValueError(f"unexpected entry or date in {start}..{stop}: {ident}")
        records.append(dict(id=ident, published=published, updated=field("updated"),
                            title=title, abstract=field("summary"), categories=sorted(
                                node.attrib["term"] for node in item.findall(ATOM + "category"))))
    if len(records) != min(PAGE_SIZE, total - offset):
        raise ValueError(f"incomplete page: {len(records)} rows at {offset} of {total}")
    return total, records


def write(path: Path, data: bytes):
    path.parent.mkdir(exist_ok=True, parents=True)
    with NamedTemporaryFile(dir=path.parent, delete=False) as output:
        output.write(data)
    Path(output.name).replace(path)


def encode(obj) -> bytes:
    return (json.dumps(obj, ensure_ascii=False, sort_keys=True, separators=(",", ":")) + "\n").encode()


class Archive:
    def __init__(self, directory: Path, online: bool):
        self.directory, self.online = directory, online
        self.next_request = 0.0

    def page(self, start: date, stop: date, offset: int):
        return self._read(page_url(start, stop, offset), start, stop, offset)

    def _read(self, url: str, start: date, stop: date, offset: int):
        path = self.directory / "pages" / (sha256(url.encode()).hexdigest() + ".json")
        if path.exists():
            obj = json.loads(path.read_bytes())
            records = obj["records"]
            if (obj["url"] != url or obj["sha256"] != sha256(encode(records)).hexdigest()
                    or len(records) != min(PAGE_SIZE, obj["total"] - offset)):
                raise ValueError(f"cache verification failed: {path}")
            return obj["total"], records
        if not self.online:
            raise ValueError(f"page not in local snapshot: {start}..{stop} at {offset}")
        for attempt in range(4):
            time.sleep(max(0, self.next_request - time.monotonic()))
            try:
                request = Request(url, headers={"User-Agent": "KianaResearch/1.0 (agent bibliography)"})
                with urlopen(request, timeout=90) as response:
                    data = response.read(16 * 1024 * 1024)
                total, records = parse(data, start, stop, offset)
                break
            except (URLError, TimeoutError, ET.ParseError, ValueError) as error:
                if attempt == 3 or (isinstance(error, HTTPError) and error.code < 500 and error.code != 429):
                    raise
                delay = 15 * (2 ** attempt)
                if isinstance(error, HTTPError):
                    delay = max(delay, int(error.headers.get("Retry-After", 0)))
                print(f"retry in {delay}s: {error}", file=sys.stderr, flush=True)
                time.sleep(delay)
            finally:
                self.next_request = time.monotonic() + INTERVAL
        write(path, encode(dict(url=url, total=total, records=records, sha256=sha256(encode(records)).hexdigest())))
        print(f"{start}..{stop} {offset + len(records)}/{total}", file=sys.stderr, flush=True)
        return total, records

    def curated(self, ids: set[str], start: date, through: date):
        """Resolve a separate reading list without inflating keyword coverage."""
        keys = sorted(ids)
        if not all(re.fullmatch(r"\d{4}\.\d{4,5}", key) for key in keys):
            raise ValueError("invalid arXiv identifier in the reading list")
        records = {}
        for i in range(0, len(keys), 50):
            batch = keys[i:i+50]
            url = API + "?" + urlencode(dict(id_list=",".join(batch), max_results=PAGE_SIZE))
            _, entries = self._read(url, date(2022, 1, 1), datetime.now(timezone.utc).date(), 0)
            if {row["id"].split("v")[0] for row in entries} != set(batch):
                raise ValueError("incomplete or mismatched reading list")
            for row in entries:
                if start <= date.fromisoformat(row["published"][:10]) <= through:
                    records[row["id"].split("v")[0]] = row
        return records

    def span(self, start: date, stop: date):
        total, records = self.page(start, stop, 0)
        if total > 5000 and start < stop:
            middle = start + (stop - start) // 2
            return self.span(start, middle) + self.span(middle + DAY, stop)
        for offset in range(PAGE_SIZE, total, PAGE_SIZE):
            size, page = self.page(start, stop, offset)
            if total != size:
                raise ValueError(f"total changed during pagination of {start}..{stop}")
            records.extend(page)
        return records

    def collect(self, start: date, through: date):
        if start < date(2022, 1, 1) or through < start or through > datetime.now(timezone.utc).date():
            raise ValueError("select a past or current interval beginning in 2022 or later")
        seen = {}
        for lo, hi in ranges(start, through):
            for record in self.span(lo, hi):
                ident = record["id"].split("v")[0]
                if ident in seen:
                    raise ValueError(f"unstable pagination: duplicate {ident} in {lo}..{hi}")
                seen[ident] = record
        return dict(sorted(seen.items()))


# These are overlapping reading queues, not a classifier of paper quality.
# Scope is limited to English title / abstract text returned by the Atom API.
TERMS = {
    "execution": ("self-correction", "self-reflection", "replanning", "error recovery",
                  "agent loop", "test-time scaling", "self-improvement", "self-verification"),
    "engineering": ("coding agent", "code agent", "swe-bench", "software engineering",
                    "repository-level", "program repair", "issue resolution", "pull request"),
    "personal": ("personal agent", "personal assistant", "personalized agent",
                 "user preference", "user profile", "clarification", "user intent",
                 "proactive assistance", "mixed-initiative", "human-agent collaboration"),
    "coordination": ("project management", "project manager", "delegation", "handoff",
                     "coordination", "progress tracking", "orchestration", "task allocation",
                     "task decomposition", "organizational structure"),
    "teams": ("multi-agent", "multiagent", "agent team", "agent collaboration",
              "collaborative agent", "multiple agents"),
    "memory": ("episodic memory", "long-term memory", "long term memory", "agent memory",
               "memory management", "memory retrieval", "persistent memory", "personal memory"),
    "updates": ("memory update", "updating memory", "temporal reasoning", "conflict resolution",
                "stale", "outdated", "knowledge update", "forgetting", "memory conflict"),
    "tools": ("tool selection", "tool calling", "function calling", "tool use", "tool-use",
              "computer use", "permission", "authorization", "access control", "privacy leakage"),
    "context": ("context management", "context compression", "context engineering",
                "context window", "long-context", "prompt caching", "prefix caching",
                "context pruning", "token budget", "context selection", "context switching"),
}


def topics(row) -> list[str]:
    text = (row["title"] + "\n" + row["abstract"]).casefold()
    return [key for key, terms in TERMS.items() if any(s in text for s in terms)]


def selection(records, requested=(), text=()):
    for key, row in records.items():
        content = (row["title"] + "\n" + row["abstract"]).casefold()
        if not all(word.casefold() in content for word in text):
            continue
        tags = topics(row)
        if all(tag in tags for tag in requested):
            yield key, row, tags


def report(records, curated: set[str], start: date, through: date):
    years, tags, without_tags = Counter(), Counter(), 0
    digest = sha256()
    versioned = sha256()
    for ident, row, groups in selection(records):
        years[row["published"][:4]] += 1
        tags.update(groups)
        without_tags += not groups
        digest.update((ident + "\n").encode())
        versioned.update(encode(row))
    return dict(start=start.isoformat(), through=through.isoformat(), query=QUERY, source=API,
                count=len(records), years=dict(years), overlapping_topics=dict(tags),
                no_topic=without_tags, curated_count=len(curated),
                curated_matches=len(curated.intersection(records)),
                curated_missing=sorted(curated.difference(records)),
                sorted_ids_sha256=digest.hexdigest(), metadata_sha256=versioned.hexdigest(),
                terms_sha256=sha256(encode(TERMS)).hexdigest())


def collect(archive: Archive, start: date, through: date):
    candidates = archive.collect(start, through)
    ids = {Path(line.split(maxsplit=1)[1]).stem for line in CURATED.read_text().splitlines() if line}
    added = archive.curated(ids, start, through)
    return candidates, set(added), dict(sorted((added | candidates).items()))


def render_catalog(**payload) -> bytes:
    """Build a single offline file. No abstracts, runtime fetches or telemetry."""
    template = Path(__file__).with_name("agent_research_catalog.html").read_text(encoding="utf-8")
    script = template.split("<script>", 1)[1].split("</script>", 1)[0]
    digest = b64encode(sha256(script.encode()).digest()).decode()
    # Do not allow untrusted metadata to close the inert JSON data block.
    return template.replace("SCRIPT_HASH", digest).encode().replace(
        b"CATALOG_DATA", encode(payload).replace(b"<", b"\\u003c").replace(b"&", b"\\u0026"))


def catalog(records, curated: set[str], start: date, through: date) -> bytes:
    rows = [[row["id"], row["published"][:10], row["title"], tags, key in curated]
            for key, row, tags in selection(records)]
    rows.sort(key=lambda item: (item[1], item[0]), reverse=True)
    return render_catalog(rows=rows, start=start.isoformat(), through=through.isoformat())


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("command", choices=("fetch", "report", "search", "catalog"))
    parser.add_argument("--output", type=Path, help="offline HTML file for the catalog command")
    parser.add_argument("--start", type=date.fromisoformat, default=date(2022, 1, 1))
    parser.add_argument("--through", type=date.fromisoformat, required=True)
    parser.add_argument("--cache", type=Path, default=LOCAL)
    parser.add_argument("--topic", choices=TERMS, action="append", default=[])
    parser.add_argument("--text", action="append", default=[], help="case-insensitive title/abstract substring")
    parser.add_argument("--limit", type=int, default=25)
    parser.add_argument("--unread", action="store_true", help="exclude the local PDF list")
    args = parser.parse_args(argv)
    if (args.command == "catalog") != bool(args.output) or (args.output and args.output.suffix != ".html"):
        parser.error("only catalog takes --output and requires a .html path")
    if args.command != "search" and (args.topic or args.text or args.unread or args.limit != 25):
        parser.error("filter options require search")
    if args.limit <= 0:
        parser.error("--limit must be positive")
    archive = Archive(args.cache, args.command == "fetch")
    candidates, curated, records = collect(archive, args.start, args.through)
    if args.command == "catalog":
        write(args.output, catalog(records, curated, args.start, args.through))
        print(f"{len(records)} records in {args.output}")
    elif args.command == "search":
        selected = [(row, tags) for key, row, tags in selection(records, args.topic, args.text)
                    if not args.unread or key not in curated]
        selected.sort(key=lambda item: item[0]["published"], reverse=True)
        for row, tags in selected[:args.limit]:
            print(f"{row['published'][:10]} https://arxiv.org/abs/{row['id']} [{','.join(tags)}] {row['title']}")
        print(f"shown {min(len(selected), args.limit)} / {len(selected)}", file=sys.stderr)
    else:
        stats = report(candidates, curated, args.start, args.through)
        union = report(records, curated, args.start, args.through)
        stats["combined"] = {key: union[key] for key in (
            "count", "years", "overlapping_topics", "no_topic", "sorted_ids_sha256", "metadata_sha256")}
        print(json.dumps(stats, sort_keys=True, indent=2))


if __name__ == "__main__":
    main()
