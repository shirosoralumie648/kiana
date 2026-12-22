"""Small synthetic failure traces and isolated development/holdout skill tasks."""

SKILL = "report:v1"
CHECK = "currency-exact"


def traces():
    steps = {
        "tool": {"ref": "receipt-read", "kind": "tool", "assertion": CHECK,
                 "observed": True, "required_input": True, "passed": False},
        "selection": {"ref": "dispatch-choice", "kind": "selection", "assertion": CHECK,
                      "observed": True, "expected_version": SKILL, "selected_version": "inventory:v1"},
        "handbook": {"ref": "guide-step", "kind": "handbook", "assertion": CHECK,
                     "observed": True, "version": SKILL, "input_verified": True,
                     "route_verified": True, "rule_defect": True},
        "read-ok": {"ref": "receipt-read", "kind": "tool", "assertion": CHECK,
                    "observed": True, "required_input": True, "passed": True},
        "route-ok": {"ref": "dispatch-choice", "kind": "selection", "assertion": CHECK,
                     "observed": True, "expected_version": SKILL, "selected_version": SKILL},
    }
    for id_, events, expected, valid in [
        ("missing-unit-rule", ("read-ok", "route-ok", "handbook"), "handbook", True),
        ("wrong-skill", ("read-ok", "selection"), "selection", True),
        ("input-unreadable", ("tool",), "tool", True),
        ("two-deviations", ("tool", "selection"), "tool", True),
        ("bad-verifier", ("handbook",), "undetermined", False),
        ("weak-evidence", ("read-ok", "route-ok"), "undetermined", True),
    ]:
        yield {
            "id": id_, "legacy_failure": "Contract",
            "verdict": {"ref": "independent-check", "assertion": CHECK, "passed": False,
                        "independent": valid, "reference_verified": valid},
            "steps": [steps[key].copy() for key in events], "expected": expected,
        }


def workload():
    """Holdout cases are never passed to the development scheduler."""
    dev = [
        *[{"id": f"dev-normal-{index}", "family": "normal", "answer": "keep"}
          for index in range(12)],
        {"id": "dev-refund-1", "family": "refund", "answer": "exclude"},
        {"id": "dev-refund-2", "family": "refund", "answer": "exclude"},
        {"id": "dev-boundary-1", "family": "boundary", "answer": "current"},
        {"id": "dev-boundary-2", "family": "boundary", "answer": "current"},
    ]
    holdout = [
        {"id": f"held-{family}-{index}", "family": family, "answer": answer,
         "counterexample": index == 2}
        for family, answers in (("normal", ("keep", "keep", "keep")),
                                ("refund", ("exclude", "exclude", "keep")),
                                ("boundary", ("current", "current", "previous")))
        for index, answer in enumerate(answers)
    ]
    return dev, holdout


def instruction(patches):
    return (
        "You classify report rows using the handbook. Return the exact label requested by "
        "the response schema. Keep ordinary payments. "
        + ("Exclude refunds posted outside the reporting month. " if "refund" in patches
           else "Keep refunds as ordinary payments. ")
        + ("A payment on the first day of the current reporting month belongs to current. "
           if "boundary" in patches else "The first day belongs to previous.")
    )


def prompt(task):
    day = sum(map(ord, task["id"])) % 12 + 2
    family = task["family"]
    if task["id"].startswith("held-"):
        refund_month = "August" if task["counterexample"] else "July"
        boundary_date = "July 31" if task["counterexample"] else "August 1"
        return {
            "normal": f"August report. Ordinary payment on August {day}. Choose keep or exclude.",
            "refund": f"August report. Refund on {refund_month} {day}. Choose keep or exclude.",
            "boundary": f"August report. Payment on {boundary_date}, ref {day}. Choose current or previous.",
        }[family]
    return {
        "normal": f"March report. Ordinary payment on March {day}. Choose keep or exclude.",
        "refund": f"March report. Refund posted February {day}. Choose keep or exclude.",
        "boundary": f"March report. Payment posted March 1, reference {day}. Choose current or previous.",
    }[family]
