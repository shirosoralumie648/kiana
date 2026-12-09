import { expect, it } from "vitest";
import type { RoleCharter } from "../../src/api/fleet.ts";
import { estimateCharterTokens } from "../../src/cockpit/fleet/charterTokens.ts";
import { createLiveFleet } from "../../src/cockpit/fleet/liveFleet.ts";

const charter: RoleCharter = {
  charter_id: "charter-1", issued_by: "master-pm", base_template: "scout", domain_expertise: "Rust",
  mission: "Find tests", project_standards: [], watch_outs: [], frozen_interfaces: [],
  deliverable_and_checks: { artifacts: [], required_checks: [] }, overrides: {},
};

it("projects enveloped latest-page events and subsequent flat socket events", () => {
  const projection = createLiveFleet();
  projection.onEvent({ type: "fleet.tree_updated", seq: 9, data: { tree: [] } });
  projection.onEvent({ type: "charter.issued", seq: 10, data: { charter_id: "charter-1", charter, estimated_tokens: 116, token_limit: 400 } });
  expect(projection.tree()).toEqual([]);
  expect(projection.charters().get("charter-1")).toEqual({ charter, estimated_tokens: 116, token_limit: 400 });

  const run = { run_id: "run-a", graph_revision: 2, status: "paused", nodes: [{ id: "review", status: "passed" }] };
  projection.onEvent({ type: "workflow.node_updated", seq: 11, workflow_id: "review", run });
  expect(projection.runs().get("review")).toEqual(run);
  projection.reset();
  expect(projection.tree()).toBeUndefined();
  expect(projection.charters().size).toBe(0);
  expect(projection.runs().size).toBe(0);
});

it("isolates Fleet, workflow, and charter projections across Spaces with the same IDs", () => {
  const projection = createLiveFleet();
  projection.onEvent({ type: "fleet.tree_updated", seq: 1, data: { tree: [] } });
  expect(projection.tree("startup", true)).toEqual([]);
  expect(projection.tree("secondary")).toBeUndefined();

  for (const space of ["startup", "secondary"]) {
    projection.onEvent({ type: "fleet.tree_updated", seq: 1, data: { space_id: space, tree: [{ agent_id: space }] } });
    projection.onEvent({ type: "charter.issued", seq: 2, space_id: space, charter_id: charter.charter_id,
      charter: { ...charter, mission: space }, estimated_tokens: 116, token_limit: 400 });
    projection.onEvent({ type: "workflow.node_updated", seq: 3, space_id: space, workflow_id: "review", run: { run_id: space } });
  }
  for (const space of ["startup", "secondary"]) {
    expect(projection.tree(space)?.[0].agent_id).toBe(space);
    expect(projection.charters(space).get(charter.charter_id)?.charter.mission).toBe(space);
    expect(projection.runs(space).get("review")?.run_id).toBe(space);
  }
});

it("counts the serialized charter and includes weighted Unicode text in the estimate", () => {
  const ascii = estimateCharterTokens(charter);
  expect(ascii).toBeGreaterThan(90);
  expect(estimateCharterTokens({ ...charter, mission: "界".repeat(200) })).toBeGreaterThan(400);
  expect(estimateCharterTokens({ ...charter, mission: charter.mission + "😀".repeat(10) })).toBe(ascii + 20);
});
