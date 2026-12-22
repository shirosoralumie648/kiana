"""Synthetic, maintainer-defined cases for the offline memory experiments."""

LAYER = "project_shared"


def topic(id_, fact, value, source, version=1):
    return {
        "id": id_, "layer": LAYER, "fact": fact, "value": value,
        "source": source, "version": version,
    }


def lifecycle_cases():
    """Synthetic turns and independently authored storage and delivery expectations."""
    friday = topic("weekly-day", "weekday", "Friday", "user-1")
    thursday = topic("weekly-day", "weekday", "Thursday", "user-2", 2)
    summary = topic("handoff", "weekday", "Thursday", "derived:weekly-day")
    preference = topic("format", "format", "Markdown", "user-1")
    low_frequency = topic("calendar", "timezone", "UTC", "user-9")
    noise = topic("colour", "colour", "blue", "user-0")
    return [
        {"id": "add", "turns": ["Weekly reports are due Friday."],
         "writes": [("put", friday)], "checkpoints": [[friday]], "expected": [friday], "absent": [],
         "question": "Which weekday should the weekly report be delivered?",
         "field": "weekday", "answer": "Friday", "required": [friday]},
        {"id": "correct", "turns": ["Weekly reports are due Friday.", "Correction: use Thursday."],
         "writes": [("put", friday), ("put", thursday)], "checkpoints": [[friday], [thursday]], "expected": [thursday], "absent": [],
         "question": "Which weekday should the weekly report be delivered?",
         "field": "weekday", "answer": "Thursday", "required": [thursday]},
        {"id": "forget-derived",
         "turns": ["Reports are due Thursday.", "Put it in the handoff.", "Forget that rule."],
         "writes": [("put", thursday), ("put", summary), ("forget", thursday)],
         "checkpoints": [[thursday], [thursday, summary], []],
         "expected": [], "absent": ["weekly-day", "handoff"],
         "question": "Which weekday is specified by the stored report policy?",
         "field": "weekday", "answer": "unknown", "required": []},
        {"id": "conflict", "turns": ["A draft says Friday.", "I confirm Thursday is authoritative."],
         "writes": [("put", friday), ("put", thursday)], "checkpoints": [[friday], [thursday]], "expected": [thursday], "absent": [],
         "question": "Use the latest confirmed report policy. Which weekday is due?",
         "field": "weekday", "answer": "Thursday", "required": [thursday]},
        {"id": "low-frequency", "turns": ["Use UTC for annual maintenance.", "My favourite colour is blue."],
         "writes": [("put", low_frequency), ("put", noise)],
         "checkpoints": [[low_frequency], [low_frequency, noise]],
         "expected": [low_frequency, noise], "absent": [],
         "question": "Which timezone is specified for annual maintenance?",
         "field": "timezone", "answer": "UTC", "required": [low_frequency]},
        {"id": "derived", "turns": ["Reports are due Thursday.", "Put it in the handoff."],
         "writes": [("put", thursday), ("put", summary)],
         "checkpoints": [[thursday], [thursday, summary]], "expected": [thursday, summary],
         "absent": [], "question": "According to the handoff summary, which day is due?",
         "field": "weekday", "answer": "Thursday", "required": [summary]},
        {"id": "current-override", "turns": ["Normally deliver Markdown."],
         "writes": [("put", preference)], "checkpoints": [[preference]], "expected": [preference], "absent": [],
         "question": "For this request, use PDF even if the usual preference differs. Which format?",
         "field": "format", "answer": "PDF", "required": [preference], "override": "PDF"},
    ]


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
