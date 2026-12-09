# Durable changesets for TinyDB 4.8.2

A catalog service stores documents in several tables in one TinyDB JSONStorage file. A worker may resend an entire batch after losing its reply or restarting. Add an opt-in changeset API to this repository so callers can atomically publish related changes and safely replay them.

Provide two functions and an exception class in `tinydb.changesets`:

* `apply_changeset(path, change_id, operations) -> dict` commits a nonempty ordered list of operations. `path` can be a string or a pathlib.Path to a local JSONStorage file. `change_id` is a nonempty string scoped to this database. Return `{"id": change_id, "versions": [v1, ...]}` in operation order.
* `current_version(path, table, doc_id) -> int` returns the last committed changeset version for that document. It starts at 0, including for an ordinary TinyDB document created before its first changeset.
* Raise `ConflictError` for a stale expected version, deleting a missing document, or reusing a committed change ID with different operations.

A put is `{"op":"put","table":"books","doc_id":17,"expected":0,"document":{"title":"First"}}`. Replace the complete document at that exact ID. A delete is `{"op":"delete","table":"books","doc_id":17,"expected":1}`. Each successful operation advances that document's version by exactly one. A deleted document retains its version until reused. Tables have independent ID spaces. The standard default table is named `_default`.

One stale item rejects the **whole** batch, even across tables. An unsuccessful attempt leaves its change ID available. Resubmitting an identical successful batch returns its original receipt, including after later writes or a process restart. JSON object member order does not change a request's identity. Changing the order of the operations does. A receipt belongs only to the target database file.

Reject invalid input with ValueError before publishing any change. Table names are nonempty strings, document IDs are positive integers, expected versions are nonnegative integers, and booleans are invalid integer arguments. A put requires a JSON object and a delete carries no document. A batch may address each (table, doc_id) only once. A single metadata table named `__tinydb_changesets__` is reserved for implementations which need it. Neither changeset operation may target this name.

On local Linux filesystems, concurrent processes submitting changesets must have a serializable result. Two writers racing the same expected version produce exactly one winning change ID. Concurrent deliveries of the same change produce the same receipt. Killing a writer must leave a recoverable, complete old or new batch; retrying the interrupted request converges on one committed result. Use the Python standard library and the project's existing dependencies.

Support fresh files and existing TinyDB JSONStorage documents. After closing and reopening TinyDB, callers must be able to query, insert, update and remove documents through ordinary TinyDB APIs with stable IDs, and other tables and fields must survive. Keep changeset versions and receipt markers out of user documents. Legacy readers/writers in these compatibility scenarios open after earlier writers have closed. Only changeset calls require concurrent-writer coordination. Include regression coverage for the public behavior.
