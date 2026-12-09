/** Renders workspace symbol search and jumps to the selected location. */

import { createEffect, createSignal, For, onCleanup, Show } from "solid-js";
import type { LspBridge, LspWorkspaceSymbol } from "../../api/lspBridge.ts";
import { createTranslator } from "../../i18n/index.ts";
import type { MessageKey } from "../../i18n/index.ts";
import type { Translator } from "../../i18n/index.ts";

const fallbackTranslator = createTranslator("en");

/** Queries workspace symbols and forwards the chosen symbol location. */
export function WorkspaceSymbols(props: {
  bridge: LspBridge;
  path: string;
  onOpen: (path: string, line: number, column: number) => boolean;
  onClose: () => void;
  t?: Translator;
}) {
  const t: Translator = (key, args) => props.t ? props.t(key, args) : fallbackTranslator.t(key as MessageKey, args);
  const [query, setQuery] = createSignal("");
  const [matches, setMatches] = createSignal<readonly LspWorkspaceSymbol[]>([]);
  const [status, setStatus] = createSignal<"idle" | "loading" | "done" | "unavailable">("idle");
  createEffect(() => {
    const value = query().trim();
    const path = props.path;
    setMatches([]);
    setStatus(value ? "loading" : "idle");
    if (!value) return;
    const controller = new AbortController();
    const timer = setTimeout(() => {
      void props.bridge.workspaceSymbols(path, value, controller.signal).then(symbols => {
        if (controller.signal.aborted) return;
        setMatches((symbols ?? []).filter(symbol => props.bridge.pathForUri(symbol.location.uri)));
        setStatus(symbols === undefined ? "unavailable" : "done");
      }, () => { if (!controller.signal.aborted) setStatus("unavailable"); });
    }, 120);
    onCleanup(() => { clearTimeout(timer); controller.abort(); });
  });
  function open(symbol: LspWorkspaceSymbol) {
    const path = props.bridge.pathForUri(symbol.location.uri);
    const position = symbol.location.range?.start;
    if (path && props.onOpen(path, (position?.line ?? 0) + 1, (position?.character ?? 0) + 1)) props.onClose();
  }
  return <section class="editor-workspace-symbols" aria-label={t("ide.editor.workspace_symbols")} onKeyDown={event => {
    if (event.key === "Escape") { event.stopPropagation(); props.onClose(); }
  }}>
    <label>{t("ide.editor.workspace_symbols")} <input type="search" value={query()} autofocus
      onInput={event => setQuery(event.currentTarget.value)}
      onKeyDown={event => { if (event.key === "Enter" && matches()[0]) open(matches()[0]); }} /></label>
    <button type="button" onClick={props.onClose}>{t("ide.close")}</button>
    <Show when={status() === "loading"}><p role="status">{t("ide.editor.finding_symbols")}</p></Show>
    <Show when={status() === "unavailable"}><p role="status">{t("ide.editor.symbols_unavailable")}</p></Show>
    <Show when={status() === "done" && !matches().length}><p role="status">{t("ide.editor.no_symbols")}</p></Show>
    <ul>
      <For each={matches()}>{symbol => <li><button type="button" onClick={() => open(symbol)}>
        {symbol.name} <small>{symbol.containerName ?? props.bridge.pathForUri(symbol.location.uri)}</small>
      </button></li>}</For>
    </ul>
  </section>;
}
