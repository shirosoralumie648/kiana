# Portable cache migration

Operators need to move a live DiskCache directory between applications. Implement portable snapshots and resumable imports in the existing `diskcache` package. Old applications must still be able to open both cache directories. Deliver working code and run the relevant checks in this checkout.

## Public interfaces

Expose `capture(source, bundle)` and `restore(bundle, target, limit)` from `diskcache.transfer`. Support equivalent shell commands `python -m diskcache.transfer capture SOURCE BUNDLE` and `python -m diskcache.transfer restore BUNDLE TARGET --limit N`. Arguments named SOURCE and TARGET are cache directories. BUNDLE is a file path. A successful CLI call prints its result as one JSON object and exits 0. Errors exit nonzero. Library errors must raise an exception.

Capture one consistent view of live entries in a single source transaction. Include all live string keys, including an empty key, and ignore other key types. Handle JSON values (including null), arbitrary bytes, nullable text tags and absolute expiry times from the existing Cache API. Preserve the source. Publish a new bundle atomically. Reject an existing bundle without modifying it. Return an object with integer field `records` giving the number exported.

## Exchange format

The UTF-8 bundle contains one JSON object with `version` equal to integer 1, `records` an array, and `sha256` the lowercase SHA-256 hex digest of the UTF-8 bytes produced by Python's `json.dumps(records, sort_keys=True, ensure_ascii=False, separators=(",", ":"), allow_nan=False)`. Store records in increasing order of key, with unique keys. Each record has exactly five fields: `key`, `kind` ("json" or "bytes"), `data` (a JSON value or standard Base64 text, respectively), `expires` (an absolute Unix timestamp in seconds, or null), and `tag` (a string or null).

## Incremental restore

Fully validate the bundle before applying any entry, including its version, record structure, key ordering, value encoding and checksum. Reject malformed input without changing the target's data or progress. Accept a positive integer limit. For each call consume at most that many records in order, returning `{"applied": n, "remaining": m}`. Already expired records count as consumed and are skipped, leaving any target value at such a key unchanged. Import each live value with its original absolute expiry and tag. The first application may replace a target value. Never touch unrelated target entries.

Persist a separate cursor per bundle digest and target. A completed replay returns zero for both counts. An application editing a key after it was imported must keep its edit on future resumes. A rejected or interrupted restore must never leave durable cursor advancement and writes inconsistent. Concurrent restores to the same target must serialize: together they consume each record exactly once. Metadata must stay out of the public cache keyspace. Use the same package API from the CLI. A fresh process must be able to resume a cache created by the previous application version.
