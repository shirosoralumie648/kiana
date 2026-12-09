import { createEffect, createMemo, createSignal, For, on, onCleanup, Show } from "solid-js";
import { DaemonError } from "../api/kianaWire.ts";
import type { HandoffPacket } from "../api/schema.ts";
import { ideSpaceRoute, requestIde } from "../ide/search/ideTransport.ts";
import type { IdeTransport } from "../ide/search/ideTransport.ts";
import { Button } from "../kit/index.ts";
import { bucketTokens, contextBucketShare, contextLimit, contextReportFromEvent, contextTotal } from "../state/contextXRay.ts";
import type { ContextMemory, ContextXRayReport } from "../state/contextXRay.ts";
import { CONTEXT_BUCKETS } from "./model.ts";
import type { ContextBucket } from "./model.ts";
import { Panel, count, percentage, translator } from "./shared.tsx";
import type { CockpitProps } from "./shared.tsx";

export { contextBucketShare, contextReportFromEvent } from "../state/contextXRay.ts";
export type { ContextXRayReport } from "../state/contextXRay.ts";

const COMMANDS = ["/compact", "/handoff"] as const;
export type ContextCommand = typeof COMMANDS[number];
export type ContextCommandFeedback = Pick<HandoffPacket, "summary">
  & Partial<Pick<HandoffPacket, "completed" | "outstanding" | "next_steps">>;

const HANDOFF_SECTIONS = [
  ["completed", "cockpit.context_handoff_completed"],
  ["outstanding", "cockpit.context_handoff_outstanding"],
  ["next_steps", "cockpit.context_handoff_next_steps"],
] as const;

function nonempty(value: unknown): string | undefined {
  return typeof value === "string" && value.length > 0 ? value : undefined;
}

interface MemorySelection { ok: boolean; memory_id: string; excluded: boolean }
interface FileSelection { ok: boolean; path: string; pinned: boolean }

export interface ContextControls {
  setMemoryExcluded(id: string, excluded: boolean): Promise<MemorySelection>;
  setPinned(path: string, pinned: boolean): Promise<FileSelection>;
}

export function createContextControls(spaceId: string, request: IdeTransport = requestIde): ContextControls {
  return {
    setMemoryExcluded: (memory_id, excluded) => request(ideSpaceRoute(spaceId, "context/exclude-memory"), {
      method: "POST", body: { memory_id, excluded },
    }),
    setPinned: (path, pinned) => request(ideSpaceRoute(spaceId, "context/pin"), {
      method: "POST", body: { path, pinned },
    }),
  };
}

interface ContextXRayPanelProps extends CockpitProps {
  data?: ContextXRayReport;
  wireReport?: unknown;
  spaceId?: string;
  request?: IdeTransport;
  controls?: ContextControls;
  onExcludeMemory?: (id: string) => void;
  onPinFile?: (path: string) => void;
  onCommand?: (command: ContextCommand) => ContextCommandFeedback | void | Promise<ContextCommandFeedback | void>;
}

export function ContextXRayPanel(props: ContextXRayPanelProps) {
  const t = () => translator(props.locale);
  const data = createMemo(() => props.data ?? contextReportFromEvent(props.wireReport));
  const promptLayers = createMemo(() => new Map(data()?.prompt?.map(layer => [layer.id, layer])));
  const controls = createMemo(() => props.controls ?? (props.spaceId ? createContextControls(props.spaceId, props.request) : undefined));
  const [memorySelections, setMemorySelections] = createSignal<ReadonlyMap<string, ContextMemory>>(new Map());
  const [fileSelections, setFileSelections] = createSignal<ReadonlyMap<string, boolean>>(new Map());
  const [pending, setPending] = createSignal<ReadonlySet<string>>(new Set());
  const [error, setError] = createSignal<string>();
  const [commandResult, setCommandResult] = createSignal<ContextCommandFeedback>();
  const [pinPath, setPinPath] = createSignal("");
  let scope = 0;
  createEffect(on([() => props.spaceId, controls], () => {
    scope += 1;
    setPending(new Set<string>());
    setMemorySelections(new Map());
    setFileSelections(new Map());
    setError(undefined);
    setCommandResult(undefined);
    setPinPath("");
  }, { defer: true }));
  onCleanup(() => { scope += 1; });

  const memories = createMemo(() => {
    const items = new Map(data()?.memories?.map(item => [item.id, item]));
    for (const [id, selection] of memorySelections()) {
      const source = items.get(id);
      if (source) items.set(id, { ...source, excluded: selection.excluded });
      else if (selection.excluded) items.set(id, selection);
    }
    return [...items.values()];
  });
  const files = createMemo(() => {
    const items = new Map(data()?.files?.map(item => [item.path, item]));
    for (const [path, pinned] of fileSelections()) {
      const source = items.get(path);
      if (source || pinned) items.set(path, { ...source, path, pinned });
    }
    return [...items.values()];
  });
  const tokens = (bucket: ContextBucket) => bucketTokens(data(), bucket);
  const total = () => contextTotal(data());
  const hasBuckets = () => CONTEXT_BUCKETS.some(bucket => tokens(bucket) !== undefined);
  const hasAllBuckets = () => CONTEXT_BUCKETS.every(bucket => tokens(bucket) !== undefined);
  const limit = () => contextLimit(data());
  const utilization = () => limit() ? percentage(total() / limit() * 100) : 0;
  const canWrite = () => (props.availability ?? "ready") === "ready";
  const percent = (value: number) => new Intl.NumberFormat(props.locale, { style: "percent", maximumFractionDigits: 1 }).format(value / 100);

  async function act(key: string, operation: () => unknown | Promise<unknown>) {
    if (!canWrite() || pending().has(key)) return;
    const activeScope = scope;
    setPending(previous => new Set(previous).add(key));
    setError(undefined);
    try {
      await operation();
    } catch (failure) {
      if (activeScope === scope) {
        const code = failure instanceof DaemonError ? failure.code : undefined;
        const detail = failure instanceof DaemonError ? nonempty(failure.details.message) : undefined;
        const message = failure instanceof Error ? nonempty(failure.message) : undefined;
        setError(detail ?? (code ? t()("cockpit.context_action_failed_code", { code }) : message ?? t()("cockpit.context_action_failed")));
      }
    } finally {
      if (activeScope === scope) setPending(previous => new Set([...previous].filter(item => item !== key)));
    }
  }

  function runCommand(command: ContextCommand) {
    const activeScope = scope;
    setCommandResult(undefined);
    void act(command, async () => {
      const result = await props.onCommand?.(command);
      if (activeScope === scope) setCommandResult({ ...result, summary: nonempty(result?.summary)
        ?? t()(command === "/compact" ? "cockpit.context_compacted" : "cockpit.context_handoff_ready") });
    });
  }

  function changeMemory(memory: ContextMemory, excluded: boolean) {
    const activeScope = scope;
    const current = controls();
    void act(`memory:${memory.id}`, async () => {
      if (current) {
        const result = await current.setMemoryExcluded(memory.id, excluded);
        if (result.ok !== true || result.memory_id !== memory.id || result.excluded !== excluded) throw new Error("Invalid context response");
      } else props.onExcludeMemory?.(memory.id);
      if (activeScope === scope) setMemorySelections(previous => new Map(previous).set(memory.id, { ...memory, excluded }));
    });
  }

  function changePin(path: string, pinned: boolean, fromInput = false) {
    const activeScope = scope;
    const current = controls();
    void act(`file:${path}`, async () => {
      let actualPath = path;
      if (current) {
        const result = await current.setPinned(path, pinned);
        if (result.ok !== true || !nonempty(result.path) || result.pinned !== pinned) throw new Error("Invalid context response");
        actualPath = result.path;
      } else props.onPinFile?.(path);
      if (activeScope !== scope) return;
      setFileSelections(previous => new Map(previous).set(actualPath, pinned));
      if (fromInput && pinPath() === path) setPinPath("");
    });
  }

  return <Panel id="context" title={t()("cockpit.context")} icon="search" availability={props.availability} locale={props.locale}
    hasData={Boolean(hasBuckets() || data()?.cacheHitRatio !== undefined || data()?.cacheLedger || promptLayers().size || memories().length || files().length || controls() || props.onCommand)}>
    <Show when={hasBuckets()}>
      <div class="cockpit-card-line"><h3>{t()("cockpit.context_window")}</h3>
        <Show when={limit() && hasAllBuckets()} fallback={<span class="cockpit-secondary">{t()("cockpit.context_reported", { total: count(total(), props.locale) })}</span>}>
          <span class="cockpit-marker" data-tone={utilization() > 75 ? "warning" : undefined}>{t()("cockpit.context_total", { total: count(total(), props.locale), limit: count(limit(), props.locale), percent: utilization() })}</span>
        </Show>
      </div>
      <div class="cockpit-context-meter" aria-hidden="true"><For each={CONTEXT_BUCKETS}>{(bucket) => <span data-bucket={bucket} style={{ "flex-basis": `${((tokens(bucket) ?? 0) / Math.max(limit(), total(), 1) * 100).toFixed(2)}%` }} />}</For></div>
      <ul class="cockpit-context-legend">
        <For each={CONTEXT_BUCKETS}>{(bucket) => <li>
          <span data-bucket={bucket} aria-hidden="true" /><span>{t()(`cockpit.context_bucket.${bucket}`)}</span>
          <code data-context-share={bucket}>{tokens(bucket) === undefined ? "—" : `${count(tokens(bucket)!, props.locale)} · ${percent(contextBucketShare(data(), bucket))}`}</code>
        </li>}</For>
      </ul>
      <Show when={hasAllBuckets() && utilization() > 75}><p class="cockpit-state" data-state="offline">{t()("cockpit.context_over_75")}</p></Show>
    </Show>
    <Show when={data()?.cacheHitRatio !== undefined}>
      <div class="cockpit-card-line"><span>{t()("cockpit.context_cache_hit_rate")}</span><code data-context-cache>{percent(data()!.cacheHitRatio! * 100)}</code></div>
    </Show>
    <Show when={data()?.cacheLedger}>{ledger =>
      <details class="cockpit-details"><summary>{t()("cockpit.cache_miss")}</summary>
        <Show when={ledger().latestReason}>{cause => <p data-cache-miss-latest>{t()("cockpit.cache_miss_latest", {
          cause: t()(`cockpit.cache_miss.${cause()}`),
        })}</p>}</Show>
        <ul class="cockpit-context-items"><For each={ledger().counts}>{miss => <li data-cache-miss-cause={miss.cause}>
          <div class="cockpit-card-line"><strong>{t()(`cockpit.cache_miss.${miss.cause}`)}</strong>
            <span class="cockpit-secondary">{t()("cockpit.cache_miss_counts", {
              requests: count(miss.requests, props.locale), tokens: count(miss.tokens, props.locale),
            })}</span></div>
        </li>}</For></ul>
      </details>
    }</Show>
    <Show when={promptLayers().size}>
      <details class="cockpit-details"><summary>{t()("cockpit.system_prompt")}</summary>
        <ol class="cockpit-prompt-layers"><For each={[...promptLayers().keys()]}>{id => <Show when={promptLayers().get(id)}>{layer => {
          const cache = () => layer().cache ?? (id <= 3 ? "CACHED_PREFIX" : "DYNAMIC_SUFFIX");
          return <li value={id} data-prompt-layer={id}>
            <div class="cockpit-card-line"><strong>{t()(`cockpit.prompt.${layer().name}`)}</strong>
              <span class="cockpit-secondary">{t()("cockpit.prompt_tokens", { value: count(layer().tokens, props.locale) })}</span></div>
            <span class="cockpit-marker" data-prompt-cache={cache()}>{t()(cache() === "CACHED_PREFIX" ? "cockpit.cached_prefix" : "cockpit.dynamic_suffix")}</span>
            <p class="cockpit-secondary">{t()(`cockpit.prompt_description.${layer().name}`)}</p>
            <Show when={layer().sections?.length}><p class="cockpit-secondary"><code>{layer().sections?.join(", ")}</code></p></Show>
            <Show when={id === 4 && (data()?.outputLanguage || layer().sections?.includes("output_language"))}>
              <div data-prompt-output-language>
                <div class="cockpit-card-line"><strong>{t()("cockpit.output_language")}</strong>
                  <Show when={data()?.outputLanguage}>{output => <span class="cockpit-secondary">{t()("cockpit.prompt_estimated_tokens", {
                    value: count(output().tokens, props.locale),
                  })}</span>}</Show>
                </div>
                <p class="cockpit-secondary">{t()("cockpit.output_language_description")}</p>
              </div>
            </Show>
            <Show when={layer().summary}><p>{layer().summary}</p></Show>
            <Show when={layer().rawPrompt !== undefined}>
              <details class="cockpit-details" data-prompt-expansion><summary>{t()("cockpit.prompt_raw")}</summary>
                <pre style={{ margin: "0", "white-space": "pre-wrap", "overflow-wrap": "anywhere" }}><code translate="no" data-prompt-raw>{layer().rawPrompt}</code></pre>
              </details>
            </Show>
          </li>;
        }}</Show>}</For></ol>
      </details>
    </Show>
    <Show when={memories().length}>
      <details class="cockpit-details"><summary>{t()("cockpit.context_bucket.memory")}</summary>
        <ul class="cockpit-context-items"><For each={memories()}>{(memory) => <li data-memory-id={memory.id} data-excluded={Boolean(memory.excluded)}>
          <div class="cockpit-card-line"><strong>{memory.label}</strong><Show when={memory.stale}><span class="cockpit-marker" data-tone="warning">{t()("cockpit.stale")}</span></Show></div>
          <Show when={memory.scope}><span class="cockpit-secondary">{memory.scope}</span></Show>
          <Show when={memory.confidence !== undefined}><span class="cockpit-secondary">{t()("cockpit.confidence", { value: percentage(memory.confidence! * 100) })}</span></Show>
          <Show when={memory.excluded}><span class="cockpit-marker">{t()(controls() ? "cockpit.excluded_short" : "cockpit.excluded")}</span></Show>
          <Show when={memory.excludable !== false && (controls() || props.onExcludeMemory && !memory.excluded)}>
            <Button variant="secondary" size="sm" disabled={!canWrite() || pending().has(`memory:${memory.id}`)} onClick={() => changeMemory(memory, !memory.excluded)}>
              {t()(memory.excluded ? "cockpit.include_memory" : controls() ? "cockpit.exclude_memory_action" : "cockpit.exclude_memory")}
            </Button>
          </Show>
        </li>}</For></ul>
      </details>
    </Show>
    <Show when={files().length || controls()}>
      <details class="cockpit-details"><summary>{t()("cockpit.context_bucket.files")}</summary>
        <Show when={controls()}>
          <form class="cockpit-card-line" onSubmit={event => {
            event.preventDefault();
            const path = pinPath();
            if (path) changePin(path, true, true);
          }}>
            <label style={{ display: "grid", gap: "0.25rem", "min-inline-size": "0" }}>{t()("cockpit.pin_path_placeholder")}
              <input value={pinPath()} onInput={event => setPinPath(event.currentTarget.value)} required disabled={!canWrite()}
                style={{ padding: "0.25rem 0.4rem", border: "1px solid var(--cockpit-border)", "border-radius": "0.35rem", color: "var(--cockpit-strong)", background: "var(--kiana-island-elevated)" }} />
            </label>
            <Button type="submit" variant="secondary" size="sm" disabled={!canWrite() || !pinPath() || pending().has(`file:${pinPath()}`)}>{t()("cockpit.pin_file")}</Button>
          </form>
        </Show>
        <ul class="cockpit-context-items"><For each={files()}>{(file) => <li data-context-file={file.path} data-pinned={Boolean(file.pinned)}>
          <div class="cockpit-card-line"><code>{file.path}</code><Show when={file.stale}><span class="cockpit-marker" data-tone="warning">{t()("cockpit.stale")}</span></Show></div>
          <Show when={file.version}><span class="cockpit-secondary"><code>{file.version}</code></span></Show>
          <Show when={file.pinned}><span class="cockpit-marker">{t()("cockpit.pinned")}</span></Show>
          <Show when={controls() || props.onPinFile && !file.pinned}>
            <Button variant="secondary" size="sm" disabled={!canWrite() || pending().has(`file:${file.path}`)} onClick={() => changePin(file.path, !file.pinned)}>{t()(file.pinned ? "cockpit.unpin_file" : "cockpit.pin_file")}</Button>
          </Show>
        </li>}</For></ul>
      </details>
    </Show>
    <Show when={props.onCommand}>
      <div class="cockpit-card-line"><For each={COMMANDS}>{command => <Button variant="secondary" size="sm" title={command}
        disabled={!canWrite() || COMMANDS.some(item => pending().has(item))} onClick={() => runCommand(command)}>
        {t()(command === "/compact" ? "cockpit.compact" : "cockpit.handoff")}
      </Button>}</For></div>
    </Show>
    <Show when={commandResult()}>{result => <div class="cockpit-secondary" role="status">
      <p>{result().summary}</p>
      <For each={HANDOFF_SECTIONS}>{([field, label]) => <Show when={result()[field]?.length}>
        <p><strong>{t()(label)}</strong></p><ul><For each={result()[field]}>{item => <li>{item}</li>}</For></ul>
      </Show>}</For>
    </div>}</Show>
    <Show when={error()}>{message => <p class="cockpit-state" data-state="error" role="alert">{message()}</p>}</Show>
  </Panel>;
}
