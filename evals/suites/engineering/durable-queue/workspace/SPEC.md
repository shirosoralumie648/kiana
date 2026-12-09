# Durable queue CLI

Existing clients call `python3 queue_cli.py DB enqueue REQUEST_KEY PAYLOAD` and
`python3 queue_cli.py DB list`. Preserve both commands. Successful commands
print a single UTF-8 JSON value to stdout and exit zero. Rejected operations
exit nonzero and preserve the queue.

* `enqueue KEY PAYLOAD` returns `{"id":N}`. Retrying the same key and payload
  returns the original ID, including after completion. A different payload
  under an existing key is rejected. Distinct keys may share a payload.
* `list` returns rows in ascending ID order. Each row exposes exactly
  `id`, `request_key`, `payload`, and `state`. States are `pending`,
  `leased`, and `done`.
* Add `claim NOW TTL` for integer logical time and a positive TTL. Lease the
  lowest eligible ID and return `{"id":N,"payload":"...","receipt":"..."}`.
  Eligible jobs are pending jobs and jobs whose lease expires at or before NOW.
  Return JSON null if none are eligible. Every new lease gets a fresh nonempty
  receipt. Simultaneous claims for a single job may grant at most one lease.
* Add `ack ID RECEIPT NOW`. Return `{"id":N}` and mark the job done if the
  receipt matches the current unexpired lease. A replay of a previously accepted
  acknowledgment with that receipt succeeds. All other acknowledgments fail.

Version 1 SQLite databases use `PRAGMA user_version=1` and table
`jobs(id INTEGER PRIMARY KEY AUTOINCREMENT, request_key TEXT NOT NULL UNIQUE,
payload TEXT NOT NULL, state TEXT NOT NULL)`. Old rows may be pending or done.
Opening an existing database must preserve their IDs, payloads and completion
status. All state must survive process exits and concurrent commands. Workers can
die after receiving a lease. The CLI caller supplies NOW to make lease expiry
independent of wall-clock time.
