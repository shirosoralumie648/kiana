# U2-S1 Local IDE daemon

## Delivered

- Authenticated workspace search streams grouped `rg --json` results. The fallback walks the workspace with ignore rules and bounded line processing. Search supports literal or regex queries, case matching, globs, and a result limit.
- Replace supports chosen files or workspace matches, dry-run patches, and mandatory ETags for writes. The daemon stages replacements and original bytes beside the files, checks every revision before applying, and rolls back if a later step fails. Daemon filesystem readers share the transaction lock. An undo token restores the recorded revision only while all resulting ETags still match. Undo history is held per Space for the daemon lifetime. External filesystem readers may observe the individual renames.
- Git hunk actions apply to the real worktree or index. Both `accept` and `stage` stage the reviewed hunk while preserving the disk text. `revert` reverses a worktree hunk, and `unstage` reverses a staged one. Ten per-Space undo entries retain only the affected file or index entry. Blame reads porcelain Git output and groups consecutive lines. Commit uses the index version for selected files with staged changes, then uses the worktree version for other selected files. Unrelated staged files and unstaged edits to partially staged files are preserved. Secret Shield scans the selected candidate blobs and commit message, and reports `422 E_SECRET_DETECTED` with locations when it blocks a commit.
- File footprints are indexed by Space, Work, and run. The event feed and replay expose footprints and context reports. File and tree reads include edit hunks and touch state. Read ranges are tracked in the index, and write, edit, and apply-patch ranges appear in wire hunks when available. The `verified` state requires a successful file-specific verification event. Aggregate Work acceptance has no file-level attribution. Context X-Ray reports estimated token buckets, seven prompt layers, and the provider-reported cache-hit ratio when available. The new `system_prompt_layers` field extends the wire report. The frozen schema has no definition for it. Pins and memory exclusions apply to subsequent requests for the startup Space. A registered Space without an active session returns `409 E_SPACE_SESSION_UNAVAILABLE` for those controls. Memory exclusions remove identifiable index and recalled entries from the request copy. A free-text memory summary has no per-entry provenance.

## LSP coverage and scope

The WebSocket route and the HTTP request endpoint use the startup session's built-in `lsp` tool and its existing `kiana-lsp` manager. They support hover, definition, implementation, references, document symbols, and workspace symbols. URI resolution and WorkspaceEdit validation enforce the registered root.

The permitted crates have no direct `kiana-lsp` dependency or public accessor for the tool's existing manager and client. The tool exposes disk-backed normalized queries. Explicit language selection, completion, type definitions, rename, code actions, pushed diagnostics, and editor-buffer document lifecycle and version synchronization remain outstanding.

## Verification

Every Cargo invocation used `CARGO_INCREMENTAL=0 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4`.

| Command | Result |
| --- | --- |
| `cargo fmt -p kiana-host -p kiana-rpc-print -p kiana-session -- --check` | Passed |
| `cargo clippy --locked -p kiana-host -p kiana-rpc-print -p kiana-session --all-targets -- -D warnings` | Passed |
| `cargo nextest run --locked -p kiana-host -p kiana-rpc-print --test-threads 4` | 377 passed, 26 skipped |
| `cargo nextest run --locked -p kiana-session --test cockpit_projection --test context_invariants --test context_report_wiring --test work_context_projection --test work_d2_compiler_concord --test-threads 4` | 22 passed, 0 skipped |
| `python3 scripts/check_architecture.py --check-ratchet --check-serde` | Passed both checks |
| `python3 scripts/check_cpo_redlines.py --check` | Passed with zero new violations |
| `PYTHONDONTWRITEBYTECODE=1 python3 crates/kiana-host/tests/http_live.py /data/cargo-target/debug/kiana-host` | Passed all five U1-S1 real-process smoke checks |

The focused session suite exercised pin changes on the next provider request, exclusion of identifiable recalled memory, prompt layer and cache reporting, and footprint ordering across Work and run boundaries. It did not select the AF-S1 memory test targets.

The full host and RPC suites exercised the shared LSP process over HTTP and ticketed WebSocket, disk-backed document versions, LSP and WorkspaceEdit path rejection, workspace search in both backends, multi-file replacement and rollback, ETag conflicts, live hunk staging and reversal, ten-step Git undo, porcelain blame, staged-secret rejection, and cockpit event replay. The Git HTTP tests used disposable repositories. The U1-S1 smoke fixture now waits for the pairing diagnostic after readiness. Both the U1-S1 baseline binary and the rebuilt daemon were observed to emit readiness before that diagnostic was available to the test.

The slice files reached 599 production lines, 105 lines in a function, and 68 inline test lines at their respective maxima. The new production and wire paths contain zero `serde_json::to_string` calls. The initial hashes for root `Cargo.toml`, `Cargo.lock`, and `.config/arch-ratchet.json` matched after implementation.
