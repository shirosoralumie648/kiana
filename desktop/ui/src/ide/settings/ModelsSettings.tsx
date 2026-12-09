/** Desktop model catalog settings, provider discovery, and active model selection. */

import { batch, createEffect, createMemo, createSignal, For, on, Show } from "solid-js";
import { DaemonError } from "../../api/kianaClient.ts";
import type { KianaDaemonClient } from "../../api/kianaClient.ts";
import { thinkingLevels } from "../../api/models.ts";
import type {
  ActiveModelState, LocalProviderDetection, ManagedModel, ModelPatch, ModelsCatalog,
  PreflightResult, ProviderPatch, ThinkingLevel,
} from "../../api/models.ts";
import { Button } from "../../kit/index.ts";
import type { Translator } from "../../i18n/index.ts";
import { ModelEditor, ProviderEditor } from "./ModelEditors.tsx";
import "./modelsSettings.css";

type ModelsClient = Pick<
  KianaDaemonClient,
  "listModels" | "saveProvider" | "deleteProvider" | "discoverModels" | "preflightModel"
> & Partial<Pick<KianaDaemonClient, "getActiveModel" | "setActiveModel" | "detectLocalModels">>;

type Operation = "loading" | "saving" | "discovering" | "probing" | "active_applying" | "detecting_local";
type Notice = { key: string; args?: readonly (string | number | boolean | null)[] };
type Problem = { code?: string; message?: string };

const LOCAL_PROBES = [
  { id: "ollama", label: "Ollama", baseUrl: "http://127.0.0.1:11434/v1" },
  { id: "lmstudio", label: "LM Studio", baseUrl: "http://127.0.0.1:1234/v1" },
] as const;

function modelKey(provider: string, id: string): string {
  return JSON.stringify([provider, id]);
}

function parseModelKey(key: string): readonly [string, string] | undefined {
  if (!key) return undefined;
  try {
    const parsed = JSON.parse(key) as unknown;
    if (Array.isArray(parsed) && typeof parsed[0] === "string" && typeof parsed[1] === "string") {
      return [parsed[0], parsed[1]];
    }
  } catch {
    return undefined;
  }
}

function formatProblem(problem: Problem, t: Translator): string {
  if (problem.message) {
    return problem.code && problem.code !== problem.message
      ? `${problem.message} (${problem.code})`
      : problem.message;
  }
  return problem.code ? t("ide.models.error_code", [problem.code]) : t("ide.models.error");
}

function isChatModel(entry: ManagedModel): boolean {
  return !entry.modelType || entry.modelType === "chat";
}

/** Renders catalog management and model selection for the connected daemon. */
export function ModelsSettings(props: {
  t: Translator;
  client: ModelsClient;
  connected: boolean;
  onActiveModelApplied?: (state: ActiveModelState) => void;
}) {
  const [catalog, setCatalog] = createSignal<ModelsCatalog>();
  const [active, setActive] = createSignal<ActiveModelState>();
  const [activeModelKey, setActiveModelKey] = createSignal("");
  const [activeThinking, setActiveThinking] = createSignal<ThinkingLevel>("off");
  const [providerId, setProviderId] = createSignal("");
  const [modelId, setModelId] = createSignal("");
  const [addingProvider, setAddingProvider] = createSignal(false);
  const [addingModel, setAddingModel] = createSignal(false);
  const [operation, setOperation] = createSignal<Operation>();
  const [notice, setNotice] = createSignal<Notice>();
  const [problem, setProblem] = createSignal<Problem>();
  const [warnings, setWarnings] = createSignal<readonly string[]>([]);
  const [requested, setRequested] = createSignal<ThinkingLevel>("off");
  const [tools, setTools] = createSignal(false);
  const [preflight, setPreflight] = createSignal<PreflightResult>();
  const provider = createMemo(() => catalog()?.providers.find(entry => entry.id === providerId()));
  const cancelAddProvider = createMemo(() => provider() ? () => setAddingProvider(false) : undefined);
  const models = createMemo(() => catalog()?.models.filter(entry => entry.provider === providerId()) ?? []);
  const chatModels = createMemo(() => (catalog()?.models ?? []).filter(isChatModel));
  const model = createMemo(() => models().find(entry => entry.id === modelId()));
  const disabled = () => !props.connected || Boolean(operation());
  const diagnostics = createMemo(() => catalog()?.diagnostics.filter(entry => !entry.provider_id || entry.provider_id === providerId()) ?? []);

  function syncActiveSelection(next: ModelsCatalog, activeState = active(), preferProvider?: string, preferModel?: string) {
    const candidates = next.models.filter(isChatModel);
    const preferredKey = preferProvider && preferModel ? modelKey(preferProvider, preferModel) : undefined;
    const activeKey = activeState?.provider && activeState.model_id
      ? modelKey(activeState.provider, activeState.model_id) : undefined;
    const currentKey = activeModelKey();
    const chosen = [preferredKey, currentKey, activeKey]
      .find(key => key && candidates.some(entry => modelKey(entry.provider, entry.id) === key))
      ?? (candidates[0] ? modelKey(candidates[0].provider, candidates[0].id) : "");
    setActiveModelKey(chosen);
  }

  function replaceCatalog(next: ModelsCatalog, preferProvider = providerId(), preferModel = modelId()) {
    const selected = next.providers.find(entry => entry.id === preferProvider)
      ?? next.providers.find(entry => entry.configured) ?? next.providers[0];
    const available = next.models.filter(entry => entry.provider === selected?.id);
    const chosenModel = (available.find(entry => entry.id === preferModel) ?? available[0])?.id ?? "";
    batch(() => {
      setCatalog(next);
      setProviderId(selected?.id ?? "");
      setModelId(chosenModel);
      syncActiveSelection(next, active(), preferProvider && preferModel ? selected?.id : undefined, preferProvider && preferModel ? chosenModel : undefined);
      setAddingProvider(false);
      setAddingModel(false);
      setPreflight(undefined);
    });
  }

  async function run(current: Operation, action: () => Promise<void>) {
    if (disabled()) return;
    setOperation(current);
    setNotice(undefined);
    setProblem(undefined);
    setWarnings([]);
    try {
      await action();
    } catch (error) {
      if (error instanceof DaemonError) {
        const detail = error.message && error.message !== error.code ? error.message : undefined;
        setProblem({ code: error.code, message: detail });
      } else if (error instanceof Error && error.message.trim()) {
        setProblem({ message: error.message.trim() });
      } else {
        setProblem({});
      }
    } finally {
      setOperation(undefined);
    }
  }

  const reload = () => run("loading", async () => {
    const [nextCatalog, nextActive] = await Promise.all([
      props.client.listModels(),
      props.client.getActiveModel?.().catch(error => {
        if (error instanceof DaemonError && error.status === 404) return undefined;
        return undefined;
      }) ?? Promise.resolve(undefined),
    ]);
    batch(() => {
      if (nextActive) {
        setActive(nextActive);
        setActiveThinking(nextActive.thinking_level);
      }
      replaceCatalog(nextCatalog, nextActive?.provider ?? providerId(), nextActive?.model_id ?? modelId());
      if (nextActive?.provider && nextActive.model_id) {
        syncActiveSelection(nextCatalog, nextActive, nextActive.provider, nextActive.model_id);
      }
    });
  });
  createEffect(on(() => props.connected, ready => { if (ready) void reload(); }));

  function selectProvider(id: string) {
    batch(() => {
      setProviderId(id);
      setModelId(models()[0]?.id ?? "");
      setAddingProvider(false);
      setAddingModel(false);
      setPreflight(undefined);
    });
  }

  function selectModel(id: string) {
    batch(() => {
      setModelId(id);
      setAddingModel(false);
      setPreflight(undefined);
    });
  }

  function saveProvider(id: string, patch: ProviderPatch) {
    void run("saving", async () => {
      replaceCatalog(await props.client.saveProvider(id, patch, addingProvider() || !provider()), id);
      setNotice({ key: "ide.models.saved" });
    });
  }

  function deleteProvider() {
    void run("saving", async () => {
      replaceCatalog(await props.client.deleteProvider(providerId()));
      setNotice({ key: "ide.models.removed" });
    });
  }

  function saveModel(id: string, patch: ModelPatch | null) {
    void run("saving", async () => {
      replaceCatalog(await props.client.saveProvider(providerId(), { models: { [id]: patch } }), providerId(), id);
      setNotice({ key: patch ? "ide.models.saved" : "ide.models.removed" });
    });
  }

  function discover() {
    void run("discovering", async () => {
      const result = await props.client.discoverModels(providerId());
      replaceCatalog(await props.client.listModels());
      setNotice({ key: result.offline ? "ide.models.offline_cache" : "ide.models.discovered" });
      setWarnings(result.warnings);
    });
  }

  function probe() {
    void run("probing", async () => {
      setPreflight(undefined);
      setPreflight(await props.client.preflightModel({
        provider: providerId(), model: modelId(), requested_thinking: requested(), check_tools: tools(),
      }));
    });
  }

  function applyActiveModel() {
    const selected = parseModelKey(activeModelKey());
    if (!selected || !props.client.setActiveModel) return;
    const [selectedProvider, selectedModel] = selected;
    void run("active_applying", async () => {
      const applied = await props.client.setActiveModel!({
        provider: selectedProvider,
        model_id: selectedModel,
        thinking_level: activeThinking(),
      });
      batch(() => {
        setActive(applied);
        setActiveThinking(applied.thinking_level);
        if (applied.provider && applied.model_id) {
          setActiveModelKey(modelKey(applied.provider, applied.model_id));
        }
        setNotice({ key: "ide.models.active_applied" });
      });
      props.onActiveModelApplied?.(applied);
    });
  }

  async function detectLocalFallback(): Promise<{ detected: readonly LocalProviderDetection[]; catalog: ModelsCatalog }> {
    let latest = catalog() ?? await props.client.listModels();
    const detected: LocalProviderDetection[] = [];
    for (const candidate of LOCAL_PROBES) {
      try {
        const response = await fetch(`${candidate.baseUrl}/models`, {
          method: "GET",
          signal: AbortSignal.timeout(1500),
          headers: { Accept: "application/json" },
        });
        if (!response.ok) continue;
        const payload = await response.json() as { data?: { id?: string }[]; models?: { id?: string; name?: string }[] };
        const items = Array.isArray(payload.data) ? payload.data : Array.isArray(payload.models) ? payload.models : [];
        const ids = items.flatMap(item => {
          const id = typeof item.id === "string" ? item.id : "name" in item && typeof item.name === "string" ? item.name : undefined;
          return id ? [id] : [];
        });
        const exists = latest.providers.some(entry => entry.id === candidate.id);
        latest = await props.client.saveProvider(candidate.id, {
          label: candidate.label,
          api: "openai-completions",
          baseUrl: candidate.baseUrl,
          auth: { kind: "none" },
          discoverModels: true,
        }, !exists);
        try {
          await props.client.discoverModels(candidate.id);
          latest = await props.client.listModels();
        } catch {
          // Keep the registered provider even if subsequent discovery fails.
        }
        detected.push({ provider: candidate.id, label: candidate.label, baseUrl: candidate.baseUrl, models: ids });
      } catch {
        // Endpoint not listening locally.
      }
    }
    return { detected, catalog: latest };
  }

  function detectLocal() {
    void run("detecting_local", async () => {
      let result: { detected: readonly LocalProviderDetection[]; catalog: ModelsCatalog };
      if (props.client.detectLocalModels) {
        try {
          result = await props.client.detectLocalModels();
        } catch (error) {
          if (error instanceof DaemonError && error.status === 404) {
            result = await detectLocalFallback();
          } else {
            throw error;
          }
        }
      } else {
        result = await detectLocalFallback();
      }
      const first = result.detected[0];
      const firstModel = first?.models[0] ?? result.catalog.models.find(entry => entry.provider === first?.provider)?.id;
      replaceCatalog(result.catalog, first?.provider ?? providerId(), firstModel ?? modelId());
      if (first && firstModel) {
        syncActiveSelection(result.catalog, active(), first.provider, firstModel);
      }
      if (result.detected.length) {
        setNotice({ key: "ide.models.local_detected", args: [result.detected.map(item => item.label).join(", ")] });
      } else {
        setNotice({ key: "ide.models.local_none" });
      }
    });
  }

  return <div class="models-settings">
    <div class="models-actions" aria-live="polite">
      <Show when={!props.connected}><span>{props.t("ide.models.disconnected")}</span></Show>
      <Show when={operation()}>{current => <span>{props.t(`ide.models.${current()}`)}</span>}</Show>
      <Show when={notice()}>{current => <span>{props.t(current().key, current().args)}</span>}</Show>
      <Show when={problem()}>{err => <span role="alert">{formatProblem(err(), props.t)}</span>}</Show>
    </div>
    <Show when={catalog()} fallback={<Show when={!operation() && props.connected}>
      <Button type="button" size="sm" variant="secondary" onClick={() => void reload()}>{props.t("ide.models.reload")}</Button>
    </Show>}>
      <fieldset class="models-active" disabled={disabled()}>
        <legend>{props.t("ide.models.active_title")}</legend>
        <p class="models-active-summary">
          <Show when={active()?.provider && active()?.model_id} fallback={props.t("ide.models.active_none")}>
            {props.t("ide.models.active_current", [active()!.provider!, active()!.model_id!, active()!.effective_thinking])}
          </Show>
        </p>
        <div class="models-actions models-selectors">
          <label>{props.t("ide.models.active_model")}
            <select value={activeModelKey()} disabled={disabled() || !chatModels().length}
              onChange={event => setActiveModelKey(event.currentTarget.value)}>
              <Show when={!chatModels().length}>
                <option value="">{props.t("ide.models.no_chat_models")}</option>
              </Show>
              <For each={chatModels()}>{entry => <option value={modelKey(entry.provider, entry.id)}>
                {entry.provider} / {entry.displayName || entry.id}
              </option>}</For>
            </select>
          </label>
          <label>{props.t("ide.models.active_thinking")}
            <select value={activeThinking()} disabled={disabled()}
              onChange={event => setActiveThinking(event.currentTarget.value as ThinkingLevel)}>
              <For each={thinkingLevels}>{level => <option value={level}>{level}</option>}</For>
            </select>
          </label>
          <Button type="button" size="sm" variant="primary"
            disabled={disabled() || !activeModelKey() || !props.client.setActiveModel}
            onClick={applyActiveModel}>{props.t("ide.models.use_for_chat")}</Button>
          <Button type="button" size="sm" variant="secondary" disabled={disabled()} onClick={detectLocal}>
            {props.t("ide.models.detect_local")}
          </Button>
        </div>
      </fieldset>
      <div class="models-actions models-selectors">
        <label>{props.t("ide.models.provider")}
          <select value={addingProvider() ? "" : providerId()} disabled={disabled()}
            onChange={event => selectProvider(event.currentTarget.value)}>
            <Show when={addingProvider() || !providerId()}><option value="">{props.t("ide.models.new_provider")}</option></Show>
            <For each={catalog()?.providers}>{entry => <option value={entry.id}>{entry.label || entry.id}</option>}</For>
          </select>
        </label>
        <Button type="button" size="sm" variant="secondary" disabled={disabled()} onClick={() => setAddingProvider(true)}>
          {props.t("ide.models.add_provider")}
        </Button>
        <Button type="button" size="sm" variant="secondary" disabled={disabled() || addingProvider() || !provider()?.baseUrl}
          onClick={discover}>{props.t("ide.models.discover")}</Button>
      </div>
      <Show when={!addingProvider() && provider()} keyed fallback={<ProviderEditor t={props.t} disabled={disabled()}
        onSave={saveProvider} onCancel={cancelAddProvider()} />}>
        {entry => <ProviderEditor t={props.t} provider={entry} disabled={disabled()} onSave={saveProvider}
          onDelete={entry.configured ? deleteProvider : undefined} />}
      </Show>
      <Show when={warnings().length}><ul class="models-warnings"><For each={warnings()}>{message => <li>{message}</li>}</For></ul></Show>
      <Show when={!addingProvider() && provider()}>
        <div class="models-actions models-selectors">
          <label>{props.t("ide.models.model")}
            <select value={addingModel() ? "" : modelId()} disabled={disabled()} onChange={event => selectModel(event.currentTarget.value)}>
              <Show when={addingModel() || !modelId()}><option value="">{props.t("ide.models.select_model")}</option></Show>
              <For each={models()}>{entry => <option value={entry.id}>{entry.displayName || entry.id}</option>}</For>
            </select>
          </label>
          <Show when={!addingModel() && model()}>{entry => <span class="models-source">
            {props.t(`ide.models.source.${entry().source}`)}
          </span>}</Show>
          <Button type="button" size="sm" variant="secondary" disabled={disabled()} onClick={() => {
            setAddingModel(true);
            setPreflight(undefined);
          }}>{props.t("ide.models.add_model")}</Button>
        </div>
        <Show when={addingModel()}>
          <ModelEditor t={props.t} disabled={disabled()} onSave={saveModel} onCancel={() => setAddingModel(false)} />
        </Show>
        <Show when={!addingModel() && model()} keyed>
          {entry => <ModelEditor model={entry} t={props.t} disabled={disabled()} onSave={saveModel}
            onDelete={entry.configured ? () => saveModel(entry.id, null) : undefined} />}
        </Show>
        <Show when={!addingModel() && model() && (!model()?.modelType || model()?.modelType === "chat")}>
          <fieldset class="models-probe" disabled={disabled()}>
            <legend>{props.t("ide.models.preflight")}</legend>
            <div class="models-actions models-selectors">
              <label>{props.t("ide.models.thinking")}
                <select value={requested()} onChange={event => setRequested(event.currentTarget.value as ThinkingLevel)}>
                  <For each={thinkingLevels}>{level => <option value={level}>{level}</option>}</For>
                </select>
              </label>
              <label><input type="checkbox" checked={tools()} onChange={event => setTools(event.currentTarget.checked)} />
                {props.t("ide.models.test_tools")}</label>
              <Button type="button" size="sm" variant="primary" onClick={probe}>{props.t("ide.models.run_preflight")}</Button>
            </div>
            <Show when={preflight()}>{result => <div class="models-result" role="status" data-ok={result().ok}>
              <strong>{props.t(result().ok ? "ide.models.preflight_passed" : "ide.models.preflight_failed", [result().latency_ms])}</strong>
              <div>{props.t("ide.models.effort", [result().requested_thinking, result().effective_thinking, result().budget_tokens ?? "—"])}
                <Show when={result().clamped}> {props.t("ide.models.clamped")}</Show>
              </div>
              <Show when={result().error}><p>{result().error}</p></Show>
              <Show when={result().warnings.length}><ul class="models-warnings">
                <For each={result().warnings}>{message => <li>{message}</li>}</For>
              </ul></Show>
            </div>}</Show>
          </fieldset>
        </Show>
      </Show>
      <Show when={diagnostics().length}>
        <details class="models-diagnostics">
          <summary>{props.t("ide.models.diagnostics", [diagnostics().length])}</summary>
          <ul class="models-warnings"><For each={diagnostics()}>{item => <li>
            {[item.provider_id, item.model_id ?? item.location].filter(Boolean).join("/")} {item.message}
          </li>}</For></ul>
        </details>
      </Show>
    </Show>
  </div>;
}
