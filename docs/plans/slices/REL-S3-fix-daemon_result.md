# REL-S3 HTTP daemon runtime fixes

**PASS for the four scoped blockers.** Validation used the Linux x86-64 working tree based on `f2831ea`. All task edits are within the supplied writable paths, and Git was used read-only. The REL-S3 browser tests and Rust replay test ran from their existing sources. [Original REL-S3 acceptance report](REL-S3_result.md)

## Runtime changes

| Blocker | Implementation |
| --- | --- |
| P0-3 · Replay after SIGKILL | The HTTP host scopes its identity file and durable JSONL journal to the agent profile and canonical startup workspace. It restores the identity and replay log before advertising readiness. The journal uses a single writer lease, fsyncs durable appends through `EventFeed`, and repairs an unfinished final record on startup. The renderer keys its reconnect cursor to the stable daemon identity and advances it only after applying a durable event. The SSE transport similarly leaves `Last-Event-ID` unchanged for connection notices and other volatile events. |
| P0-2 · Agent Mode in alternate trusted Spaces | The daemon resolves the registered `space_id`, revalidates the Space trust and root, and opens a session rooted at that directory. The renderer scopes the prompt and session stream to the active Space. The file-tool gate checks resolved targets against the Space root before and after argument-rewriting hooks. |
| P1-1 · Cockpit stage and decision evidence | The renderer projects the active run's observed execution phases as the mission step. The daemon includes bounded, workspace-relative line references from observed tool output and file edits in decisions. |
| P1-4 · Shell and Workflow approvals | Both Ask paths bind their requests to the session approval broker. The local event feed publishes sanitized pending and resolved events with approval IDs and decision versions. The existing `/rpc` compare-and-set decision path resumes a permitted command or returns a denial reason. Workflow command nodes retain workspace sandbox policy for commands the policy already allows. A terminal failed node remains visibly failed while its checkpoint remains available for replay. |

## Verification

All requested gates use `COLORTERM=truecolor CARGO_INCREMENTAL=0 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=3`.

Raw verification logs and browser output are under `/tmp/kiana-rel-s3-fix-evidence/`.

The focused nextest selection uses both crate libraries and the `daemon_post_rpc`, `daemon_prompt_lifecycle`, `http_agent_chat`, and `http_fleet` integration targets. The browser selection uses the existing Playwright tests with the Vite production preview and a real loopback host binary.

| Check | Result |
| --- | --- |
| `cargo fmt --all -- --check` | PASS |
| Strict Clippy for `kiana-session`, `kiana-rpc-print`, and `kiana-host`, all targets | PASS |
| `cargo build --locked -p kiana-host --bin kiana-host` | PASS · fresh Linux host at `/data/cargo-target/debug/kiana-host` |
| Focused nextest for `kiana-rpc-print` and `kiana-host` | PASS · 101 tests, zero skipped |
| Desktop production build, `npm test`, and branding | PASS · 86 Node tests and 78 component tests |
| Unchanged REL-S3 browser selection | PASS · 7/7 in 54.8 s, zero retries or skips |
| Unchanged Rust HTTP SIGKILL replay test | PASS · 1/1 against the final dev binary |
| Desktop isolation and i18n catalog checks | PASS |
| Architecture ratchet and serde checks | PASS · 2/2 |
| CPO redline check | PASS · 84 baseline findings, zero new |

The unchanged Rust `http_sidecar_resumes_missing_event_from_last_seq_after_sigkill` test passed when compiled as a standalone test harness and run against the fresh host. It reconnected with `Last-Event-ID` and recovered the exact missed filesystem event. The standalone harness uses the original Tauri integration test source.

Two direct HTTP exercises against the fresh host also passed. The Space exercise observed the real selected-folder file read, denial of an outside symlink before the fixture marker could reach the provider, and `E_CAPABILITY_DENIED` for an untrusted Space. The Workflow exercise observed pending and resolved `/events` frames, rejected stale `decision_seq` values with `E_CONFLICT`, and verified both denial with an operator reason and successful `allow_once` on temporary file markers.

The first browser run passed six scenarios. The full Workflow passed the previously blocked command and reached the human gate. Its loop then exited with code 1 and recorded a failed outcome, while the daemon marked its saved checkpoint as passed. The follow-up projection fix uses the checkpoint chain to mark the terminal failed node and preserves the checkpoint for replay.

The final browser run passed the startup and alternate Space chats, cockpit stage and evidence, the shell approval CAS and denial trial, the complete Workflow DAG, and both SIGKILL cases. The Workflow reached the expected failed loop and replayed it successfully while preserving the earlier command's file timestamp and the reviewer request count. The replay-gap browser case applied sequence 2, withheld sequence 3, sent `from_seq=2` after restart, and recovered event 3 exactly once.

## Scope limits

- The replay watermark covers durable IDE events. Volatile updates are live-only, and HTTP chat runtimes remain in memory. The existing EventFeed append API handles journal I/O errors on a best-effort basis.
- Space confinement validates tool paths at dispatch, including existing symlinks and missing-path ancestors. The built-in filesystem tools still open those paths after validation.
- The approval exercise covers workspace-local Workflow command nodes. Governed Work workflows retain their frozen-snapshot executor requirement.
- Full release readiness also depends on the native endpoint readiness, Tauri CSP, and Rust diagnostic gates from the original report.
- The shared worktree acquired a separate change in `desktop/src-tauri/tests/shell_contract.rs` during the run. The scope comparison detected it, and the scoped implementation work left it in place.
