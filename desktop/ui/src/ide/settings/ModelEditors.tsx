/** Forms for editing managed providers and models in the catalog. */

import { createSignal, For, Show } from "solid-js";
import { createStore } from "solid-js/store";
import { budgetLevels, rateFields } from "../../api/models.ts";
import type { ManagedModel, ModelPatch, ModelProvider, ProviderPatch } from "../../api/models.ts";
import { Button } from "../../kit/index.ts";
import type { Translator } from "../../i18n/index.ts";
import { buildModelPatch, modelDraft } from "./modelPatches.ts";
import type { NumericField } from "./modelPatches.ts";

const providerApis = [
  "openai-completions", "openai-responses", "anthropic-messages", "google-genai", "google-vertex", "kiana-messages",
];

interface EditorProps {
  readonly t: Translator;
  readonly disabled: boolean;
  readonly onCancel?: () => void;
  readonly onDelete?: () => void;
}

function EditorActions(props: EditorProps & { readonly removeLabel: string }) {
  const [confirm, setConfirm] = createSignal(false);
  return <div class="models-actions">
    <Button type="submit" size="sm" variant="primary" disabled={props.disabled}>{props.t("ide.models.save")}</Button>
    <Show when={props.onCancel}><Button type="button" size="sm" variant="ghost" onClick={props.onCancel}>
      {props.t("ide.models.cancel")}
    </Button></Show>
    <Show when={props.onDelete}>
      <Show when={confirm()} fallback={<Button type="button" size="sm" variant="ghost"
        disabled={props.disabled} onClick={() => setConfirm(true)}>{props.removeLabel}</Button>}>
        <Button type="button" size="sm" variant="danger" disabled={props.disabled} onClick={() => {
          setConfirm(false);
          props.onDelete?.();
        }}>{props.t("ide.models.confirm_remove")}</Button>
        <Button type="button" size="sm" variant="ghost" onClick={() => setConfirm(false)}>
          {props.t("ide.models.cancel")}
        </Button>
      </Show>
    </Show>
  </div>;
}

/** Renders provider configuration fields and save actions. */
export function ProviderEditor(props: EditorProps & {
  readonly provider?: ModelProvider;
  readonly onSave: (id: string, patch: ProviderPatch) => void;
}) {
  const provider = props.provider;
  const [draft, edit] = createStore({
    id: provider?.id ?? "",
    label: provider?.label ?? "",
    api: provider?.api ?? "openai-completions",
    baseUrl: provider?.baseUrl ?? "",
    discoverModels: provider?.discoverModels ?? true,
    apiKey: "",
    clearKey: false,
  });
  const apiOptions = provider?.api && !providerApis.includes(provider.api)
    ? [...providerApis, provider.api] : providerApis;

  function submit(event: SubmitEvent) {
    event.preventDefault();
    if (props.disabled) return;
    const id = draft.id.trim();
    if (!id) return;
    const patch: ProviderPatch = {
      ...(!provider || draft.label !== (provider.label ?? "") ? { label: draft.label.trim() } : {}),
      ...(!provider || draft.api !== (provider.api ?? "openai-completions") ? { api: draft.api } : {}),
      ...(!provider || draft.baseUrl !== (provider.baseUrl ?? "") ? { baseUrl: draft.baseUrl.trim() } : {}),
      ...(!provider || draft.discoverModels !== provider.discoverModels ? { discoverModels: draft.discoverModels } : {}),
      ...(draft.clearKey ? { apiKey: null } : draft.apiKey.trim() ? { apiKey: draft.apiKey.trim() } : {}),
    };
    if (!Object.keys(patch).length) return;
    // Credentials are write-only, including after a failed request.
    edit("apiKey", "");
    props.onSave(id, patch);
  }

  return <form class="models-editor" onSubmit={submit}>
    <fieldset disabled={props.disabled}>
      <legend>{props.t(provider ? "ide.models.edit_provider" : "ide.models.add_provider")}</legend>
      <div class="models-fields">
        <Show when={!provider}><label>{props.t("ide.models.provider_id")}<input value={draft.id} required spellcheck={false}
          onInput={event => edit("id", event.currentTarget.value)} /></label></Show>
        <label>{props.t("ide.models.label")}<input value={draft.label} onInput={event => edit("label", event.currentTarget.value)} /></label>
        <label>{props.t("ide.models.protocol")}<select value={draft.api} onChange={event => edit("api", event.currentTarget.value)}>
          <For each={apiOptions}>{api => <option value={api}>{api}</option>}</For>
        </select></label>
        <label>{props.t("ide.models.endpoint")}<input type="url" value={draft.baseUrl} required={!provider || !!provider.baseUrl}
          onInput={event => edit("baseUrl", event.currentTarget.value)} placeholder={props.t("ide.models.base_url_example")} /></label>
        <label>{props.t(provider?.hasCredential ? "ide.models.replace_key" : "ide.models.key")}
          <input type="password" autocomplete="new-password" value={draft.apiKey} disabled={draft.clearKey}
            onInput={event => edit("apiKey", event.currentTarget.value)} /></label>
      </div>
      <div class="models-actions">
        <label><input type="checkbox" checked={draft.discoverModels} onChange={event => edit("discoverModels", event.currentTarget.checked)} />
          {props.t("ide.models.discovery_enabled")}</label>
        <Show when={provider?.configured && provider.hasCredential}>
          <label><input type="checkbox" checked={draft.clearKey} onChange={event => edit("clearKey", event.currentTarget.checked)} />
            {props.t("ide.models.remove_key")}</label>
        </Show>
      </div>
    </fieldset>
    <EditorActions t={props.t} disabled={props.disabled} onCancel={props.onCancel} onDelete={props.onDelete}
      removeLabel={props.t("ide.models.delete_provider")} />
  </form>;
}

/** Renders model configuration fields and validates catalog changes. */
export function ModelEditor(props: EditorProps & {
  readonly model?: ManagedModel;
  readonly onSave: (id: string, patch: ModelPatch) => void;
}) {
  const model = props.model;
  const [id, setId] = createSignal(model?.id ?? "");
  const [name, setName] = createSignal(model?.displayName ?? "");
  const [draft, edit] = createStore(modelDraft(model));
  const [body, setBody] = createSignal(model?.extraBody ? JSON.stringify(model.extraBody, null, 2) : "");
  const [invalidBody, setInvalidBody] = createSignal(false);

  function submit(event: SubmitEvent) {
    event.preventDefault();
    if (props.disabled || !id().trim()) return;
    try {
      const patch = buildModelPatch(model, draft, body(), name().trim());
      setInvalidBody(false);
      if (!model || Object.keys(patch).length > 1) props.onSave(id().trim(), patch);
    } catch {
      setInvalidBody(true);
    }
  }

  function numeric(field: NumericField, label: string, min: number, step: number | "any", hint?: string) {
    return <label>{label}
      <input type="number" min={min} step={step} value={draft[field]} onInput={event => edit(field, event.currentTarget.value)} />
      <Show when={hint}><small>{hint}</small></Show>
    </label>;
  }

  return <form class="models-editor" onSubmit={submit}>
    <fieldset disabled={props.disabled}>
      <legend>{props.t(model ? "ide.models.edit_model" : "ide.models.add_model")}</legend>
      <div class="models-fields">
        <Show when={!model}><label>{props.t("ide.models.model_id")}<input value={id()} required spellcheck={false}
          onInput={event => setId(event.currentTarget.value)} /></label></Show>
        <label>{props.t("ide.models.label")}<input value={name()} onInput={event => setName(event.currentTarget.value)} /></label>
        {numeric("contextWindow", props.t("ide.models.context"), 1, 1)}
        {numeric("maxOutputTokens", props.t("ide.models.output_limit"), 1, 1)}
      </div>
      <fieldset class="models-fields">
        <legend>{props.t("ide.models.budgets")}</legend>
        <For each={budgetLevels}>{level => {
          const effective = model?.thinking?.effectiveBudgets?.[level];
          return numeric(level, level, 0, 1, effective == null ? undefined : props.t("ide.models.effective_budget", [effective]));
        }}</For>
      </fieldset>
      <fieldset class="models-fields">
        <legend>{props.t("ide.models.rates")}</legend>
        <For each={rateFields}>{rate => numeric(rate, props.t(`ide.models.rate.${rate}`), 0, "any")}</For>
      </fieldset>
      <label>{props.t("ide.models.extra_body")}
        <textarea rows={4} spellcheck={false} value={body()} onInput={event => {
          setBody(event.currentTarget.value);
          setInvalidBody(false);
        }} />
      </label>
      <Show when={invalidBody()}><p role="alert">{props.t("ide.models.invalid_body")}</p></Show>
    </fieldset>
    <EditorActions t={props.t} disabled={props.disabled} onCancel={props.onCancel} onDelete={props.onDelete}
      removeLabel={props.t("ide.models.delete_model_patch")} />
  </form>;
}
