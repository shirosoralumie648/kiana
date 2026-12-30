"""Evaluation-only scheduling of opaque event references; performs no delivery or I/O.

The caller observes real execution boundaries and supplies evidence after an
adapter has acted. This module does not interpret event bodies or make claims
about Work processing, and is not a production clock or event entry point.
"""

from dataclasses import dataclass


@dataclass(frozen=True)
class Trigger:
    kind: str
    value: int | str

    def __post_init__(self):
        if self.kind in ("time", "model_calls"):
            if type(self.value) is not int or self.value < 0:
                raise ValueError("time and model call count must be nonnegative integers")
        elif self.kind in ("ticket_started", "ticket_finished"):
            if not isinstance(self.value, str) or not self.value:
                raise ValueError("ticket boundary requires a ticket id")
        else:
            raise ValueError("unknown trigger")


@dataclass(frozen=True)
class ScheduledEvent:
    event_id: str
    trigger: Trigger
    notify: bool

    def __post_init__(self):
        if not isinstance(self.event_id, str) or not self.event_id:
            raise ValueError("event id required")
        if not isinstance(self.trigger, Trigger) or type(self.notify) is not bool:
            raise ValueError("invalid event")


class Timeline:
    """An isolated logical clock and deterministic, one-shot due queue."""

    def __init__(self, events, start_ms=0):
        if type(start_ms) is not int or start_ms < 0:
            raise ValueError("invalid initial time")
        self._events = tuple(events)
        if any(not isinstance(event, ScheduledEvent) for event in self._events):
            raise ValueError("invalid event")
        if len({event.event_id for event in self._events}) != len(self._events):
            raise ValueError("duplicate event id")
        self.now_ms = start_ms
        self._calls = 0
        self._boundaries = set()
        self._offered = {}
        self._records = {}

    def advance(self, now_ms):
        if type(now_ms) is not int or now_ms < self.now_ms:
            raise ValueError("clock cannot move backwards")
        self.now_ms = now_ms

    def model_calls(self, count):
        if type(count) is not int or count < self._calls:
            raise ValueError("model call count cannot decrease")
        self._calls = count

    def boundary(self, kind, ticket_id):
        trigger = Trigger(kind, ticket_id)
        if kind not in ("ticket_started", "ticket_finished"):
            raise ValueError("not a ticket boundary")
        self._boundaries.add(trigger)

    def due(self):
        """Offer due IDs once, in script order. Offering is not delivery."""
        result = []
        for event in self._events:
            trigger = event.trigger
            ready = (
                trigger.kind == "time" and self.now_ms >= trigger.value
                or trigger.kind == "model_calls" and self._calls >= trigger.value
                or trigger in self._boundaries
            )
            if ready and event.event_id not in self._offered:
                self._offered[event.event_id] = self.now_ms
                result.append(event.event_id)
        return result

    def record(
        self, event_id, *, action_at_ms, evidence, processed_at_ms=None,
        processing_evidence=None, affected_tickets=(),
    ):
        """Record an adapter's evidence; a pending offer is never a receipt."""
        if event_id not in self._offered or event_id in self._records:
            raise ValueError("event not offered or already recorded")
        if type(action_at_ms) is not int or not self._offered[event_id] <= action_at_ms <= self.now_ms:
            raise ValueError("invalid action time")
        if not isinstance(evidence, str) or not evidence.strip():
            raise ValueError("action evidence required")
        if processed_at_ms is not None and (
            type(processed_at_ms) is not int or not action_at_ms <= processed_at_ms <= self.now_ms
        ):
            raise ValueError("invalid processing time")
        if processed_at_ms is not None:
            if not isinstance(processing_evidence, str) or not processing_evidence.strip():
                raise ValueError("processing evidence required")
        elif processing_evidence is not None:
            raise ValueError("processing evidence requires a processing time")
        if not isinstance(affected_tickets, (tuple, list)) or any(
            not isinstance(ticket, str) or not ticket for ticket in affected_tickets
        ):
            raise ValueError("invalid affected tickets")
        if processed_at_ms is None and affected_tickets:
            raise ValueError("affected tickets require processing evidence")
        self._records[event_id] = {
            "action_at_ms": action_at_ms,
            "evidence": evidence,
            "processed_at_ms": processed_at_ms,
            "processing_evidence": processing_evidence,
            "affected_tickets": tuple(affected_tickets),
        }

    def records(self):
        return {event_id: dict(record) for event_id, record in self._records.items()}
