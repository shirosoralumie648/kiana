import { createMemo, createSignal, For, Show } from "solid-js";
import type { WorkflowAction, WorkflowNode } from "../../api/fleet.ts";
import type { Locale } from "../../i18n/index.ts";
import { Button } from "../../kit/index.ts";
import { translator } from "../shared.tsx";

export function WorkflowPatches(props: {
  nodes: readonly WorkflowNode[];
  editable: readonly WorkflowNode[];
  disabled: boolean;
  locale?: Locale;
  onAction: (action: WorkflowAction) => Promise<boolean>;
}) {
  const t = () => translator(props.locale);
  const [after, setAfter] = createSignal("");
  const [id, setId] = createSignal("");
  const [type, setType] = createSignal("agent");
  const [role, setRole] = createSignal("reviewer");
  const [prompt, setPrompt] = createSignal("");
  const [target, setTarget] = createSignal("");
  const [model, setModel] = createSignal("");
  const [thinking, setThinking] = createSignal("");
  const [revisedPrompt, setRevisedPrompt] = createSignal("");
  const predecessors = createMemo(() => props.nodes.filter(node => node.type !== "router"));
  const canInsert = () => predecessors().some(node => node.id === after()) && id().trim() && (type() !== "agent" || role().trim());
  const canUpdate = () => props.editable.some(node => node.id === target()) && (model().trim() || thinking().trim() || revisedPrompt().trim());

  async function insert() {
    if (!canInsert() || props.disabled) return;
    const node = { id: id().trim(), type: type(), prompt: prompt(), ...(type() === "agent" ? { role: role().trim() } : {}) };
    if (await props.onAction({ action: "patch_live", edit: { kind: "insert_after", after: after(), node } })) {
      setId("");
      setPrompt("");
    }
  }

  async function update() {
    if (!canUpdate() || props.disabled) return;
    const patch = { model: model().trim() || undefined, thinking: thinking().trim() || undefined, prompt: revisedPrompt() || undefined };
    if (await props.onAction({ action: "patch_live", edit: { kind: "update", node_id: target(), patch } })) {
      setTarget("");
      setModel("");
      setThinking("");
      setRevisedPrompt("");
    }
  }

  return <>
    <Show when={predecessors().length}>
      <details class="cockpit-details fleet-fields"><summary>{t()("cockpit.workflow.insert")}</summary>
        <form class="fleet-fields" onSubmit={event => { event.preventDefault(); void insert(); }}>
          <label>{t()("cockpit.workflow.after")}<select required value={after()} onChange={event => setAfter(event.currentTarget.value)}>
            <option value="" disabled>{t()("cockpit.fleet.choose")}</option>
            <For each={predecessors()}>{node => <option value={node.id}>{node.id}</option>}</For>
          </select></label>
          <label>{t()("cockpit.workflow.node_id")}<input required value={id()} onInput={event => setId(event.currentTarget.value)} /></label>
          <label>{t()("cockpit.workflow.node_type")}<select value={type()} onChange={event => setType(event.currentTarget.value)}>
            <option value="agent">{t()("cockpit.workflow.type.agent")}</option>
            <option value="human_gate">{t()("cockpit.workflow.type.human_gate")}</option>
          </select></label>
          <Show when={type() === "agent"}>
            <label>{t()("cockpit.workflow.field.role")}<input required value={role()} onInput={event => setRole(event.currentTarget.value)} /></label>
          </Show>
          <label>{t()("cockpit.workflow.field.prompt")}<textarea rows={2} value={prompt()} onInput={event => setPrompt(event.currentTarget.value)} /></label>
          <Button type="submit" size="sm" variant="secondary" disabled={props.disabled || !canInsert()}>{t()("cockpit.workflow.patch")}</Button>
        </form>
      </details>
    </Show>
    <Show when={props.editable.length}>
      <details class="cockpit-details fleet-fields"><summary>{t()("cockpit.workflow.update")}</summary>
        <form class="fleet-fields" onSubmit={event => { event.preventDefault(); void update(); }}>
          <label>{t()("cockpit.workflow.step")}<select required value={target()} onChange={event => setTarget(event.currentTarget.value)}>
            <option value="" disabled>{t()("cockpit.fleet.choose")}</option>
            <For each={props.editable}>{node => <option value={node.id}>{node.id}</option>}</For>
          </select></label>
          <label>{t()("cockpit.workflow.field.model")}<input value={model()} onInput={event => setModel(event.currentTarget.value)} /></label>
          <label>{t()("cockpit.workflow.field.thinking")}<input value={thinking()} onInput={event => setThinking(event.currentTarget.value)} /></label>
          <label>{t()("cockpit.workflow.field.prompt")}<textarea rows={2} value={revisedPrompt()} onInput={event => setRevisedPrompt(event.currentTarget.value)} /></label>
          <Button type="submit" size="sm" variant="secondary" disabled={props.disabled || !canUpdate()}>{t()("cockpit.workflow.patch")}</Button>
        </form>
      </details>
    </Show>
  </>;
}
