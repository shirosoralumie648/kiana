"""Synthetic, maintainer-defined cases for the offline memory experiments."""

import json
from pathlib import Path

LAYER = "project_shared"


def topic(id_, fact, value, source, version=1):
    return {
        "id": id_, "layer": LAYER, "fact": fact, "value": value,
        "source": source, "version": version,
    }


def lifecycle_cases():
    """Synthetic turns and independently authored storage and delivery expectations."""
    fixture = Path(__file__).resolve().parents[1] / "fixtures" / "memory-lifecycle.json"
    return json.loads(fixture.read_text(encoding="utf-8"))


# Calibration and holdout have disjoint task IDs, project names and fact values.
# Explicit descriptor ordering fixes the selector across all five depths.
TASKS = {
    "calibration": {
        "simple": [("Atlas", "UTC"), ("Kepler", "CET"), ("Vela", "JST"), ("Lyra", "PST")],
        "multi": [
            ("Haven", ("Thursday", "CSV", "UTC")), ("Rill", ("Tuesday", "JSON", "CET")),
            ("Moss", ("Saturday", "TSV", "JST")), ("Pine", ("Sunday", "XML", "PST")),
        ],
    },
    "holdout": {
        "simple": [("Orion", "GMT"), ("Cetus", "EST"), ("Crux", "MST"), ("Pavo", "EET")],
        "multi": [
            ("Alder", ("Monday", "YAML", "GMT")), ("Reed", ("Wednesday", "PDF", "EST")),
            ("Briar", ("Friday", "HTML", "MST")), ("Fern", ("Thursday", "TXT", "EET")),
        ],
    },
}


def calibration_cases():
    for split, families in TASKS.items():
        for family, examples in families.items():
            for project, answer in examples:
                if family == "simple":
                    expected = {"timezone": answer}
                    question = f"The current request explicitly specifies timezone {answer} for {project}. Return the timezone."
                    memories = [
                        ("timezone", "OTHER", "old region preference"),
                        ("format", "PDF", "unrelated export convention"),
                        ("weekday", "Friday", "unrelated old report convention"),
                    ]
                else:
                    expected = dict(zip(("weekday", "format", "timezone"), answer))
                    question = (
                        f"Return the authoritative current weekday, format and timezone for {project}'s weekly export."
                        " Use only the current memory supplied with the request. Use unknown for absent fields."
                    )
                    memories = [
                        ("weekday", answer[0], "weekly export policy"),
                        ("language", "English", "unrelated documentation policy"),
                        ("format", answer[1], "weekly export policy"),
                        ("backup", "daily", "unrelated storage policy"),
                        ("timezone", answer[2], "weekly export policy"),
                    ]
                memories += [(f"note{n}", "none", "unrelated project note") for n in range(len(memories), 8)]
                yield {
                    "id": project.lower(), "split": split, "family": family, "question": question,
                    "expected": expected,
                    "ranked": [
                        {"id": f"{project.lower()}-{n}", "layer": LAYER,
                         "fact": fact, "value": value, "source": source, "version": 1}
                        for n, (fact, value, source) in enumerate(memories, 1)
                    ],
                }
