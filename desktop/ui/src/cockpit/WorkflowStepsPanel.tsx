import { createEffect, createMemo, createResource, createSignal, For, on, Show } from "solid-js";
import type { WorkflowAction, WorkflowDefinition, WorkflowDocument, WorkflowNode, WorkflowRun } from "../api/fleet.ts";
import type { KianaDaemonClient } from "../api/kianaClient.ts";
import { DaemonError, record } from "../api/kianaWire.ts";
import { Button } from "../kit/index.ts";
import { ActionFailure, IdPicker, usdFormat } from "./fleet/controls.tsx";
import { WorkflowPatches } from "./fleet/WorkflowPatches.tsx";
import { WorkflowSource } from "./fleet/WorkflowSource.tsx";
import { Panel, translator } from "./shared.tsx";
import type { CockpitProps } from "./shared.tsx";
import "./fleet/fleet.css";

interface WorkflowStepsPanelProps extends CockpitProps {
  spaceId: string;
  client: Pick<KianaDaemonClient, "listWorkflows" | "workflow" | "saveWorkflow" | "controlWorkflow">;
  runs?: ReadonlyMap<string, WorkflowRun>;
  selected?: string;
  onSelect: (id: string) => void;
}

export function WorkflowStepsPanel(props: WorkflowStepsPanelProps) {
  const t = () => translator(props.locale);
  const ready = () => (props.availability ?? "ready") === "ready";
  const [ids, { mutate }] = createResource(ready, async () => {
    try { return await props.client.listWorkflows(props.spaceId); }
    catch (error) { return { ids: [], error }; }
  });
  const choices = createMemo(() => [...new Set([...(ids()?.ids ?? []), ...props.runs?.keys() ?? [],
    ...(props.selected ? [props.selected] : [])])]);
  createEffect(() => {
    if (ready() && !props.selected && choices().length) props.onSelect(choices()[0]);
  });

  return <Panel id="workflow" title={t()("cockpit.workflow.title")} icon="plan" locale={props.locale}
    availability={props.availability} hasData>
    <Show when={ready()}>
      <ActionFailure error={ids.latest && "error" in ids.latest && ids.latest.error} locale={props.locale} />
      <IdPicker ids={choices()} selected={props.selected} onSelect={props.onSelect} label={t()("cockpit.workflow.select")} locale={props.locale} allowNew />
    </Show>
    <Show when={props.selected} keyed fallback={<Show when={ready()}><p class="cockpit-empty">{t()("cockpit.workflow.empty")}</p></Show>}>
      {id => <WorkflowView id={id} spaceId={props.spaceId} client={props.client} liveRun={props.runs?.get(id)} ready={ready()} locale={props.locale}
        onSaved={() => mutate(previous => ({ ids: [...new Set([...(previous?.ids ?? []), id])] }))} />}
    </Show>
  </Panel>;
}

const statuses = ["pending", "ready", "running", "paused", "passed", "failed", "awaiting_human", "finished"] as const;
const nodeTypes = ["agent", "fleet", "command", "router", "human_gate", "loop"] as const;
const enumMember = <T extends string>(allowed: readonly T[], value: string): value is T => (allowed as readonly string[]).includes(value);

function initialDefinition(id: string): WorkflowDocument {
  const definition: WorkflowDefinition = { id, schema_version: 1, entry: "review", nodes: [{ id: "review", type: "human_gate", end: "passed" }] };
  return { id, definition, yaml: JSON.stringify(definition, null, 2) + "\n", run: null, run_definition: null };
}

function destinations(node: WorkflowNode) {
  const values = [node.next];
  if (node.type === "router") {
    const cases = Array.isArray(node.cases) ? node.cases : [];
    for (const branch of [...cases, node.default]) {
      const next = record(branch)?.next;
      if (typeof next === "string") values.push(next);
    }
  }
  return [...new Set(values.filter((next): next is string => Boolean(next)))];
}

function WorkflowView(props: {
  id: string;
  spaceId: string;
  client: WorkflowStepsPanelProps["client"];
  liveRun?: WorkflowRun;
  ready: boolean;
  locale?: CockpitProps["locale"];
  onSaved: () => void;
}) {
  const t = () => translator(props.locale);
  const [result, { mutate, refetch }] = createResource(() => props.ready, async () => {
    const previousProjection = props.liveRun;
    try { return { document: await props.client.workflow(props.spaceId, props.id), previousProjection }; }
    catch (error) { return { error }; }
  });
  const [pending, setPending] = createSignal(false);
  const disabled = () => pending() || !props.ready;
  const [error, setError] = createSignal<unknown>();
  const [inputsText, setInputsText] = createSignal("{}");
  const inputs = createMemo(() => {
    try { return record(JSON.parse(inputsText())); }
    catch { return undefined; }
  });
  const initial = initialDefinition(props.id);
  const missing = () => result.latest?.error instanceof DaemonError && result.latest.error.status === 404;
  const document = () => result.latest?.document ?? (missing() ? initial : undefined);
  const run = () => result.latest?.previousProjection === props.liveRun && result.latest?.document?.run
    || props.liveRun || document()?.run;
  const status = (value: string) => enumMember(statuses, value) ? t()(`cockpit.workflow.status.${value}`) : value;
  const usd = createMemo(() => usdFormat(props.locale));
  const nodeStates = createMemo(() => new Map(run()?.nodes.map(node => [node.id, node.status])));
  const nodeStatus = (id: string) => nodeStates().get(id) ?? "pending";
  const nodes = () => (document()?.run_definition ?? document()?.definition)?.nodes ?? [];
  const active = () => run()?.status === "running";
  const availableEdits = () => nodes().filter(node => ["agent", "fleet"].includes(node.type)
    && ["pending", "failed"].includes(nodeStatus(node.id)));

  createEffect(on([() => props.liveRun?.run_id, () => props.liveRun?.graph_revision], () => void refetch(), { defer: true }));

  async function control(action: WorkflowAction): Promise<boolean> {
    if (disabled()) return false;
    setPending(true);
    setError(undefined);
    try {
      await props.client.controlWorkflow(props.spaceId, props.id, action);
      await refetch();
      return true;
    } catch (failure) {
      setError(failure);
      return false;
    } finally {
      setPending(false);
    }
  }

  async function save(source: { yaml: string } | { definition: WorkflowDefinition }) {
    const previousProjection = props.liveRun;
    setPending(true);
    try {
      const document = await props.client.saveWorkflow(props.spaceId, props.id, source);
      mutate({ document, previousProjection });
      props.onSaved();
      return document;
    } finally {
      setPending(false);
    }
  }

  return <>
    <ActionFailure error={error() ?? (!missing() && result.latest?.error)} locale={props.locale} />
    <Show when={document()} fallback={<Show when={result.loading}><p role="status">{t()("cockpit.availability.loading")}</p></Show>}>
      {source => <>
        <Show when={run()}>{current => <div class="cockpit-card-line">
          <strong>{status(current().status)}</strong>
          <span class="cockpit-marker">{t()("cockpit.workflow.revision", { revision: current().graph_revision })}</span>
          <Show when={current().pause_requested && current().status !== "paused"}>
            <span class="cockpit-marker" data-tone="warning">{t()("cockpit.workflow.pause_requested")}</span>
          </Show>
          <Show when={current().message}>{message => <p class="cockpit-state" data-state="error" role="alert">{message()}</p>}</Show>
        </div>}</Show>
        <Show when={run()?.budget}>{budget => <div class="cockpit-card-line" data-work-budget title={run()?.work_uid ?? undefined}>
          <strong>{t()("cockpit.workflow.work_budget")}</strong>
          <span class="cockpit-secondary">{t()("cockpit.workflow.work_budget_amounts", {
            spent: usd().format(budget().spent_usd), limit: usd().format(budget().limit_usd), reserved: usd().format(budget().reserved_usd),
          })}</span>
          <Show when={budget().warning}>
            <span class="cockpit-marker" data-tone="warning" role="status">{t()("cockpit.workflow.work_budget_warning")}</span>
          </Show>
        </div>}</Show>
        <ol class="fleet-node-list" aria-label={t()("cockpit.workflow.title")}>
          <For each={nodes().map(node => node.id)}>{id => {
            const node = () => nodes().find(item => item.id === id)!;
            const type = () => node().type;
            const next = () => destinations(node());
            const replayable = () => !active() && (["passed", "failed", "awaiting_human"].includes(nodeStatus(id)) || run()?.node_id === id);
            return <li data-node-id={id} data-node-state={nodeStatus(id)}>
              <div class="cockpit-card-line">
                <strong>{id}</strong>
                <span class="cockpit-secondary">{enumMember(nodeTypes, type()) ? t()(`cockpit.workflow.type.${type() as typeof nodeTypes[number]}`) : type()}</span>
                <span class="cockpit-marker" data-tone={nodeStatus(id) === "failed" ? "error" : undefined}>{status(nodeStatus(id))}</span>
              </div>
              <Show when={next().length}><span class="cockpit-secondary">→ {next().join(", ")}</span></Show>
              <Show when={replayable()}><div class="cockpit-button-row"><Button size="sm" variant="ghost" disabled={disabled()}
                onClick={() => void control({ action: "replay_node", node_id: id })}>{t()("cockpit.workflow.replay")}</Button></div></Show>
            </li>;
          }}</For>
        </ol>
        <Show when={!missing()}>
          <div class="cockpit-button-row">
            <Show when={!run() || run()?.status === "finished" || run()?.status === "failed"}>
              <Button size="sm" variant="secondary" disabled={disabled() || !inputs()}
                onClick={() => void control({ action: "run", command: "start", inputs: inputs() ?? {} })}>{t()("cockpit.workflow.start")}</Button>
            </Show>
            <Show when={!run()?.pause_requested && (active() || run()?.status === "ready" || run()?.status === "awaiting_human")}>
              <Button size="sm" variant="secondary" disabled={disabled()}
                onClick={() => void control({ action: "run", command: "pause" })}>{t()("cockpit.workflow.pause")}</Button>
            </Show>
            <Show when={run()?.pause_requested || run()?.status === "paused"}>
              <Button size="sm" variant="secondary" disabled={disabled()}
                onClick={() => void control({ action: "run", command: "resume" })}>{t()("cockpit.fleet.action.resume")}</Button>
            </Show>
            <Show when={run()?.status === "awaiting_human"}>
              <Button size="sm" variant="secondary" disabled={disabled()}
                onClick={() => void control({ action: "run", command: "approve_gate" })}>{t()("cockpit.workflow.approve")}</Button>
            </Show>
          </div>
          <Show when={!run() || run()?.status === "finished" || run()?.status === "failed"}>
            <details class="cockpit-details fleet-fields"><summary>{t()("cockpit.workflow.inputs")}</summary>
              <label><span class="cockpit-sr">{t()("cockpit.workflow.inputs")}</span><textarea data-source rows={3} value={inputsText()}
                onInput={event => setInputsText(event.currentTarget.value)} /></label>
              <Show when={!inputs()}><p role="alert" class="cockpit-state" data-state="error">{t()("cockpit.fleet.json_object")}</p></Show>
            </details>
          </Show>
        </Show>
        <WorkflowSource document={source()} pending={disabled()} locale={props.locale} onSave={save} />
        <Show when={run()}>
          <WorkflowPatches nodes={nodes()} editable={availableEdits()} disabled={disabled()} locale={props.locale} onAction={control} />
        </Show>
      </>}
    </Show>
  </>;
}
