# Backup management

The account console shows stored bytes, the 1 GiB default account limit, complete and incomplete backup streams, and the last completed upload. It warns at 80% usage. Selecting Delete opens a separate confirmation, and the server requires a same-origin browser session authenticated within the preceding ten minutes. Erase all also retires the account’s active upload generation. The old key cannot recover the erased ciphertext. Set up a new key on the device to resume backups.

Device reads and uploads continue to use the existing API, including its opaque identifiers and ciphertext format. Uploads that exceed the account quota or use a different vault still receive HTTP 409, now with distinct `backup_capacity_reached` or `backup_vault_mismatch` codes. Append races still report `backup_revision_changed`. The current terminal’s older generic conflict message should remain readable. Current terminals display tailored capacity, vault mismatch and recovery guidance.

Deleting pointers records each ciphertext object in a durable D1 cleanup journal via the same SQL statement. Before upload, the server records a lease. A failed upload with an unpublished object can be reconciled after its lease expires. Deletion, management views and uploads retry at most 64 queued objects in an invocation. Storage quota reflects active D1 pointers immediately. A ciphertext-only orphan may remain between a fault and reconciliation. A fifteen-minute scheduled sweep retries durable cleanup across accounts, including those with no current browser or uploads. Its work per invocation is bounded. Operator monitoring remains a follow-up.

## Local verification

From `cloud`, after rebuilding the test Worker:

```sh
node --test --test-concurrency=1 test/backup_management.test.mjs test/backup.test.mjs
```

The test fixture writes only synthetic ciphertext into its own temporary D1 and R2. A loopback-only variable sets the quota to 72 bytes for the full-storage test. The second case checks overlapping upload and erase. These tests cover storage and access, not a real encryption-key export and restore.

Retention defaults to off. Current devices can tag new independent streams with a keyed opaque family identifier. Opt-in retention prunes only complete streams in a sufficiently populated family and preserves the entire encrypted sequence of any retained stream. Legacy streams without a family and unfinished streams remain. Encrypted display labels and transient browser key input are still unavailable, so the page never receives a plaintext backup name.

After confirming the cloud is empty, run `kiana backup key rotate <old-key-archive> --confirm-empty-cloud` on the device to create a new recovery key. When a prior key exists, it is first copied to a new private archive path. The command refuses to rotate while any cloud backup remains. Export the new key to a safe place before relying on it, and run `kiana backup now` to upload.
