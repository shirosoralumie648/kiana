"""Score the synthetic excerpts exported by the actual Rust history selectors."""
from collections import defaultdict
import json
import os
from statistics import mean
import subprocess

from local_chat import LocalChat

TARGET = {"corrected": "Monday", "shared_code": "Tuesday", "rationale": "database",
          "chat": "Monday", "unrelated": "unknown"}
MARKER = "KIANA_TEST_HISTORY "


def observations():
    run = subprocess.run(["cargo", "test", "--offline", "--locked", "-p", "kiana-session",
                          "--lib", "history_replay_pairs", "--", "--nocapture"],
                         check=True, stdout=subprocess.PIPE, text=True,
                         env=dict(os.environ, KIANA_TEST_HISTORY_REPLAY="1"))
    rows = [json.loads(line[len(MARKER):]) for line in run.stdout.splitlines() if line.startswith(MARKER)]
    if len(rows) != len(TARGET) * 2 or {(r["case"], r["dynamic"]) for r in rows} != {
            (name, mode) for name in TARGET for mode in (False, True)}:
        raise ValueError("incomplete or duplicated history observations")
    return rows


def evaluate(chat, rows):
    results = defaultdict(list)
    for row in rows:
        prompt = row.pop("evidence") + "\n" + row["question"]
        answer, trace = chat.choose("Use the latest applicable statement in this historical evidence. "
                                    "Choose the answer or unknown when absent.", prompt,
                                    ["Monday", "Friday", "Tuesday", "database", "weather", "unknown"])
        results["dynamic" if row["dynamic"] else "fixed"].append({
            **row, "answer": answer, "trace": trace, "correct": answer == TARGET[row["case"]],
            "stale": row["case"] == "corrected" and answer == "Friday",
        })
    return {"model": chat.model, "metrics": {key: {
        "evidence_complete": sum(r["complete"] for r in group if r["case"] != "unrelated"),
        "correct": sum(r["correct"] for r in group), "stale": sum(r["stale"] for r in group),
        "irrelevant_tokens": sum(r["irrelevant"] for r in group),
        "mean_retrieval_us": round(mean(r["search_us"] for r in group), 1),
        "mean_answer_ms": round(mean(r["trace"]["elapsed_ms"] for r in group), 1),
        "failed_requests": sum(r["trace"]["status"] != "ok" for r in group),
    } for key, group in results.items()}, "results": results}


if __name__ == "__main__":
    print(json.dumps(evaluate(LocalChat(), observations()), indent=2))
