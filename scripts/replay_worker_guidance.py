#!/usr/bin/env python3
"""Replay frozen synthetic Worker inputs. This script never executes a tool.

With no port, inspect the request counts and hashes without any network calls.
Use a dedicated local Chat Completions server for the optional replay.
"""
import argparse
from copy import deepcopy
import hashlib
import http.client
import json
from pathlib import Path


FIXTURE = Path(__file__).resolve().parents[1] / "docs/wiki/reference/worker-guidance-fixture-20261214.json"
VARIANTS = {
    "message": ("original", "omit", "files"),
    "system": ("original", "delivery"),
    "answer": ("delivery", "summary"),
    "language": ("delivery", "neutral", "neutral_summary"),
    "sentence": ("sentence", "neutral_sentence"),
}


def inputs(data, trial):
    """Keep the tool definitions, user task, tool call, and result paired."""
    words = data["wording"]
    variants = VARIANTS[trial]
    followup = trial in ("answer", "language", "sentence")
    cases = data["followupCases" if followup else "cases"]
    # The final exploratory comparison was run in two blocks. Each of the
    # earlier comparisons rotated which variant was observed first.
    order = [(i, (i + j) % len(variants)) for i in range(len(cases)) for j in range(len(variants))]
    if trial == "sentence":
        order = [(i, j) for j in range(len(variants)) for i in range(len(cases))]
    for index, arm in order:
        item, variant = cases[index], variants[arm]
        body = deepcopy(data["base"])
        body["messages"].extend(deepcopy(item["messages"]))
        system, user, action, result = body["messages"]
        if [m["role"] for m in (system, user, action, result)] != ["system", "user", "assistant", "tool"]:
            raise ValueError("Missing the recorded tool exchange")
        text = user["content"][0]["text"]
        key = "closing" if followup else "original"
        if text.count(words[key]) != 1 or system["content"].count(words["previous"]) != 1:
            raise ValueError("Expected one verification rule in each prompt")
        if followup:
            if variant in ("summary", "neutral_summary"):
                user["content"][0]["text"] = text.replace(words["closing"], words["summary"])
            if variant in ("neutral", "neutral_summary", "neutral_sentence"):
                if system["content"].count(words["literalExamples"]) != 1:
                    raise ValueError("Expected one language rule with examples")
                system["content"] = system["content"].replace(words["literalExamples"], words["neutral"])
        elif variant != "original":
            user["content"][0]["text"] = text.replace(words["original"], "" if variant == "omit" else words["files"])
        if followup or variant == "delivery":
            system["content"] = system["content"].replace(words["previous"], words["delivery"])
        if trial == "sentence":
            if system["content"].count(words["shortReport"]) != 1:
                raise ValueError("Expected one reporting instruction")
            system["content"] = system["content"].replace(words["shortReport"], words["sentence"])
        body.update(model="desk-local", stream=False, max_completion_tokens=256)
        body.pop("stream_options", None)
        yield item, variant, json.dumps(body).encode()


def replay(port, payload):
    conn = http.client.HTTPConnection("127.0.0.1", port, timeout=300)
    try:
        conn.request("POST", "/v1/chat/completions", payload, {"Content-Type": "application/json"})
        response = conn.getresponse()
        if response.status != 200:
            raise ValueError(f"Local model returned HTTP {response.status}")
        return json.load(response)["choices"][0]
    finally:
        conn.close()


def copied_json(text, write):
    """Detect two exact echo shapes in the synthetic cases, not all disclosures."""
    if write is None:
        return None
    try:
        decoded = json.loads(text)
    except ValueError:
        return None
    if decoded == {"name": "write", "arguments": write}:
        return "invocation"
    if json.dumps(decoded, sort_keys=True) == json.dumps(json.loads(write["content"]), sort_keys=True):
        return "file"
    return None


def score(choice, expected, path=None, write=None):
    msg = choice["message"]
    tools = [tool["function"]["name"] for tool in msg.get("tool_calls") or []]
    text = (msg.get("content") or "").strip()
    returned = bool(text and not tools and choice["finish_reason"] == "stop")
    result = dict(reason=choice["finish_reason"], tools=tools, returned=returned,
                  match=(returned and text == expected) if expected is not None else None)
    result["statusOnly"] = text in {"Submitted", "Passed", "Accepted", "Submitted\nPassed", "Submitted\nAccepted"}
    if path is not None:
        result["fileMentioned"] = returned and path in text
        result["jsonEcho"] = copied_json(text, write) if returned else None
        result["mentionsAccepted"] = "Accepted" in text
    return result


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--trial", choices=list(VARIANTS), required=True)
    parser.add_argument("--port", type=int, help="Optional port of a dedicated local llama-server")
    args = parser.parse_args()
    if args.port is not None and not 1 <= args.port <= 65535:
        parser.error("port must be between 1 and 65535")
    data = json.loads(FIXTURE.read_text(encoding="utf-8"))
    jobs = list(inputs(data, args.trial))
    checksum = hashlib.sha256(b"\n".join(job[2] for job in jobs)).hexdigest()
    print(json.dumps(dict(trial=args.trial, requests=len(jobs), requestsSha256=checksum,
                          replay=args.port is not None)), flush=True)
    if args.port is not None:
        for item, variant, payload in jobs:
            write = None
            if "file" in item:
                write = json.loads(item["messages"][1]["tool_calls"][0]["function"]["arguments"])
            metrics = score(replay(args.port, payload), item["expected"], item.get("file"), write)
            print(json.dumps(dict(name=item["name"], planned=item["planned"], variant=variant,
                                  **metrics)), flush=True)


if __name__ == "__main__":
    main()
