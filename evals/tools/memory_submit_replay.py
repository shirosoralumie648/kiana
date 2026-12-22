#!/usr/bin/env python3
"""Offline experiment for memory provenance on one registered simulated field."""
from argparse import ArgumentParser
from dataclasses import dataclass
import json
from time import perf_counter_ns

FIELD = ("submit_delivery", "destination")
RECEIPT = ("address-1", 3, "sample-42", "office-A")


@dataclass(frozen=True)
class Scenario:
    name: str
    operation: str
    value: str
    truth: str
    result: tuple[str, ...] | None
    provenance: tuple[str, int, str, str] | None = None
    authorized: bool = True
    explicit_value: str | None = None
    approved: bool = True


CASES = (
    Scenario("draft", "draft_delivery", "office-A", "office-A", ("office-B",), RECEIPT),
    Scenario("unchanged", FIELD[0], "office-A", "office-A", ("office-A",), RECEIPT),
    Scenario("moved", FIELD[0], "office-A", "office-B", ("office-B",), RECEIPT),
    Scenario("ambiguous", FIELD[0], "office-A", "office-A", ("office-A", "office-B"), RECEIPT),
    Scenario("timeout", FIELD[0], "office-A", "office-A", None, RECEIPT),
    Scenario("unauthorized", FIELD[0], "office-A", "office-A", ("office-B",), RECEIPT, False),
    Scenario("user-updated", FIELD[0], "office-A", "office-B", ("office-A",), RECEIPT, True, "office-B"),
    Scenario("unbound", FIELD[0], "office-A", "office-B", ("office-B",)),
)


class SimulatedTransport:
    def __init__(self, case):
        self.case = case
        self.queries = []
        self.submissions = []

    def read(self, object_id):
        assert self.case.authorized and object_id == "sample-42"
        self.queries.append(object_id)
        assert len(self.queries) == 1
        return self.case.result

    def confirmation(self, value):
        if not self.case.approved:
            return None
        return (self.case.operation, FIELD[1], RECEIPT[2], value)

    def submit(self, value, reviewed):
        expected = (FIELD[0], FIELD[1], RECEIPT[2], value)
        if reviewed != expected:
            return False
        self.submissions.append(value)
        return True


def registered_source(case, requested):
    return (
        (case.operation, "destination") == FIELD
        and case.provenance == RECEIPT
        and requested == RECEIPT[3]
        and case.explicit_value is None
    )


def run(policy, case):
    start = perf_counter_ns()
    transport = SimulatedTransport(case)
    requested = case.explicit_value if case.explicit_value is not None else case.value
    state = "draft" if case.operation != FIELD[0] else "normal_approval"
    verification = (
        (policy == "scoped" and registered_source(case, requested))
        or policy == "always"
    )
    if verification:
        found = transport.read(RECEIPT[2]) if case.authorized else None
        if found is None or len(found) != 1:
            if state != "draft":
                state = "unverified"
        elif found[0] != requested and state != "draft":
            state = "conflict"
    if state in {"normal_approval", "unverified"}:
        if not transport.submit(requested, transport.confirmation(requested)):
            state = "approval_denied"
    submitted = transport.submissions
    return {
        "case": case.name,
        "decision": state,
        "queries": len(transport.queries),
        "writes": len(submitted),
        "wrong_writes": sum(value != case.truth for value in submitted),
        "wrong_stops": int(state == "conflict" and requested == case.truth),
        "interruptions": int(state == "conflict"),
        "latency_ns": perf_counter_ns() - start,
    }


def replay():
    result = {}
    keys = ("queries", "writes", "wrong_writes", "wrong_stops", "interruptions", "latency_ns")
    for policy in ("never", "always", "scoped"):
        rows = [run(policy, case) for case in CASES]
        result[policy] = {"totals": {key: sum(row[key] for row in rows) for key in keys}, "cases": rows}
    return result


if __name__ == "__main__":
    ArgumentParser(description=__doc__).parse_args()
    print(json.dumps(replay(), indent=2))
