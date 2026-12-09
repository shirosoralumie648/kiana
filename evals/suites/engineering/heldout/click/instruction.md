# Durable batches for Click 8.1.8

A data-import service runs an existing Click command tree from Python. Its operations team uses the same tree from a terminal. Implement a reusable batch facility in the Click package so either client can start a batch and the other can inspect or resume it after a process restart. Keep existing Click commands and entry points compatible. Support local, non-interactive transactions on Linux using the standard library and this checkout's Click package.

## Python and terminal contracts

Expose `BatchError`, `run_batch(command, manifest, state, *, limit=None)` and `replay_batch(state)` from `click.batch`. `command` is an existing Click `Command` or `Group` object. `state` is a string or Path naming a batch state directory. `manifest` is the decoded JSON object. Both functions return a JSON-serializable report.

Provide equivalent operations through `python -m click.batch run --app MODULE:ATTRIBUTE --manifest FILE --state DIR [--limit N]` and `python -m click.batch replay --state DIR`. The app argument identifies a Click object in an importable Python module. Replay reads persisted results without importing the application, re-executing commands or requiring the original manifest. Print one JSON report to stdout. Exit 0 if every recorded command succeeded, including when some pending commands remain; exit 1 if any recorded command failed. These exit codes also apply to replay. Invalid input, unavailable state, a competing writer, and app loading errors raise `BatchError` for the SDK where applicable. For the CLI these conditions exit 2, leave stdout empty, and explain the problem on stderr.

## Protocol version 1

A manifest has exactly the keys `version` (the integer 1) and `commands` (a list, possibly empty). Each command has exactly `id` and `argv`. An ID is a nonempty string unique within the entire list. `argv` is a list of strings; these are already separated arguments. Validate the whole manifest before invoking any command. `limit`, when supplied, must be a nonnegative integer; zero records the manifest and runs no commands.

Run commands in manifest order, through normal Click dispatch. Preserve root/group options, context objects, nested commands, typed arguments and options, repeated options, non-ASCII values and whitespace inside an argument. For each command capture the integer exit code and separate text streams. Command output must be captured once, confined to the corresponding record, and include original trailing newlines. A Click usage error or a callback failure completes that entry and the batch continues with the next entry. Inputs are non-interactive. Stream capture should have the semantics of Click 8.1.8's `CliRunner(mix_stderr=False)`.

A report has exactly these fields:

```
{"version": 1, "total": 2, "pending": 1, "results": [
  {"id": "first", "exit_code": 0, "stdout": "imported\n", "stderr": ""}
]}
```

Persist the manifest at initialization. A subsequent call with the same ordered IDs and exact arguments resumes it. Changes to the order, to an argument, or to the set of entries must fail before any new invocation or state mutation. JSON object key order, encoding choices, and insignificant whitespace in the manifest file do not affect identity. `limit` caps **newly recorded** entries in this call. Previously recorded failures and successes stay in order and keep their original output.

## Process lifecycle

Commit each completed result before dispatching the next command. Allow only one active writer per state directory, including across separate CLI and SDK processes. A second writer fails promptly while a callback is running. Replay can read the last committed prefix during that time. If the writer is killed mid-callback, a new process must be able to resume: committed entries are retained, and the interrupted entry and its unstarted successors remain eligible. Application callbacks are responsible for their own external side effects if interrupted between execution and recording. Independent batches may use different state directories. Storage formats and locking mechanisms are implementation choices.
