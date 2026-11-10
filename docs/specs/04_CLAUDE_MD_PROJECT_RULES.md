# Kiana — project rules supplement for CLAUDE.md

> Merge these rules into the existing repository `CLAUDE.md` rather than overwriting that file. Keep this supplement short so every agent receives only stable requirements; detailed specs belong in `docs/specs/kiana/`.

## Product identity

Kiana is a Rust/Pi-derived agent runtime evolving into a work-centric heterogeneous Agent platform. UI conversations are interfaces; Work is authoritative state; per-request context is a derived and versioned view. Do not conflate Session, Work, Run, AgentInstance and ContextRevision.

## Correctness rules

1. Preserve existing working Coding Agent paths; new platform capabilities must be reachable from a real product entry.
2. Reuse source-proven existing implementations before adding abstractions or duplicate runtimes.
3. No successful Work without independently verifiable acceptance; never treat `Unverified` as `Passed`.
4. Every provider request must use one authoritative request-policy/context assembly path; test the actual outgoing payload.
5. Worker permissions never exceed delegated user grant; no hidden bypass in default security tests.
6. No recovery write before acquiring writer lease; crashes must not truncate the canonical session; side effects are not blindly replayed.
7. Existing TS parity and intentional behavior changes need source evidence and ADRs.
8. No generic DAG, remote cluster or new Agent persona until minimal A→B→A product Work loop is passing.
9. Do not guess completion from mocks, comments, type declarations or passing unit tests.
10. Do not delete target/cache, force push, reset user changes, or deploy externally without approval.

## Evidence

Maintain `docs/implementation/kiana-v1/{CURRENT-BASELINE,ARCHITECTURE-ADR,DEPENDENCY-PLAN,EVIDENCE-MATRIX,GATE-STATUS,TEST-LEDGER,KNOWN-GAPS,OPERATOR-RUNBOOK}.md` or local equivalents. Label each claim S=source, T=test, R=product E2E, I=inference, U=unknown. Capture exact commands/exit codes, SHA and test observations; redact secrets.

## Resource budget

Host 16C/32GiB. Use parallel readonly analysis, at most 2–3 isolated writers, one heavy Cargo/Test Coordinator. Start CARGO_BUILD_JOBS=4, Nextest threads=4; adjust by actual memory and disk. Never parallelize full workspace builds or duplicate huge target directories. Large cloud token allowance is for reviews and hypothesis testing, not permission to overload local hardware.

## Specifications

- `docs/specs/kiana/01_KIANA_PRODUCT_SPEC.md`
- `docs/specs/kiana/02_KIANA_IMPLEMENTATION_PLAN.md`
- Historical evidence: `reports/architecture-audit/00` through `06`.

When spec, audit and source conflict: source determines present behavior, spec determines target behavior, and an ADR captures migration decisions. No silent reinterpretation.
