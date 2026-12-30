"""Parse evaluation event scripts without running events or granting authority.

Fields in ``event`` are the shared #338 envelope except delivered_at_ms,
which only the delivery adapter can supply. Nothing in this module opens a
Work session, invokes a model, or changes a file.
"""

import json
from dataclasses import dataclass

from work_event_timeline import ScheduledEvent, Trigger

MAX_SAFE = 9_007_199_254_740_991
MAX_LINE_BYTES = 131_072
MAX_EVENTS = 1_000


@dataclass(frozen=True)
class Event:
    version: int
    id: str
    source: str
    kind: str
    occurred_at_ms: int
    source_revision: int
    content: str


@dataclass(frozen=True)
class ScriptEntry:
    event: Event
    schedule: ScheduledEvent


def _object(pairs):
    result = {}
    for key, value in pairs:
        if key in result:
            raise ValueError(f"duplicate key: {key}")
        result[key] = value
    return result


def _keys(value, keys):
    if not isinstance(value, dict) or set(value) != set(keys):
        raise ValueError("missing or unknown fields")


def _text(value, limit, *, nonempty=True):
    if not isinstance(value, str):
        raise ValueError("expected text")
    try:
        size = len(value.encode("utf-8"))
    except UnicodeEncodeError as error:
        raise ValueError("invalid Unicode") from error
    if size > limit or (nonempty and not value.strip()):
        raise ValueError("text is empty or too long")
    return value


def _integer(value):
    if type(value) is not int or not 0 <= value <= MAX_SAFE:
        raise ValueError("invalid integer")
    return value


def parse(lines):
    """Return validated entries, preserving input order; never deliver them."""
    entries = []
    ids = set()
    for line_number, line in enumerate(lines, 1):
        if line_number > MAX_EVENTS:
            raise ValueError("too many events")
        if not isinstance(line, str):
            raise ValueError("script lines must be text")
        try:
            size = len(line.encode("utf-8"))
        except UnicodeEncodeError as error:
            raise ValueError("invalid Unicode") from error
        if size > MAX_LINE_BYTES:
            raise ValueError("event line too long")
        try:
            data = json.loads(line, object_pairs_hook=_object)
        except (json.JSONDecodeError, RecursionError) as error:
            raise ValueError(f"invalid JSON on line {line_number}") from error
        _keys(data, ("event", "trigger", "notify"))
        raw = data["event"]
        _keys(raw, ("version", "id", "source", "kind", "occurred_at_ms", "source_revision", "content"))
        if type(raw["version"]) is not int or raw["version"] != 1:
            raise ValueError("unsupported event version")
        event_id = _text(raw["id"], 256)
        if any(not 33 <= ord(char) <= 126 for char in event_id):
            raise ValueError("event id must be printable ASCII without spaces")
        if event_id in ids:
            raise ValueError("duplicate event id")
        ids.add(event_id)
        event = Event(
            version=1,
            id=event_id,
            source=_text(raw["source"], 512),
            kind=_text(raw["kind"], 512),
            occurred_at_ms=_integer(raw["occurred_at_ms"]),
            source_revision=_integer(raw["source_revision"]),
            content=_text(raw["content"], 65_536, nonempty=False),
        )
        trigger = data["trigger"]
        _keys(trigger, ("kind", "value"))
        kind, value = trigger["kind"], trigger["value"]
        if kind in ("time", "model_calls"):
            _integer(value)
        elif kind in ("ticket_started", "ticket_finished"):
            _text(value, 512)
        else:
            raise ValueError("unknown trigger")
        schedule = ScheduledEvent(event.id, Trigger(kind, value), data["notify"])
        entries.append(ScriptEntry(event, schedule))
    return tuple(entries)
