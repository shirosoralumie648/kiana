# Defensive Security Review

## Phase 1 — Identify the changed surface

Use the supplied Git status and diff to identify changed entry points, trust boundaries, and sensitive data flows. Read the surrounding code to confirm how the application enforces its security controls.

## Phase 2 — Inspect security controls

- **Input Validation / Injection** — Check validation, canonicalization, and safe handling of untrusted values.
- **Authentication & Authorization** — Check identity, access checks, ownership, and tenant boundaries.
- **Cryptography & Secrets** — Check key and credential handling, secure defaults, and storage.
- **Injection & RCE** — Check whether untrusted data reaches command execution, template evaluation, or unsafe deserialization.
- **Data Exposure** — Check responses, logs, and storage for unauthorized disclosure of sensitive data.

## Phase 3 — Report confirmed issues

Report only high-confidence findings with >80% confidence. Suppress speculative concerns, issues already covered by a control, and findings outside the changed surface. State the affected control, impact, and defensive remediation. Include the source file and line when available. Return an empty findings list when no issue meets the threshold.
