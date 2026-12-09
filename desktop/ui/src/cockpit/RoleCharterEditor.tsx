import { createEffect, createMemo, createResource, createSignal, For, on, Show } from "solid-js";
import type { CharterDocument, RoleCharter } from "../api/fleet.ts";
import type { KianaDaemonClient } from "../api/kianaClient.ts";
import { Button } from "../kit/index.ts";
import { CHARTER_TOKEN_LIMIT, estimateCharterTokens } from "./fleet/charterTokens.ts";
import { ActionFailure, IdPicker } from "./fleet/controls.tsx";
import { Panel, translator } from "./shared.tsx";
import type { CockpitProps } from "./shared.tsx";
import "./fleet/fleet.css";

interface RoleCharterEditorProps extends CockpitProps {
  spaceId: string;
  client: Pick<KianaDaemonClient, "listCharters" | "charter" | "saveCharter">;
  issued?: ReadonlyMap<string, CharterDocument>;
  selected?: string;
  onSelect: (id: string) => void;
}

export function RoleCharterEditor(props: RoleCharterEditorProps) {
  const t = () => translator(props.locale);
  const ready = () => (props.availability ?? "ready") === "ready";
  const [ids] = createResource(ready, async () => {
    try { return await props.client.listCharters(props.spaceId); }
    catch (error) { return { ids: [], error }; }
  });
  const choices = createMemo(() => [...new Set([...(ids()?.ids ?? []), ...props.issued?.keys() ?? [],
    ...(props.selected ? [props.selected] : [])])]);
  createEffect(() => {
    if (ready() && !props.selected && choices().length) props.onSelect(choices()[0]);
  });

  return <Panel id="role-charter" title={t()("cockpit.fleet.charter")} icon="list" locale={props.locale}
    availability={props.availability} hasData>
    <Show when={ready()}>
      <ActionFailure error={ids.latest && "error" in ids.latest && ids.latest.error} locale={props.locale} />
      <IdPicker ids={choices()} selected={props.selected} onSelect={props.onSelect} label={t()("cockpit.charter.select")} locale={props.locale} />
    </Show>
    <Show when={props.selected} keyed fallback={<Show when={ready()}><p class="cockpit-empty">{t()("cockpit.charter.empty")}</p></Show>}>
      {id => <CharterAssignment id={id} spaceId={props.spaceId} client={props.client} event={props.issued?.get(id)} ready={ready()} locale={props.locale} />}
    </Show>
  </Panel>;
}

const assignmentFields = ["domain_expertise", "mission", "project_standards", "watch_outs", "frozen_interfaces"] as const;
const lines = (value: string) => value.split(/\r?\n/);
const nonblank = (entries: readonly string[]) => entries.filter(line => line.trim().length > 0);

function CharterAssignment(props: {
  id: string;
  spaceId: string;
  client: RoleCharterEditorProps["client"];
  event?: CharterDocument;
  ready: boolean;
  locale?: CockpitProps["locale"];
}) {
  const t = () => translator(props.locale);
  const [result, { mutate, refetch }] = createResource(() => props.ready, async () => {
    try { return { document: await props.client.charter(props.spaceId, props.id) }; }
    catch (error) { return { error }; }
  });
  const [draft, setDraft] = createSignal<RoleCharter>();
  const [base, setBase] = createSignal<string>();
  const [overrideText, setOverrideText] = createSignal("");
  const [dirty, setDirty] = createSignal(false);
  const [saved, setSaved] = createSignal(false);
  const [pending, setPending] = createSignal(false);
  const [error, setError] = createSignal<unknown>();
  const document = () => result.latest?.document ?? props.event;
  const verifier = () => draft()?.base_template === "verifier";
  const conflict = () => dirty() && JSON.stringify(document()?.charter) !== base();
  const readOnly = () => pending() || !props.ready;

  createEffect(on(() => props.event, () => void refetch(), { defer: true }));
  createEffect(() => {
    const current = document();
    if (current && !dirty()) load(current.charter);
  });

  function load(charter: RoleCharter) {
    setDraft(charter);
    setBase(JSON.stringify(charter));
    setOverrideText(JSON.stringify(charter.overrides, null, 2));
    setDirty(false);
  }

  const overrides = createMemo(() => {
    try {
      const value: unknown = JSON.parse(overrideText());
      return value && typeof value === "object" && !Array.isArray(value) ? value as RoleCharter["overrides"] : undefined;
    } catch { return undefined; }
  });
  const candidate = () => {
    const charter = draft();
    const requested = overrides();
    if (!charter || !requested) return;
    return { ...charter, overrides: requested, project_standards: nonblank(charter.project_standards),
      watch_outs: nonblank(charter.watch_outs), frozen_interfaces: nonblank(charter.frozen_interfaces),
      deliverable_and_checks: { artifacts: nonblank(charter.deliverable_and_checks.artifacts),
        required_checks: nonblank(charter.deliverable_and_checks.required_checks) } };
  };
  const tokens = () => !dirty() ? document()?.estimated_tokens : candidate() ? estimateCharterTokens(candidate()!) : undefined;
  const limit = () => document()?.token_limit ?? CHARTER_TOKEN_LIMIT;
  const canSave = () => dirty() && !conflict() && !readOnly() && tokens() !== undefined && tokens()! <= limit();

  function update<Field extends keyof RoleCharter>(field: Field, value: RoleCharter[Field]) {
    setDraft(current => current && { ...current, [field]: value });
    changed();
  }

  function changed() {
    setDirty(true);
    setSaved(false);
    setError(undefined);
  }

  async function save() {
    const next = candidate();
    if (!next || !canSave()) return;
    setPending(true);
    setError(undefined);
    try {
      const document = await props.client.saveCharter(props.spaceId, next);
      mutate({ document });
      load(document.charter);
      setSaved(true);
    } catch (failure) {
      setError(failure);
    } finally {
      setPending(false);
    }
  }

  return <>
    <ActionFailure error={error() ?? (!document() && result.latest?.error)} locale={props.locale} />
    <Show when={draft()} fallback={<Show when={result.loading}><p role="status">{t()("cockpit.availability.loading")}</p></Show>}>
      {current => <form class="fleet-fields" onSubmit={event => { event.preventDefault(); void save(); }}>
        <div class="cockpit-card-line">
          <strong>{current().charter_id}</strong>
          <span class="cockpit-secondary">{t()("cockpit.charter.issuer", { issuer: current().issued_by, role: current().base_template })}</span>
          <output class="cockpit-marker" role="status" data-tone={(tokens() ?? 0) > limit() ? "error" : undefined}>
            {t()("cockpit.charter.tokens", { count: tokens() ?? "—", limit: limit() })}
          </output>
        </div>
        <p class="cockpit-secondary">{t()("cockpit.charter.lock")}</p>
        <For each={assignmentFields}>{field => <label>{t()(`cockpit.charter.${field}`)}
          <textarea rows={2} readOnly={readOnly() || verifier()}
            value={typeof current()[field] === "string" ? current()[field] as string : (current()[field] as readonly string[]).join("\n")}
            onInput={event => update(field, typeof current()[field] === "string" ? event.currentTarget.value : lines(event.currentTarget.value))} />
        </label>}</For>
        <fieldset class="fleet-fields">
          <legend>{t()("cockpit.charter.deliverable_and_checks")}</legend>
          <For each={["artifacts", "required_checks"] as const}>{field => <label>{t()(`cockpit.charter.${field}`)}
            <textarea rows={2} readOnly={readOnly() || verifier() && field === "artifacts"}
              value={current().deliverable_and_checks[field].join("\n")}
              onInput={event => update("deliverable_and_checks", { ...current().deliverable_and_checks, [field]: lines(event.currentTarget.value) })} />
          </label>}</For>
        </fieldset>
        <Show when={!verifier()}>
          <details class="cockpit-details"><summary>{t()("cockpit.charter.overrides")}</summary>
            <label class="fleet-fields"><span class="cockpit-sr">{t()("cockpit.charter.overrides")}</span>
              <textarea data-source rows={4} readOnly={readOnly()} value={overrideText()}
                onInput={event => { setOverrideText(event.currentTarget.value); changed(); }} />
            </label>
          </details>
        </Show>
        <Show when={!overrides()}><p role="alert" class="cockpit-state" data-state="error">{t()("cockpit.fleet.json_object")}</p></Show>
        <Show when={conflict()}><p role="alert" class="cockpit-state" data-state="error">{t()("cockpit.fleet.conflict")}</p></Show>
        <Show when={saved()}><p role="status">{t()("cockpit.fleet.saved")}</p></Show>
        <div class="cockpit-button-row">
          <Button type="submit" size="sm" variant="secondary" disabled={!canSave()}>{t()("cockpit.fleet.save")}</Button>
          <Button type="button" size="sm" variant="ghost" disabled={!dirty() || pending()} onClick={() => {
            setError(undefined);
            const current = document();
            if (current) load(current.charter);
          }}>{t()("cockpit.fleet.reset")}</Button>
        </div>
      </form>}
    </Show>
  </>;
}
