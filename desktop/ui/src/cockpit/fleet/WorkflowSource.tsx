import { createEffect, createMemo, createSignal, For, Show } from "solid-js";
import type { WorkflowDefinition, WorkflowDocument, WorkflowNode } from "../../api/fleet.ts";
import type { Locale } from "../../i18n/index.ts";
import { Button } from "../../kit/index.ts";
import { translator } from "../shared.tsx";
import { ActionFailure } from "./controls.tsx";

const sourceModes = ["yaml", "steps"] as const;
type EditMode = typeof sourceModes[number];
type Source = { yaml: string } | { definition: WorkflowDefinition };

export function WorkflowSource(props: {
  document: WorkflowDocument;
  pending: boolean;
  locale?: Locale;
  onSave: (source: Source) => Promise<WorkflowDocument>;
}) {
  const t = () => translator(props.locale);
  const [mode, setMode] = createSignal<EditMode>("yaml");
  const [yaml, setYaml] = createSignal("");
  const [definition, setDefinition] = createSignal<WorkflowDefinition>();
  const [base, setBase] = createSignal<string>();
  const [dirty, setDirty] = createSignal(false);
  const [selected, setSelected] = createSignal<string>();
  const [error, setError] = createSignal<unknown>();
  const [saved, setSaved] = createSignal(false);
  const selectedNode = createMemo(() => definition()?.nodes.find(node => node.id === selected()));
  const conflict = () => dirty() && props.document.yaml !== base();

  createEffect(() => { if (!dirty()) reset(props.document); });

  function reset(document: WorkflowDocument) {
    setYaml(document.yaml);
    setDefinition(document.definition);
    setBase(document.yaml);
    setSelected(current => document.definition.nodes.some(node => node.id === current) ? current : document.definition.entry);
    setDirty(false);
  }

  function changed() {
    setDirty(true);
    setSaved(false);
    setError(undefined);
  }

  function updateNode(current: WorkflowNode, patch: Partial<WorkflowNode>) {
    setDefinition(document => document && { ...document, nodes: document.nodes.map(node => node.id === current.id ? { ...node, ...patch } : node) });
    changed();
  }

  async function save() {
    const current = definition();
    if (!dirty() || props.pending || conflict() || !current) return;
    try {
      const saved = await props.onSave(mode() === "yaml" ? { yaml: yaml() } : { definition: current });
      reset(saved);
      setSaved(true);
    } catch (failure) {
      setError(failure);
    }
  }

  return <details class="cockpit-details fleet-fields"><summary>{t()("cockpit.workflow.edit_source")}</summary>
    <form class="fleet-fields" onSubmit={event => { event.preventDefault(); void save(); }}>
      <div class="cockpit-button-row">
        <For each={sourceModes}>{item => <Button size="sm" variant="ghost" aria-pressed={mode() === item}
          disabled={props.pending || dirty() && mode() !== item} onClick={() => setMode(item)}>{t()(`cockpit.workflow.source.${item}`)}</Button>}</For>
      </div>
      <Show when={mode() === "yaml"} fallback={<>
        <label>{t()("cockpit.workflow.entry")}<select value={definition()?.entry ?? ""} disabled={props.pending}
          onChange={event => { setDefinition(current => current && { ...current, entry: event.currentTarget.value }); changed(); }}>
          <For each={definition()?.nodes}>{node => <option value={node.id}>{node.id}</option>}</For>
        </select></label>
        <label>{t()("cockpit.workflow.step")}<select value={selected()} onChange={event => setSelected(event.currentTarget.value)}>
          <For each={definition()?.nodes}>{node => <option value={node.id}>{node.id}</option>}</For>
        </select></label>
        <Show when={selectedNode()}>{node => <>
          <Show when={node().type !== "router"}>
            <label>{t()("cockpit.workflow.transition")}<select disabled={props.pending}
              value={node().next ?? (node().end === "failed" ? ":failed" : ":passed")}
              onChange={event => {
                const value = event.currentTarget.value;
                updateNode(node(), { next: value.startsWith(":") ? undefined : value, end: value.startsWith(":") ? value.slice(1) : undefined });
              }}>
              <option value=":passed">{t()("cockpit.workflow.status.passed")}</option>
              <option value=":failed">{t()("cockpit.workflow.status.failed")}</option>
              <For each={definition()?.nodes.filter(candidate => candidate.id !== node().id)}>{candidate => <option value={candidate.id}>{candidate.id}</option>}</For>
            </select></label>
          </Show>
          <Show when={node().type === "agent" || node().type === "human_gate"}>
            <Show when={node().type === "agent"}>
              <For each={["role", "model", "thinking"] as const}>{field => <label>{t()(`cockpit.workflow.field.${field}`)}
                <input value={String(node()[field] ?? "")} disabled={props.pending}
                  onInput={event => updateNode(node(), { [field]: event.currentTarget.value || undefined })} />
              </label>}</For>
            </Show>
            <label>{t()("cockpit.workflow.field.prompt")}<textarea rows={2} value={String(node().prompt ?? "")} disabled={props.pending}
              onInput={event => updateNode(node(), { prompt: event.currentTarget.value })} /></label>
          </Show>
        </>}</Show>
      </>}>
        <label>{t()("cockpit.workflow.source.yaml")}<textarea data-source rows={10} spellcheck={false} required value={yaml()}
          disabled={props.pending} onInput={event => { setYaml(event.currentTarget.value); changed(); }} /></label>
      </Show>
      <ActionFailure error={error()} locale={props.locale} />
      <Show when={conflict()}><p role="alert" class="cockpit-state" data-state="error">{t()("cockpit.fleet.conflict")}</p></Show>
      <Show when={saved()}><p role="status">{t()("cockpit.fleet.saved")}</p></Show>
      <div class="cockpit-button-row">
        <Button type="submit" size="sm" variant="secondary" disabled={props.pending || !dirty() || conflict()}>{t()("cockpit.fleet.save")}</Button>
        <Button type="button" size="sm" variant="ghost" disabled={props.pending || !dirty()}
          onClick={() => { reset(props.document); setError(undefined); }}>{t()("cockpit.fleet.reset")}</Button>
      </div>
    </form>
  </details>;
}
