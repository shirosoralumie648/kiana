# Kiana implementation specification — evidence-driven delivery plan

> v1.0 · Based on 7 uploaded audit reports, primarily 03/05/06.
> This is a proposed work plan; source locations and risk classifications must be verified on the actual checkout.

## 0. Execution mode and work ordering

A. **Baseline & spec lock**: do not code first. Confirm current SHA; map exact functions; enumerate existing tests; record ADR for authority of Work/Session/Run, Context Compiler entry and policy default. Cross-check TS reference parity for behavioral changes.

B. **Foundation G0**: harden data integrity/security and request construction before exposing new Worker capabilities.

C. **Vertical slice G1→G3**: attach existing subagent to product, provide Work identity, build work-aware context, achieve bounded background, verification and recovery.

D. **Product readiness G4**: real E2E and regressions, operator runbook, known limitations, unverified claims.

The dependency graph below is a priority order, not a requirement to serialize all independent research/design:

```
BASELINE
 ├─ I-01 atomic session + writer lease ── I-02 recovery identity/order ──────┐
 ├─ I-03 capability security boundary ────────────────────────────────────┐  │
 ├─ I-04 final provider request/memory path ───────────────────────────┐  │  │
 └─ I-05 daemon event contract ────────────────────────────────────────│──│──│
                                                                       │  │  │
                                                W-01 profile/Work/task ◄──┘  │
                                                  │                          │
                                                W-02 context ◄── I-04        │
                                                  │                          │
                                                W-03 worker/background ◄─────┘
                                                  │
                                                W-04 verification
                                                  │
                                                W-05 work recovery
                                                  │
                                                W-06 user work switching
```

Important: W-01 depends also on I-01/I-02/I-03. W-03 must not be released without permission and bounded execution. I-05 should be done by first externally visible background status flow. Behavior changes to defaults require parity analysis and explicit ADR, not silent toggles.

## 1. Work package template — mandatory for every change

Before implementation, each owned package must include:

- `ID`, goal and linked audit finding/source lines.
- Existing entry, existing implementations, unused/dead code and consumers.
- Exact architectural decision (with alternatives rejected), type/contract changes, backwards compatibility.
- Edit-file ownership list and conflict-sensitive dependencies.
- Test first: unit/integration/fault/E2E and precise assertion targets; provider boundary capture where relevant.
- Deterministic run commands, budget and rollback/migration plan.
- Independent code reviewer and evidence auditor different from implementation context.
- Gate conditions and risk/unknown status.

Do not assert a file/symbol exists until rechecked on live commit. No new module or new Agent type unless existing source cannot express the behavior.

## 2. Foundation packages

### I-01 — Session atomicity and single writer

Sources: `kiana-session-core/src/session_manager.rs` around `rewrite_file` and append; `kiana-session/src/agent_session.rs` recovery and execution claim. Current report cites ~5000–5017, 5077–5125, 2354–2377.

Design:
1. Per-session exclusive cross-process lease acquired before any recovery mutations; read-only introspection allowed.
2. Same-directory temp write, flush/fsync, atomic rename, directory fsync. Do not change persisted JSONL semantics unknowingly.
3. Append integrity checks: expected leaf/parentId/sequence and lease holder.
4. On Busy: zero mutation, typed failure; release on dispose/process death; process fingerprint handles PID reuse.
5. Minimize duration of lock critical section without relaxing ownership semantics; document filesystem assumptions.

Required tests: forced write interruption, no partial JSONL; concurrent two-process open; Busy path hash unchanged; resumption after writer exits; backward reading of legacy files. No fake-only gate for concurrency.

### I-02 — Recovery semantics and profile identity

Sources: `kiana-session/src/agent_session.rs`, `continuity.rs`, `execution.rs`, `subagent/runner.rs`, `subagent/runtime.rs`, `subagent/work.rs`.

Design:
1. Plan recovery read-only; apply after writer lease+execution claim.
2. Separate replay intention from dispatched action; crash windows explicitly modeled. Never re-execute unsafe tool from a chat transcript without idempotent receipt.
3. Expose SDK/RPC recovery continuation if supported; subagent tool-call pairing repaired before provider request.
4. Store profile revision+stable digest of model/tools/prompt/permissions; reject resume with drift unless explicit bounded migration.
5. Treat recovery state as monotonic, auditable Work/Run transitions.

Tests: crash before dispatch, after dispatch, after tool side effect but before recording; subagent suspended call repair; profile drift; two-process ownership.

### I-03 — Permission policy, trust and tool host boundary

Sources: `kiana-permissions`, `kiana-sandbox`, `kiana-tools` (`read`, `bash`, `apply_patch`), `kiana-extensions`, `kiana-mcp`, `kiana-resources`, `kiana-session`.

Design:
1. Trace original TS parity before changing default setting. Establish desired first-run trust model and document opt-in/bypass behavior clearly.
2. Enforce per-resource read paths, shell environment filtering and path-aware patch permissions.
3. Extension process invocation and MCP tools receive comparable capability and execution checks; third-party annotations are hints only.
4. Child/Worker grant is a subset of parent authorization; provenance prevents untrusted documents from acting as system instructions.
5. Persist redacted authorization decisions; authorization separate from LLM output.

Tests: default non-bypass unauthorized read denied/asked, secret never reaches request payload; shell env scrub; patch paths; extension spawn, MCP false read-only annotation; read-only reviewer cannot write or run bash.

### I-04 — One final request path

Sources: `agent_session.rs` around `prepare_run`, `prepare_request`, MessageEnd and `projection`; `sdk.rs` stream_fn; `request_policy` and memory wiring tests.

Design:
1. Define one request preparation pipeline used by all ModelRuntime calls.
2. Preserve canonical transcript projection; inject request-only ephemeral memory **after** projection so it actually reaches network request, without duplicating persisted user entry.
3. Validate context transformation failure paths: explicit fail or safe fallback with diagnostics; never silently replace all context with empty messages.
4. Apply request policy (capability, output budget, cache boundaries) at a point all CLI/RPC/SDK/subagent calls cross.
5. Capture final request role/source/hash metadata at transport boundary for deterministic test. Snapshot source IDs and policy version.

Tests: mock transport sees memory content, canonical JSONL excludes ephemeral; no duplication on retry; SDK path honors policy; transformer/listener failures are visible; old single-session behavior retained.

### I-05 — Daemon output/event contract

Sources: `kiana-rpc-print/src/daemon.rs`, output transport and existing event serialization.

Design: correct event classification and channel, consistent versioned JSON, proper `dispose`/completion notification, no silent dropping. Preserve existing compatibility.

Tests: start/stream/terminal events through daemon on a real binary, forced cancellation and error case, replay/consumer restart where promised.

## 3. Product vertical slice packages

### W-01 — Agent Registry and real delegation

Reuse `AgentDefinitionLoader`, `spawn_named_subagent*`, `SubagentRuntime`, `WorkStore`; confirm existing schemas and choose a minimal product-facing path (`task` tool or CLI/RPC delegate) in ADR after comparison with reference implementation.

Requirements: usable named Agent Profile from actual product; broken profile visible as parse error; current turn binds `parent_turn_id`; durable `work_id/run_id`; spawn event in parent; work result visible; profile hash persists. Expose stable SDK boundary without depending on session internals. Do not silently accept inert profile attributes.

Tests: new named Agent defined without editing core runtime; real tool/CLI sees and launches it; parent event contains IDs; worker's tool permission differs from parent; restart/definition drift handled. Product E2E not satisfied by faux-provider alone.

### W-02 — Minimum Work-aware dynamic context

MVP selection via explicit Work ID, no semantic classifier requirement yet. When no Work is active maintain legacy transcript projection. When Work selected, construct from trusted base, current message, relevant recent global turns, Work-linked history, task state and evidence references, request-only memory. Preserve original JSONL history.

`ContextRevision` is generated for actual request, not speculative report. Tool-call/result pairs remain valid. No cross-work contamination, but deliberate cross-work comparison is possible via explicit selection. Add bounded `search_history` retrieval for archived/compacted original turns if scope requires it. Avoid sensitive raw payload logs.

Tests: A→B→A with unique canaries; actual provider request contains only allowed relevant material; memory survives projection; `ContextRevision` matches payload digest; old no-Work session unchanged; deterministic token-budget behavior.

### W-03 — Bounded background Worker execution

Reuse existing `spawn_named_subagent_with_work_in_background` and background manager. Add global capacity limiter and queue; per-work timeout/cancellation; distinguish queued/running/terminal; parent receives structured completion event and evidence refs; status persists across user conversation switching. Runtime/Worker instances do not own canonical Work state.

Tests: 3 Workers with cap 2, correct FIFO/priority policy, no duplicate terminal event after restart, cancel and timeout bounded, tool effects accurately tracked. Check `LocalSet` blocking hazards and spawn_blocking boundary.

### W-04 — Independent verification gate

`WorkResult.execution_success` is a claim; acceptance checks verify observed artifacts, actual workspace root, test exit code and receipt digest. Under `RequirePassed`, `Unverified` cannot pass. Reviewer reads independent evidence with strictly read-only capability. Structured findings with severity can block acceptance according to policy. One verification owner; no default ReportOnly for delegated work that claims acceptance.

Tests: good/passing → Accepted; failed tests → Rejected/NeedsRepair; missing evidence → Unverified; reviewer error-level issue blocks; reviewer cannot modify workspace; runner cannot forge command output digest.

### W-05 — Work/run durable recovery

Read-only recovery classification, lease before writes, background resumer and reconciliation, safe checkpoint restore requiring user consent when it could overwrite workspace, profile hash validation. Explicit unknown side effects; no unconditional retry for shell/API operations. `--resume` and SDK/RPC use one state machine.

Tests: SIGKILL during tool with side effect; restart and inspect, no extra side-effect line; subagent/parent tool pairing correct, status `Interrupted` or safely resumable; reject profile drift; two-process ownership; OS process orphan cleanup as applicable.

### W-06 — Human work switching and status

Add minimal usable `/work list|show|switch|resume|verify` or equivalent CLI/RPC/SDK interfaces. Explicit selection persisted via `active_work_id` event. Session switch must not kill authorized, persisted Worker; active tasks remain queryable. Natural-language Focus Resolver reserved for next phase after deterministic behavior works.

Tests: one conversation A→B→A, work listing across restart, running worker survives or is durably reconciled, no confusion between session and work identity, failure details visible.

## 4. Deliberately deferred work

- Full durable Harness/TaskScheduler replacement or new separate executor stack.
- General DAG and join-policy engine.
- New object runtime/chord migration.
- Remote worker cluster and full A2A.
- Large-scale embedding/knowledge-graph retrieval or fully learned Focus Resolver.
- Generic multi-agent auto-planner and additional agent personas unrelated to MVP.
- Full visual UI, model-based scoring suites, unbounded benchmarking jobs.

Do not delete these libraries without independent migration plan. Mark scope frozen and document API contracts, rather than implementing redundant new code.

## 5. Evidence and gate matrix

| Gate | Required real evidence | Special negative test |
|---|---|---|
| G0 | DUR-01/02, SEC-01 | Busy cannot mutate; credentials never enter provider request |
| G1 | SDK-01, ORCH-01 | Product missing delegate must fail clearly, no pretend success |
| G2 | CTX-01/02 | B canary absent from A provider payload |
| G3 | WORK-01, VER-01, REC-01 | Unverified not Accepted, crash no duplicate side effect |
| G4 | COMP-01, targeted suite, operator runbook | Existing normal coding task still works |

For each test include: exact command, base commit, tool version, test fixture, signed/digested evidence path, exit code, expected and observed result, known exclusions. Real provider network tests need an approved model endpoint and scrubbed credentials; when unavailable use local protocol capture for deterministic request verification and mark external-model part `UNVERIFIED`.

## 6. Operational plan: high token allowance, 16C/32G host

### Allocation
- Reasoning: 6–10 concurrent read-only reconnaissance / design / adversarial reviewers. They should inspect distinct modules and emit short structured findings + code refs rather than send entire source to coordinator.
- Writing: 2–3 writers in isolated worktrees with non-overlapping file scopes. Conflict-sensitive I-01/I-02 and I-04/W-02 must be serial or carefully staged.
- Build: **one** Cargo/Nextest coordinator with exclusive build slot and manifest of current worktree SHAs. Start `CARGO_BUILD_JOBS=4` and Nextest 4–6 threads; profile and adjust with memory/disk telemetry.
- Full tests only at integration checkpoints, not at every worker change. Targeted fast tests after each diff. One full end-to-end gate per milestone, subject to sufficient disk.
- Beware last audit grew target directory from ~8.2 GiB to ~56 GiB and consumed ~48 GiB extra disk; stop builds before ENOSPC. Never run `cargo clean`, `rm -rf target`, or uncontrolled extra `CARGO_TARGET_DIR`s without user approval.
- Keep `cargo` heavy operations off shared worktree concurrency. A build worker should maintain one consistent integrated commit; test agents must not compile mutually inconsistent snapshots.
- Token-rich review: use cross-model or separate-context adversarial reviewers, test generation and independent evidence verification. More token **does not prove** correctness: require reproducible tests.

### Parallel design wave
Run read-only audit on independent domains: (A) session file atomicity, (B) security and tools, (C) request/context pipeline, (D) subagents and Work, (E) checkpoint and recovery, (F) acceptance/verification. Each returns concrete file:line evidence, potential spec deviations and tests. Integrator consolidates and authors ADRs.

### Controlled implementation wave
Parallel safe packages after ADR lock: I-01 writer + I-03 security + I-04 request pipeline (distinct ownership where feasible), while I-02 does design review. I-05 daemon as independent patch. Then integrate through one build slot, begin W-01 and W-02. W-03 depends on available Work and correct security, W-04 on Worker result, W-05 on persistence, W-06 on completed work models.

### Token allocation policy
Spend larger effort on requirement ambiguity, threat modeling, protocol invariants, failure injection plans and cross-review. Reserve cheaper models for indexing and localized low-risk unit test changes if configured. No endless self-review; cap review iterations per gate unless novel reproducible P0/P1 findings. If gate fails, localize the failure and repair rather than open new speculative design branches.

## 7. Required artifacts and reporting contract

Store under `docs/implementation/kiana-v1/` (or agreed equivalent; repository path may require exemption from ignore rules):
- `CURRENT-BASELINE.md` — source HEAD, dirty state, audit inputs, confirmed divergences.
- `ARCHITECTURE-ADR.md` — module boundaries, owner of Work, Context Compiler and permission enforcement.
- `DEPENDENCY-PLAN.md` — work graph, owner files, merge ordering.
- `EVIDENCE-MATRIX.md` — requirement ID ↔ source ↔ test ↔ actual evidence.
- `GATE-STATUS.md` — G0...G4 PASS/FAIL/UNVERIFIED, with blockers.
- `TEST-LEDGER.md` — exact commands/results/time/disk with no secrets.
- `DECISIONS.md` — approved intentional behavior differences from TS/reference.
- `KNOWN-GAPS.md` — unresolved risks, deferred work, no false completion claims.
- `OPERATOR-RUNBOOK.md` — executable quickstart, status, recovery, debugging.

At end of each milestone, include changed SHA/files, executed tests, observed outcomes, unverified cases, risk deltas, known incompatibilities and independent reviewer verdict. Do not say 'done' until gate passes.
