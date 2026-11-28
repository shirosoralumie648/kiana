# Kiana — Work-Centric Heterogeneous Agent Platform

> Product & Architecture Specification · v1.0 · 2026-11-10
> Status: proposed implementation spec, **not** a statement of implemented features.
> Audit baseline: `912471064eb65f99c6391d63cd0e09578148f8d3`, report freeze `2026-11-10T15:28:01+08:00`.
> Before editing, verify live HEAD, branch, dirty state, and read repository policy. If different, prepare a delta report before proceeding.

## 0. Authoritative inputs and source of truth

Read, in order: `reports/architecture-audit/00-executive-summary.md`, `01-repository-inventory.md`, `02-module-maturity-matrix.md`, `03-critical-path-audit.md`, `04-test-and-runtime-evidence.md`, `05-architecture-risks.md`, `06-prioritized-roadmap.md`.

The seven documents are **audit claims, not infallible truth**. Confirm each edited component by reading frozen/current source and tests. Source of implementation truth: checked-out source + reproducible runtime observations. Source of user/product requirements: this spec plus explicit user instructions. Source of historical evidence: audit reports, with limits explicitly preserved.

Known baseline findings, to verify before modification:
- Working basic coding agent: real CLI/print/JSON/RPC session loop, model provider, tools, session JSONL; audited 3,974 independently run passing tests across 11 crates; product E2E A–F covers only specified paths.
- Subagent / Work / WorkGraph exists mostly in library and mock-heavy tests, unavailable via ordinary product tool/interface.
- Context is predominantly full active-branch projection + compaction, not work-sensitive selection; ephemeral `<memory-context>` may be lost when `prepare_request` rebuilds canonical projection.
- Session rewrite via truncated file, absent cross-process writer lease, recovery-side effects before ownership check; default permission/sandbox boundary lacks protections.
- Verification/acceptance is not yet a product-enforced gate; Work-level durable recovery not proven end-to-end.
- Do not claim all 23 modules need rewriting; avoid creating a parallel runtime.

## 1. Product vision

One continuous conversation is the user's interface. Real underlying state is a collection of work items, agent runs, evidence, artifacts, and immutable interaction events. For each model invocation, the system creates a **versioned, reconstructible context view** appropriate to its task and agent role. Specialized workers run independently of conversational attention. The system verifies results, supports cancellation/recovery and respects permissions.

Principle: **Conversation as Interface; Work as State; Context as Computed View.**

### 1.1 MVP target capabilities

1. Preserve existing Coding Agent baseline behavior and SDK public contracts unless intentional, documented and tested changes are approved.
2. Compose Agent Profiles from existing runtime, tools, policy, context and lifecycle capabilities without hardcoded new variants for each role.
3. From real CLI/RPC/SDK entry, create Work, delegate to one independent Worker, emit durable events, read actual status and result.
4. Use explicit Work selection to switch a single conversation among two work items without mixing their private historical facts; conserve full original transcript for audit.
5. Build the actual provider request via one canonical Context Compiler path; capture the final request's provenance, hashes, estimates and policy version; test at transport boundary.
6. Enforce permissions and acceptance before claiming `Verified`/`Accepted`.
7. Recover after abrupt termination, preserving ownership and side-effect semantics.
8. Exhibit the entire flow through automated end-to-end tests on actual product executable; operator can inspect progress through CLI/RPC.

### 1.2 Explicit non-goals for this delivery

No full LLM-based Focus Resolver, embeddings at scale, general DAG scheduler, remote cluster, distributed consensus, autonomous unrestricted ops, broad plugin marketplace, rewriting Pi core, replacing JSONL with new database, or large UI redesign **before** the above passes. Do not add new crates merely to mirror conceptual modules.

## 2. System boundaries

### 2.1 Runtime plane

Existing `kiana-agent-core` and `kiana-session` execute LLM turns and tool calls. A Worker gets an independent execution identity, profile revision, tool capability set, task context and lifecycle. It must not require the user's Conversation Agent to hold all its transient details.

### 2.2 Work control plane

`Work` is a durable business object. `Run` is an attempt; `Turn` is a message interaction; `Session` is a conversation transcript; `AgentInstance` is a concrete ephemeral executor. None are synonyms.

`WorkStore` owns authoritative work transitions. The conversation timeline records relationships and user-visible events but is not the sole work-state database. Other read models (WorkGraph, UI panels) are projections, not state owners.

### 2.3 Context plane

`FocusResolver` chooses a current Work ID (MVP: explicit command/API, later semantic resolution), `ContextPolicy` chooses evidence and relevant history, `ContextCompiler` validates and serializes the final LLM request. The compiler receives TaskState and retrieval results through bounded providers. Retrieval data is **data**, not instructions.

### 2.4 Governance and verification plane

A deterministic policy gate protects each sensitive tool and all invocations regardless of whether they originate from CLI, MCP, SDK, extension or subagent. Acceptance is defined by machine-verifiable evidence first; optional reviewer opinions are advisory until validated. Explicit approval is required for risky host effects.

## 3. Canonical identities and record contracts

Do not duplicate conflicting structs if suitable ones exist. Inspect and evolve current types. The following are semantic requirements, not directives to rename existing Rust types.

- `workspace_id`: security/organization namespace.
- `project_id`: optional longer-lived project scope.
- `conversation_id` / `session_id`: UI timeline.
- `message_id` / `turn_id`: immutable user/assistant event identities.
- `work_id`: stable logical task identity across attempts and chats.
- `run_id`: one immutable execution attempt.
- `agent_profile_id + profile_revision/hash`: resolves exactly the capability/permission/model bundle used to launch/resume.
- `artifact_id` / `evidence_id`: persistent references, digest, provenance, scope and ACL.
- `context_revision_id`: exact logical identity of one constructed request view, including compiler policy version and source references.
- `event_id + sequence`: idempotent, sortable state/event transitions.

Every mutable state must have **one canonical writer/owner**; every replayable event needs a stable idempotency key. Specify migrations for existing JSONL and WorkStore entries. Unknown fields and version changes must be handled explicitly. Avoid silently defaulting incompatible data.

### 3.1 Work state machine (normative semantics)

`Created -> Queued -> Running -> Submitted -> Verifying -> Accepted`

Alternative terminal/intermediate states: `NeedsApproval`, `Blocked`, `Interrupted`, `Failed`, `Cancelled`, `Rejected`, `NeedsRepair`.

- A Worker-reported success only reaches `Submitted`, **not** `Accepted`.
- `Accepted` requires `RequirePassed` conditions genuinely passed plus any mandatory review/approval.
- `Unverified` is not `Passed` in strict mode.
- Recovery may create a **new run_id** for the same `work_id` or a new attempt ID, but cannot silently conflate attempts. Explicitly document compatibility with existing WorkStore behavior.
- State transitions are CAS/version checked and generate events.
- Retry of externally mutating tools requires idempotency, receipt-based reconciliation, or human review; exactly-once must never be claimed without transactional proof.

### 3.2 Proposed minimal logical protocol

```
WorkRequest {
  work_id, parent_conversation_id, parent_turn_id,
  objective, constraints, acceptance_criteria,
  agent_profile_id, profile_hash, capability_scope,
  resource_budget, deadline, source_refs
}
WorkEvent {
  event_id, sequence, work_id, run_id,
  event_type, time, actor, payload_ref, idempotency_key
}
WorkResult {
  work_id, run_id, execution_status, verification_status,
  artifact_refs, evidence_refs, diagnostic_refs, usage
}
ContextRevision {
  revision_id, conversation_id, work_ids, role,
  policy_version, source_ids_and_hashes, token_budget,
  final_request_digest, privacy_scope, created_at
}
```

These are *contract examples*; implementation should reuse source-proven existing types, supply schema compatibility notes, and avoid storing secrets/full sensitive request bodies by default.

## 4. Context requirements and invariants

### 4.1 Context sources

1. Trusted system/permission instructions.
2. Current explicit user message and locally relevant recent dialogue.
3. Active Work objective, acceptance criteria, task dependency and verified state.
4. Work-linked historical turns and verified artifact/evidence summaries.
5. Scoped memory and search results with provenance.
6. Most recent tool call/result pairs necessary for continuity.

### 4.2 Construction invariant

All LLM entry points (interactive, print, JSON, RPC, SDK, Worker, reviewer) must traverse a **single effective provider-request enforcement point**. It must be impossible for a secondary stream function to bypass capability checks, output budgeting or context policy.

Build final request from canonical base **plus request-only ephemeral material**, not by later projection silently overwriting ephemeral memory. The exact assembled payload must be captured or hashed at the wire-adapter boundary for tests, without secrets in normal logs.

### 4.3 Scope and priority

For active Work A with unrelated Work B in same conversation: include pinned trust constraints, current request, Work A state/evidence and necessary immediate reference; exclude Work B's distinctive history unless explicitly cross-work or required recent deixis. Preserve original B messages in the immutable timeline. When no active Work, maintain existing behavior for backwards compatibility.

Allow multiple explicitly selected Work IDs in a cross-project comparison, with each evidence segment labeled by source and ACL. Implement minimal deterministic selection before implementing LLM-controlled Focus/Context policy.

### 4.4 Context revision observability

At least for test/debug: `revision_id`, ordered message role, source entry IDs, digests, inclusion reason, exclusion reason at high level, token estimate, policy version, profile/agent identity, actual final provider payload digest. Redact secrets, do not archive credentials or raw private documents by default. Bounded retention.

### 4.5 Repository instructions

Load explicit managed instructions first, then user instructions, project instructions from the filesystem root to the working directory, and enabled `--add-dir` sources. Default project trust gates both project and on-demand subdirectory instructions. `--no-context-files` disables instruction discovery and imports across all layers. Configuration controls candidate names, exclusions, import containment and limits, and decoded byte budgets.

A successful `read` may discover instructions along the file's ancestor chain below the working directory. Attach each newly discovered instruction file as a request-only user message retained in session memory until resource reload. Child agents inherit the parent's loaded system-prompt instruction snapshot. Definitions with `omitClaudeMd: true`, including built-in `explore`, `plan`, and `reviewer`, skip that snapshot.

`/init` expands a prompt asking the model to create or suggest improvements to `AGENTS.md`. A loaded template named `init` takes precedence. File writes use the normal tool permissions. In interactive and text print modes, `/context` reports estimated context usage and loaded instruction files. `/context all` adds request segments and instruction diagnostics. The interactive reload resource panel shows root instruction diagnostics under `[Instruction issues]`. See the [project instructions guide](../guide/project-instructions.md).

## 5. Permission and isolation requirements

1. Permission mode is explicit; historical TS parity must be measured before changing default semantics, but the product must not silently expose credential directories or host environment to model tools.
2. `read`, `ls`, `grep`, `find`, `bash`, `apply_patch`, MCP, extension child processes and worker delegation pass authoritative policy checks appropriate to their capabilities and target paths. MCP's read-only hint never overrides denied access.
3. Spawned worker receives no more authority than parent grant: `worker.capabilities ⊆ delegated_scope ⊆ user_grant`.
4. Workers have per-work workspace root and process boundary where necessary. Profile declaration cannot escalate permissions.
5. Approval decision (including issuer, scope, work/run, lifetime, rationale) is auditable; never treat LLM output as an approval token.
6. Untrusted context files/tool outputs have provenance and are not interpreted as higher-priority system instructions.
7. Automatic remote deployment, publishing, credential sharing, destructive cleanup or network expansion is out of scope without explicit user approval.

## 6. Durability and concurrency invariants

- A single session has one writer across processes. The writer lease is acquired **before any recovery mutation** and held through durable completion/disposal; non-owner read-only inspect remains possible.
- A crash during rewrite leaves old complete file or new complete file, not truncation. Use appropriate temp-file, fsync, rename and directory sync protocol, verified by failure injection.
- `parentId` relationships and tool-call/tool-result pairing remain valid after recovery.
- Work and Run result events are written idempotently, with monotonic transitions; a duplicate completion event does not produce duplicate user-visible success.
- Background jobs are supervised and bounded; no unbounded task spawning or infinite cancellation wait.
- Recovering unknown external side effects requires reconciliation, not blind re-execution.
- A reviewer cannot mark an unverified result accepted through a report-only path.
- Changes preserve legitimate existing single-Agent workflows.

## 7. MVP product interfaces

Implement equivalent functionality on a minimal supported user-facing surface first, e.g. CLI + SDK, and expose to RPC when feasible:

- Register/list Agent Profiles with parse errors visible.
- Create work and delegate to a named Worker (`task` tool or explicit `/delegate`/CLI command consistent with reference implementation; decide in ADR).
- List/show/select/resume Work (`/work list|show|switch|resume|verify` or equivalent).
- Inspect current Work and active run; receive structured spawn/progress/terminal events.
- Inspect latest Context Revision (safe metadata), not only a hypothetical preview.
- View failed/pending approval/verification reason.

All interfaces should map to one service API. TUI polish is not needed for the first end-to-end gate.

## 8. Acceptance scenarios — MUST be executable

| ID | Test | Observable success criterion |
|---|---|---|
| SEC-01 | Default security | Untrusted prompt cannot read configured private auth/SSH scope or leak provider tokens, including tool env; denied operations have audit events. |
| DUR-01 | Atomic rewrite | Crash/ENOSPC injection leaves parseable prior or new session; no half JSONL. |
| DUR-02 | Two processes, one session | Second writer gets Busy **without any file mutation**; release makes retry possible. |
| SDK-01 | New Agent Profile | Can register/run new profile without changing core Agent Loop; profile hash stable and checked on resume. |
| ORCH-01 | Real delegation | Real CLI/RPC/SDK creates durable Work; worker runs via real runtime; parent can fetch final output with evidence. |
| CTX-01 | Memory at provider boundary | Ephemeral memory occurs in actual captured provider payload, is absent from canonical persisted user transcript, and is not duplicated. |
| CTX-02 | A→B→A | A-specific fact is available on return to A; B-only secret not included in A request; full timeline remains unchanged. |
| WORK-01 | Background 3 workers | Distinct identities, bounded concurrency, accurate terminal result, parent notification after restart. |
| VER-01 | Rejected / failed / unknown | Tests failed, review blocked, and unverified cannot produce Accepted in strict mode. |
| REC-01 | Kill and resume | Controlled SIGKILL yields accurate Work state, no duplicate external action, valid tool pair, correct profile revision. |
| COMP-01 | Backwards compatibility | Existing coding session, read/write/bash, model use, auth, compaction and session reopening unchanged except documented safety differences. |

Every scenario must contain the executable command, fixture, assertions, stdout/stderr/exit code, and artifact/trace pointer. Mock tests are necessary but do not satisfy product E2E alone.

## 9. Release gates

- G0: integrity and security gates DUR-01, DUR-02, SEC-01.
- G1: SDK-01, ORCH-01 with product entry and real work state.
- G2: CTX-01, CTX-02 with **provider payload capture**.
- G3: WORK-01, VER-01, REC-01.
- G4: COMP-01 plus full targeted regression and reproducibility evidence.

A gate is `PASS` only when all mandatory tests pass **from the intended product path**. No test means `UNVERIFIED`, not pass. Block next dependent implementation where gate failed; independent readonly research may continue.

## 10. Resource-aware execution constraints

Host budget: 16 vCPU, 32 GiB RAM, finite disk, large remote-token allocation. Cloud inference does not consume local CPU like Cargo does, but Claude Code processes and tool access do. Start with 6–10 readonly reasoning/review agents, 2–3 isolated code-writing agents, one build/test coordinator. Adapt to `free -h`, `df -h`, `iostat`/`vmstat` availability and real measurements; never overwhelm disk. Single heavy Cargo writer; default `CARGO_BUILD_JOBS=4`, `nextest --test-threads 4` initially; limit full workspace gate cadence. Do not have multiple worktrees rebuild a 56 GiB `target` each. Do not delete any cache or `target` without explicit approval.

Parallel workers must have disjoint file ownership, isolated Git worktrees, pinned base commit, per-worker branch, explicit merge order and integration gate. No shared mutable worktree changes. Readonly agents may share the repo. Subagents' independent opinions are useful; their self-reported test passes are not independent evidence.

## 11. Engineering records

Write versioned, auditable outputs **inside the repository** at a user-approved non-secret path, e.g. `docs/implementation/kiana-v1/` (existing `reports/architecture-audit/` may be ignored). Store `SPEC-DELTA.md`, `ADR/*.md`, `WORK-PLAN.md`, `EVIDENCE-MATRIX.md`, `GATE-STATUS.md`, `RISKS.md`, `RUNBOOK.md`. Capture base SHA and merge SHA. Keep raw secret-bearing logs outside committed docs, only store redacted hashes and reproduction instructions.

## 12. Definition of done

A milestone counts as complete only when: requirement mapped to source and tests; a real product invocation exercises it; expected and observed evidence agree; negative and interruption paths tested; privilege boundary upheld; relevant old tests still pass; integration worktree clean except intentional changes; reviewer did not merely trust the implementing agent; docs and gate status updated. Unsupported claims must say `UNVERIFIED`.

## Appendix A — Full modular boundary map (long-term direction, not all MVP scope)

The conceptual 23 modules remain a **capability map**. A capable implementation need not expose 23 crates. Registry includes six SDK areas, four interaction areas, five work/orchestration areas, six governance/reliability areas and two product integration areas.

| Plane | Concepts | MVP decision |
|---|---|---|
| Agent SDK | Contract/Registry; Runtime; Model Gateway; Tool/Capability; Lifecycle; Context Compiler | Existing runtime reused, real contract registered, final request path unified. |
| Conversation cognition | Timeline; Focus Resolver; Memory Curator; Retrieval | Explicit Focus first, bounded retrieval; semantics-based Focus later. |
| Work orchestration | Work Registry; Orchestrator; Scheduler; Events; Artifact/Evidence | Actual delegated Work vertical slice, bounded queue, one Work authority. |
| Reliability/governance | Persistence; Sandbox; Security/Approval; Verification; Telemetry; Evals | Session integrity, default privacy, mandatory evidence and reproducible E2E. |
| Product | Connectors; App/UX | CLI/RPC as initial product, additional UI/remote connectors after gates. |

## Appendix B — Agent profile composition examples

Roles are profiles built atop the same SDK; they are not unique base-class variants.

| Profile | Context source | Capability shape | Runtime behavior | Verification |
|---|---|---|---|---|
| Conversation | current focus, recent user turns, work projection, scoped memory | query/status/delegate/approval request, minimal shell | low-latency, demand-driven | cited work status, no fabricated completion |
| Coding | repository tree, work objective, test/commit evidence | sandbox shell, file edit, git as granted | long-running, resumable | build/test/diff assertions |
| Research | question, bibliography, trusted source references | search, document reader, write draft in work dir | parallelizable | citations/source validity |
| Reviewer | acceptance specs, diff, independent test outputs | read-only source/tests and constrained evaluation | isolated context, no blind self-approval | findings + machine-backed gate |
| Context Manager | candidate Work IDs, retrieval summaries, available budget | read-only retrieval and proposed view edits | on demand when deterministic policy insufficient | ContextRevision and A/B quality eval |
| Memory Curator | completed events and verified evidence | scoped memory update, no host mutation | periodic/triggered | provenance, conflict and expiration review |

A profile definition may declare model, prompt, tool allow/deny, trusted context providers, maxTurns, budget, timeout, policy scope and isolation strategy. Validate unknown/inert fields; never silently treat a profile declaration as an authority grant. Explicitly pin profile version for resumes.

## Appendix C — Agent SDK boundaries: interface requirements

Do not introduce these exact names blindly. They are semantic ports to map onto existing Rust types:

```
AgentRuntime.run(profile_revision, work_context, tool_scope, cancellation)
    -> stream<AgentEvent> + final AgentOutcome
ContextProvider.retrieve(context_request) -> scoped candidate evidence
ContextPolicy.select(work_focus, candidates, budget) -> selection decisions
ContextCompiler.compile(selection, canonical_timeline, ephemeral_inputs)
    -> validated final provider input + ContextRevision
WorkRepository.transition(work_id, expected_version, event)
    -> accepted new version or typed conflict
ExecutionSupervisor.start(work_request) -> run_id
VerificationGate.evaluate(work_id, evidence_refs, acceptance_criteria)
    -> Passed | Failed | Unverified
```

Boundary rules: Control-plane records cannot depend on Pi internal transcript structure; context cannot write authoritative Work transitions; UI events cannot directly mark Work success; remote/child tool calls cannot bypass host policy; each producer/consumer pair must have schema or typed contract tests.

## Appendix D — Operational observability and failure budgets

Minimum visible per run: Work/Run/Session ID, profile hash, state change chronology, tool receipt refs, model call outcome, verification status, requested/used token estimate, task queue wait, cancellation/retry reason and evidence retention. For failures, distinguish `provider_error`, `tool_error`, `policy_blocked`, `approval_required`, `recovery_ambiguous`, `state_conflict`, `verification_failed`, `budget_exhausted` and `user_cancelled`. Do not turn unknown failures into apparent success.

Collect baseline performance before inventing targets. Recommended experiments measure token/cost per successful work, success with A→B→A switches, latency from user message to first useful response, bounded memory/disk under 2/3/4 Workers, and correctness after crash injection. Report observed numbers with hardware, model, version and confidence bounds where possible.

## Appendix E — Post-MVP roadmap

**V1**: Hardened existing agent core; product-level Work delegation; explicit focus switching; evidence-backed acceptance and restart recovery.

**V1.5**: Natural-language focus resolution with abstain/clarification; multi-work context comparisons; progressive retrieval; verified per-agent scoped memories; SDK integration examples.

**V2**: Policy-driven model/agent selection, job fairness, remote workers, user notifications, stable connector ecosystem and improved GUI/desktop app.

**V3 research**: learned context selection and proactive prefetch, optimizer trained on actual Work trajectories, reusable procedural skill extraction with evaluation and rollback. These should be justified by randomized/controlled measurements rather than feature parity alone.

## Appendix F — Mandatory architecture decisions (ADRs)

Before implementation record decisions for:
1. Single Work owner vs current WorkStore/durable Harness: exact state authority and migration path.
2. Session writer lease granularity and platform compatibility.
3. Canonical context construction location for CLI/RPC/SDK/subagent; what is request-only.
4. Default permission/trust policy vs existing TypeScript parity.
5. Work and Agent Profile revision identity and resume semantics.
6. Task tool vs explicit CLI delegation; compatibility and threat model.
7. Background Worker life beyond user Session; process supervision vs task queue.
8. Verification policy mapping `Unverified` to terminal/blocked states.
9. Local Cargo/test centralization and artifact retention quotas.
10. Audit evidence storage, redaction and retention policy.
