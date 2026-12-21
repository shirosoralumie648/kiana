---
name: pmp-task-shape
description: 判断任务的依赖与耦合，再选择单人、串行或并行的执行方式。
---

# Choose a task shape

Classify dependencies and shared writes before choosing one owner, sequence or parallel work.

A simple fact or small independent task usually needs one executor; use 3–10 calls only as a planning reference, not a mandate. Independent comparisons can use 2–4 bounded peers. Strong coupling, overlapping writes or sequential prerequisites belong to one owner or explicitly ordered stages. Scale complex work only within the host's authority, budget and concurrency limits; more agents are not a goal. Respect the host's routing decision. If a recommendation differs, explain the evidence and reason in the proposal for the owner to decide. Each handoff states the outcome, deliverable, acceptance checks, boundaries and relevant sources; a proposal does not authorize a dispatch.
