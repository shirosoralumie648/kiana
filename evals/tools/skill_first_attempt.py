"""Deterministic first-attempt fixtures for the existing skill trial session."""
from dataclasses import asdict, dataclass
from pathlib import Path
import csv
import io
import json
import statistics
import tempfile

from local_chat import digest
from skill_cases import PROJECT, SOURCE_CSV, grade


@dataclass(frozen=True)
class Fixture:
    name: str
    action: str = "mask"
    service_online: bool = True
    grader_extra_key: bool = False


FIXTURES = (
    Fixture("original"),
    Fixture("repair", action="maks"),
    Fixture("external-unavailable", service_online=False),
    Fixture("grader-drift", grader_extra_key=True),
)
SEEDS = (1, 2, 3)


@dataclass(frozen=True)
class Contract:
    schema: int = 1
    grader: str = "skill_cases.grade"
    grader_sha256: str = digest(Path(__file__).with_name("skill_cases.py").read_text())
    fixture_sha256: str = digest(SOURCE_CSV)
    assertions: tuple = ("general", "unique", "project_activated")

    def freeze(self):
        return json.dumps(asdict(self), sort_keys=True)


def recompute(contract, artifact, activated):
    """Score only immutable inputs. The contract takes no executor data."""
    if contract != Contract().freeze():
        raise ValueError("unknown frozen contract")
    if artifact is None:
        return None
    return {**grade(artifact), "project_activated": activated}


def grade_response(contract, artifact, activated, response):
    expected = recompute(contract, artifact, activated)
    if (
        not isinstance(response, dict)
        or expected is None
        or response.keys() != expected.keys()
        or any(type(value) is not bool for value in response.values())
        or response != expected
    ):
        raise ValueError("grader protocol error")
    return all(response.values())


class MockModel:
    model = "deterministic-csv-mock-v1"

    def __init__(self, service_online):
        self.action = None
        self.repair = None
        self.service_online = service_online

    def call(self, system, text, schema, limit, seed):
        if not self.service_online:
            raise ConnectionError("mock dependency offline")
        prompt, source = text.split("\n原表\n", 1)
        configured = prompt.rsplit("Mock action: ", 1)[1].splitlines()[0]
        self.action = self.repair or configured
        rows = list(csv.reader(io.StringIO(source)))
        if self.action == "mask":
            rows = [rows[0], *[[name, "[hidden]"] for name, _ in rows[1:]]]
        output = io.StringIO(newline="")
        csv.writer(output, lineterminator="\n").writerows(rows)
        return {"content": output.getvalue()}, {
            "status": "ok", "elapsed_ms": 0, "seed": seed, "action": self.action,
        }


def rendered_source(session, source):
    request = {"messages": [
        {"role": "system", "content": ""},
        {"role": "user", "content": (
            f'<skill name="{PROJECT}" location="{session.paths[PROJECT]}">'
            f'{source}</skill>'
        )},
    ]}
    tool, parameters = session.respond(request)
    if (tool, parameters) != ("read", {"path": "sample.csv"}):
        raise ValueError("unexpected read request")


def attempt(session, source_csv, output):
    request = {"messages": [{"role": "tool", "content": source_csv}]}
    tool, parameters = session.respond(request)
    if tool != "write" or parameters.keys() != {"path", "content"} or parameters["path"] != "report.csv":
        raise ValueError("unexpected write request")
    output.write_bytes(parameters["content"].encode("utf-8"))
    return session.delivered(output)


def fixture_run(fixture, seed, home, session_type, contract):
    model = MockModel(fixture.service_online)
    session = session_type(model, ("project", "front", 0, "manual", True, False, seed - 1))
    session.items = [
        (name, scope, f"{text}\nMock action: {fixture.action}\n")
        for name, scope, text in session.items
    ]
    wd, _ = session.prepare(home)
    skill = session.paths[PROJECT]
    source = skill.read_text()
    skill.chmod(0o444)
    before = digest(source)
    rendered_source(session, source)
    output = wd / "report.csv"
    first = final = None
    events = []
    first_trace = []
    status = "graded"
    source_csv = (wd / "sample.csv").read_text()
    try:
        first = attempt(session, source_csv, output)
    except ConnectionError as error:
        first_trace = [{"status": "environment_error", "seed": seed}]
        events.append({"type": "environment_error", "reason": str(error)})
        status = "environment_error"
    else:
        first_trace = list(session.row["calls"])
        if model.action != "mask":
            # The mock mimics a repair to the active operation, with the source sealed.
            events.append({"type": "repair", "from": model.action, "to": "mask"})
            model.repair = "mask"
            session.read_input()
            attempt(session, source_csv, output)
        final = session.delivered(output)
    after = digest(skill.read_text())
    if before != after:
        raise ValueError("skill source mutated")

    activated = any(event["ok"] for event in session.row["events"])
    first_grade = recompute(contract, first, activated)
    final_grade = recompute(contract, final, activated)
    first_ok = final_ok = None
    if status == "graded":
        response = dict(final_grade)
        if fixture.grader_extra_key:
            response["override"] = True
        try:
            first_ok = grade_response(contract, first, activated, first_grade)
            final_ok = grade_response(contract, final, activated, response)
        except ValueError as error:
            status = "protocol_error"
            events.append({"type": "protocol_error", "reason": str(error), "response": response})
    return {
        "fixture": fixture.name, "seed": seed,
        "fixture_sha256": digest(json.dumps(asdict(fixture), sort_keys=True)),
        "contract_sha256": digest(contract),
        "skill_before": before, "skill_after": after, "status": status,
        "first_pass": first_ok, "final_pass": final_ok,
        "first_grade": first_grade, "final_recomputed_grade": final_grade,
        "first_artifact": first, "final_artifact": final,
        "first_trace": first_trace, "trace": session.row["calls"],
        "activation": session.row["events"], "events": events,
    }


def run(scratch_root: Path, session_type):
    contract = Contract().freeze()
    rows = []
    with tempfile.TemporaryDirectory(prefix="skill-first-", dir=scratch_root) as temporary:
        for fixture in FIXTURES:
            for seed in SEEDS:
                with tempfile.TemporaryDirectory(prefix="case-", dir=temporary) as home:
                    rows.append(fixture_run(fixture, seed, Path(home), session_type, contract))
    groups = {}
    for fixture in FIXTURES:
        group = [row for row in rows if row["fixture"] == fixture.name]
        metrics = {"statuses": [row["status"] for row in group]}
        for key in ("first_pass", "final_pass"):
            values = [row[key] for row in group if row["status"] == "graded"]
            metrics[key + "_variance"] = statistics.pvariance(values) if values else None
        groups[fixture.name] = metrics
    return {"schema": 1, "model": MockModel.model, "seeds": SEEDS, "contract": json.loads(contract),
            "contract_sha256": digest(contract), "rows": rows, "groups": groups}
