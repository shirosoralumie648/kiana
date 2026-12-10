import { createResource, createSignal, For, Show } from "solid-js";
import type { FleetAction, FleetAgent } from "../api/fleet.ts";
import type { KianaDaemonClient } from "../api/kianaClient.ts";
import { record } from "../api/kianaWire.ts";
import { Button } from "../kit/index.ts";
import { ActionFailure, usdFormat } from "./fleet/controls.tsx";
import { count, Panel, translator } from "./shared.tsx";
import type { CockpitProps } from "./shared.tsx";
import "./fleet/fleet.css";

type RowAction = "send" | "patch" | "handoff";
const editable = new Set(["running", "paused"]);
const stoppable = new Set(["running", "pausing", "paused"]);
const handoffEligible = new Set(["running", "pausing", "paused", "completed", "failed"]);
const efforts = ["off", "minimal", "low", "medium", "high", "xhigh", "max", "ultra"] as const;

interface FleetTreePanelProps extends CockpitProps {
  spaceId: string;
  client: Pick<KianaDaemonClient, "fleetTree" | "controlFleet">;
  tree?: readonly FleetAgent[];
  onOpenCharter?: (id: string) => void;
}

export function FleetTreePanel(props: FleetTreePanelProps) {
  const t = () => translator(props.locale);
  const ready = () => (props.availability ?? "ready") === "ready";
  const [snapshot, { refetch }] = createResource(ready, async () => {
    const previousProjection = props.tree;
    try { return { tree: (await props.client.fleetTree(props.spaceId)).tree, previousProjection }; }
    catch (error) { return { error }; }
  });
  const agents = () => {
    const current = snapshot.latest;
    if (current?.tree && current.previousProjection === props.tree) return current.tree;
    return props.tree ?? current?.tree ?? [];
  };
  return <Panel id="fleet" title={t()("cockpit.fleet.title")} icon="branch" locale={props.locale}
    availability={snapshot.loading && !props.tree && !snapshot.latest ? "loading" : props.availability} hasData>
    <ActionFailure error={ready() && !props.tree && snapshot.latest?.error} locale={props.locale} />
    <Show when={agents().length} fallback={<p class="cockpit-empty">{t()("cockpit.fleet.empty")}</p>}>
      <ul class="fleet-tree" aria-label={t()("cockpit.fleet.title")}>
        <FleetLevel agents={agents()} panel={props} refresh={refetch} />
      </ul>
    </Show>
  </Panel>;
}

function FleetLevel(props: { agents: readonly FleetAgent[]; panel: FleetTreePanelProps; refresh: () => unknown }) {
  // Key rows by agent ID so telemetry updates preserve focus and an open action form.
  return <For each={props.agents.map(agent => agent.agent_id)}>{id => {
    const agent = () => props.agents.find(item => item.agent_id === id)!;
    return <li data-agent-id={id}>
      <FleetRow agent={agent()} panel={props.panel} refresh={props.refresh} />
      <Show when={agent().children.length}>
        <ul><FleetLevel agents={agent().children} panel={props.panel} refresh={props.refresh} /></ul>
      </Show>
    </li>;
  }}</For>;
}

function FleetRow(props: { agent: FleetAgent; panel: FleetTreePanelProps; refresh: () => unknown }) {
  const t = () => translator(props.panel.locale);
  const [editor, setEditor] = createSignal<RowAction>();
  const [primary, setPrimary] = createSignal("");
  const [detail, setDetail] = createSignal("");
  const [handoffCharter, setHandoffCharter] = createSignal("");
  const [handoffBudget, setHandoffBudget] = createSignal("");
  const [pending, setPending] = createSignal(false);
  const [patchApproval, setPatchApproval] = createSignal<string>();
  const [error, setError] = createSignal<unknown>();
  const status = () => props.agent.status;
  const active = () => (props.panel.availability ?? "ready") === "ready" && !pending();
  const editing = () => active() && !patchApproval();
  const cost = () => usdFormat(props.panel.locale).format(props.agent.cost_usd);
  const duration = () => new Intl.NumberFormat(props.panel.locale, {
    style: "unit", unit: "second", maximumFractionDigits: 1,
  }).format(props.agent.elapsed_ms / 1000);

  function toggle(action: RowAction) {
    setError(undefined);
    setEditor(editor() === action ? undefined : action);
    setPrimary(action === "patch" ? props.agent.model : "");
    setDetail("");
    setHandoffCharter("");
    setHandoffBudget("");
  }

  async function execute(action: FleetAction) {
    if (!active()) return;
    setPending(true);
    setError(undefined);
    try {
      if (action.action === "patch") {
        const response = await props.panel.client.controlFleet(props.panel.spaceId, action);
        const approvalId = record(response)?.approval_id;
        setPatchApproval(typeof approvalId === "string" && approvalId ? approvalId : undefined);
      } else {
        await props.panel.client.controlFleet(props.panel.spaceId, action);
      }
      if (!patchApproval()) setEditor(undefined);
      void props.refresh();
    } catch (failure) {
      setError(failure);
    } finally {
      setPending(false);
    }
  }

  const allowForm = (action: RowAction) => action === "handoff"
    ? Boolean(props.agent.worktree) && handoffEligible.has(status()) : editable.has(status());
  function submit(action: RowAction) {
    const value = primary().trim();
    const agent_id = props.agent.agent_id;
    if (!editing() || !value || !allowForm(action)) return;
    switch (action) {
      case "send": return execute({ action, agent_id, kind: "steer", text: value });
      case "patch": return execute({ action, agent_id, patch: { model: value, thinking: detail() || undefined } });
      case "handoff": {
        const task = detail().trim();
        const budget = handoffBudget() === "" ? undefined : Number(handoffBudget());
        if (!task || budget !== undefined && (!Number.isFinite(budget) || budget <= 0)) return;
        return execute({ action, agent_id, request: { role: value, task, charter_id: handoffCharter().trim() || undefined,
          overrides: budget === undefined ? undefined : { max_budget_usd: budget } } });
      }
    }
  }

  return <>
    <div class="fleet-row">
      <strong title={props.agent.agent_id}>{props.agent.role}</strong>
      <span class="cockpit-marker">{t()(`cockpit.fleet.status.${status()}`)}</span>
      <code>{props.agent.model}</code>
      <code title={t()("cockpit.fleet.effort")}>{props.agent.requested_thinking ?? "—"} → {props.agent.effective_thinking}</code>
      <Show when={props.agent.current_tool}>{tool => <code title={t()("cockpit.fleet.current_tool")}>{tool()}</code>}</Show>
      <Show when={props.agent.worktree}>{worktree => <code data-worktree title={worktree()}>{worktree()}</code>}</Show>
      <span class="cockpit-secondary" title={t()("cockpit.fleet.elapsed")}>{duration()}</span>
      <span class="cockpit-secondary">{t()("cockpit.fleet.tokens", { count: count(props.agent.tokens, props.panel.locale) })} · {cost()}</span>
      <Show when={props.agent.needs_approval}><span class="cockpit-marker" data-tone="warning">{t()("cockpit.fleet.approval")}</span></Show>
      <For each={["send", "patch", "handoff"] as const}>{action =>
        <Button size="sm" variant="ghost" aria-expanded={editor() === action} disabled={!editing() || !allowForm(action)}
          onClick={() => toggle(action)}>{t()(`cockpit.fleet.action.${action}`)}</Button>}
      </For>
      <For each={[(status() === "paused" ? "resume" : "pause") as "resume" | "pause", "cancel" as const]}>{action =>
        <Button size="sm" variant="ghost" disabled={!active() || (action === "cancel" ? !stoppable.has(status())
          : action === "pause" && status() !== "running")}
          onClick={() => void execute({ action, agent_id: props.agent.agent_id })}>{t()(`cockpit.fleet.action.${action}`)}</Button>}
      </For>
      <Show when={props.agent.charter_id && props.panel.onOpenCharter && props.agent.charter_id}>{id =>
        <Button size="sm" variant="ghost" onClick={() => props.panel.onOpenCharter?.(id())}>{t()("cockpit.fleet.charter")}</Button>}
      </Show>
    </div>
    <ActionFailure error={error()} locale={props.panel.locale} />
    <Show when={editor()}>{action => <form class="fleet-fields fleet-agent-form" onSubmit={event => {
      event.preventDefault();
      void submit(action());
    }}>
      <label>{t()(`cockpit.fleet.field.${action()}`)}
        <input required value={primary()} disabled={!editing()} onInput={event => setPrimary(event.currentTarget.value)} />
      </label>
      <Show when={action() === "patch"}>
        <label>{t()("cockpit.fleet.thinking")}<select value={detail()} disabled={!editing()}
          onChange={event => setDetail(event.currentTarget.value)}>
          <option value="">{t()("cockpit.fleet.keep_current")}</option>
          <For each={efforts}>{effort => <option value={effort}>{effort}</option>}</For>
        </select></label>
      </Show>
      <Show when={action() === "handoff"}>
        <label>{t()("cockpit.fleet.task")}<textarea required value={detail()} disabled={!active()}
          onInput={event => setDetail(event.currentTarget.value)} /></label>
        <label>{t()("cockpit.fleet.handoff_charter")}<input value={handoffCharter()} disabled={!active()}
          onInput={event => setHandoffCharter(event.currentTarget.value)} /></label>
        <label>{t()("cockpit.fleet.handoff_budget")}<input type="number" step="any" min="0" value={handoffBudget()} disabled={!active()}
          onInput={event => setHandoffBudget(event.currentTarget.value)} /></label>
      </Show>
      <Show when={patchApproval()} fallback={<div class="cockpit-button-row">
        <Button type="submit" size="sm" variant="secondary" disabled={!active() || !allowForm(action())}>{t()("cockpit.fleet.apply")}</Button>
        <Button type="button" size="sm" variant="ghost" disabled={pending()} onClick={() => setEditor(undefined)}>{t()("cockpit.cancel")}</Button>
      </div>}>{approvalId => <>
        <p role="status">{t()("cockpit.fleet.patch_approval")}</p>
        <div class="cockpit-button-row">
          <For each={[true, false]}>{approved => <Button type="button" size="sm" variant={approved ? "secondary" : "ghost"} disabled={!active()}
            onClick={() => void execute({ action: "patch", agent_id: props.agent.agent_id, approval_id: approvalId(), approved })}>
            {t()(approved ? "cockpit.approve" : "cockpit.deny")}
          </Button>}</For>
        </div>
      </>}</Show>
    </form>}</Show>
  </>;
}
