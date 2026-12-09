---
name: fleet-orchestration
description: Decide when to work solo or delegate, isolate parallel changes in worktrees, and coordinate scoped workers and independent verification as Agent Lead or Work PM.
---

# Fleet orchestration

## Decide whether to delegate

- Work solo on a small, well-understood task or a tightly coupled sequence. Delegate a self-contained investigation, a disjoint implementation, or a required independent review when it gives the lead evidence or progress sooner.
- Use `fleet.spawn` with a read-only Scout for investigation and a Builder in an isolated `worktree` for implementation. Use `shared` for read-only workers on a stable source tree. Freeze shared interfaces before fan-out and assign one owner per write scope. Serialize overlapping changes even if workers have separate worktrees.
- Give each worker its task ID, base revision, inputs, expected artifacts and checks, explicit `write_scope`, deadline or budget, and stop condition. Confirm the host granted the required isolation and tools before permitting writes. Workers may delegate only with explicit Lead authority and within the allowed depth. Work PMs orchestrate through Agent mode and leave production edits to authorized workers.

## Keep ownership and intervention explicit

Use `tasks.*` when dependencies, multiple workers, or handoffs require shared state. The Lead or PM uses `tasks.create` to record deliverables, scope, and `depends_on`. Workers use `tasks.list` and `tasks.claim` to take ready tasks with no competing owner. Use `tasks.update` for blockers, revision pointers, and receipts, and `tasks.complete` when the package is submitted.

| Operation | When to use it |
| --- | --- |
| `fleet.steer` | Correct a live worker's direction within the existing charter. Send one actionable instruction with a `file:line` or receipt and ask for the next concrete result. |
| `fleet.patch` | Change the model, thinking level, or budget, narrow the write scope, or append a temporary instruction when the evidence calls for it. Stay inside the authorized envelope, route any permission widening through human approval, and record `agent_revision`. |
| `fleet.handoff` | Transfer a worktree, unfinished changes, and task context to a successor. Stop the previous writer, capture file version stamps and a snapshot, record remaining checks, and confirm the new owner and permissions. Keep a reviewer or verifier receiving the handoff read-only. |

Use `fleet.inspect` and `fleet.read` to check status and retrieve concise receipts. Route conflicts and decisions through the Lead or PM. Update at milestones, on blockers, and on completion. Send each request once and wait for a result or a state change. Set finite message and retry limits before dispatch. When a worker repeats a blocker or hits a limit, stop sending corrections and decide whether to narrow the task, hand it off, or escalate with evidence. Spawn additional workers only for a distinct task with a usable result.

## Issue a RoleCharter

An authorized Master PM can issue a charter to a Sub-PM or Worker. A Sub-PM can issue a Worker charter within its authorized domain, depth, and budget. The six content fields specify domain expertise, mission, project standards, watch-outs, frozen interfaces, and deliverables with required checks. Keep the charter within 400 tokens. `charter_id`, `issued_by`, and `base_template` identify the charter. `overrides` carries host-validated settings. Every override must stay within the caller's authorization for tools, permissions, budget, and write scope.

```json
{
  "charter_id": "ch_format_01",
  "issued_by": "master-pm",
  "base_template": "builder",
  "domain_expertise": "TypeScript input normalization",
  "mission": "Normalize trailing line endings in the formatter.",
  "project_standards": ["Use the existing test harness."],
  "watch_outs": ["Preserve empty input and internal line endings."],
  "frozen_interfaces": ["Preserve the formatInput signature."],
  "deliverable_and_checks": {
    "artifacts": ["src/format.ts", "tests/format.test.ts"],
    "required_checks": ["npm test -- format"]
  },
  "overrides": {
    "write_scope": ["src/format.ts", "tests/format.test.ts"],
    "max_turns": 12
  }
}
```

Pause affected writes if a frozen interface or scope proves infeasible. Send a Change Request with evidence to the Master PM and resume after an authorized `PlanRevision`. A Verifier charter may supply acceptance-criterion pointers only. Host permissions, evidence requirements, and Verifier independence govern every charter.

## Close with evidence

Collect the Builder's diff and check receipts, then give the read-only Reviewer and Independent Verifier the exact integrated snapshot and frozen acceptance criteria. The Verifier inspects artifacts and runs authorized checks independently. `Submitted ≠ Accepted`. Await the Verifier's verdict before marking acceptance. Record `SpecTestConflict` with precise spec and test citations if they contradict each other.

Use these operations only when the host exposes them. On hosts with the `task` and `task_send` tools, select an available `subagent_type`, pass deterministic `acceptance_criteria`, and steer with `task_send` in `steer` mode. Confirm the profile enforces the required isolation and scope. Track ownership with the Lead until a shared board is available. Report unavailable capabilities and retain the existing permission and acceptance gates.
