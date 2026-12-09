/** Monaco-based merge view for conflicting local and disk revisions. */

import { createEffect, createSignal, onCleanup, onMount, Show, untrack } from "solid-js";
import type { editor } from "monaco-editor";
import { createTranslator } from "../../i18n/index.ts";
import type { MessageKey } from "../../i18n/index.ts";
import type { Translator } from "../../i18n/index.ts";
import { loadMonaco, monacoLanguage } from "./monacoRuntime.ts";
import { applyMonacoTheme, watchMonacoTheme } from "./monacoTheme.ts";
import "./monaco.css";

const fallbackTranslator = createTranslator("en");

interface MonacoMergeLabels {
  base: string;
  disk: string;
  result: string;
  loading: string;
}

interface MonacoMergeProps {
  path: string;
  language?: string;
  base: string;
  disk: string;
  text: string;
  mode: "dark" | "light";
  readOnly?: boolean;
  onChange(text: string): void;
  labels?: MonacoMergeLabels;
  t?: Translator;
}

/** Renders a file conflict and forwards the selected resolution. */
export function MonacoMerge(props: MonacoMergeProps) {
  let host!: HTMLDivElement;
  let applying = false;
  const [baseline, setBaseline] = createSignal<"base" | "disk">("disk");
  const [view, setView] = createSignal<editor.IStandaloneDiffEditor>();
  const [failed, setFailed] = createSignal(false);
  const t: Translator = (key, args) => props.t ? props.t(key, args) : fallbackTranslator.t(key as MessageKey, args);
  const labels = (): MonacoMergeLabels => props.labels ?? {
    base: t("ide.editor.merge_base"),
    disk: t("ide.editor.merge_disk"),
    result: t("ide.editor.merge_result"),
    loading: t("ide.editor.merge_loading"),
  };
  const original = () => props[baseline()];

  let refreshTheme: (() => void) | undefined;

  onMount(() => {
    let mounted = true;
    let dispose = () => {};
    onCleanup(() => { mounted = false; refreshTheme = undefined; dispose(); });
    void loadMonaco().then(monaco => {
      if (!mounted) return;
      const language = monacoLanguage(monaco, props.language);
      const source = monaco.editor.createModel(original(), language);
      const draft = monaco.editor.createModel(props.text, language);
      let comparison: editor.IStandaloneDiffEditor | undefined;
      let change: { dispose(): void } | undefined;
      let stopWatching: (() => void) | undefined;
      dispose = () => { stopWatching?.(); change?.dispose(); comparison?.dispose(); source.dispose(); draft.dispose(); };
      refreshTheme = () => applyMonacoTheme(monaco, host, props.mode);
      refreshTheme();
      stopWatching = watchMonacoTheme(refreshTheme);
      comparison = monaco.editor.createDiffEditor(host, {
        automaticLayout: true, originalEditable: false, readOnly: props.readOnly ?? false,
        renderSideBySide: true, renderOverviewRuler: false, ignoreTrimWhitespace: false,
        minimap: { enabled: false }, scrollBeyondLastLine: false,
        editContext: false, useShadowDOM: false, autoDetectHighContrast: false,
      });
      comparison.setModel({ original: source, modified: draft });
      change = draft.onDidChangeContent(() => {
        if (!applying) props.onChange(draft.getValue(undefined, true));
      });
      setView(comparison);
    }).catch(() => {
      dispose();
      dispose = () => {};
      if (mounted) setFailed(true);
    });
  });

  createEffect(() => {
    props.mode;
    if (view()) untrack(() => refreshTheme?.());
  });

  createEffect(() => {
    const models = view()?.getModel();
    const comparison = original();
    const result = props.text;
    if (!models) return;
    if (models.original.getValue(undefined, true) !== comparison) models.original.setValue(comparison);
    if (models.modified.getValue(undefined, true) === result) return;
    applying = true;
    try { models.modified.setValue(result); } finally { applying = false; }
  });
  createEffect(() => {
    const comparison = view();
    if (!comparison) return;
    comparison.updateOptions({ readOnly: props.readOnly ?? false });
    comparison.getOriginalEditor().updateOptions({ ariaLabel: `${labels()[baseline()]} — ${props.path}`, wordBasedSuggestions: "off" });
    comparison.getModifiedEditor().updateOptions({ ariaLabel: `${labels().result} — ${props.path}`, wordBasedSuggestions: "off" });
  });

  return <section class="kiana-monaco-merge" aria-label={`${labels().result} — ${props.path}`}>
    <header class="kiana-monaco-merge-heading">
      <div role="group" aria-label={props.path}>
        <button type="button" aria-pressed={baseline() === "base"} onClick={() => setBaseline("base")}>{labels().base}</button>
        <button type="button" aria-pressed={baseline() === "disk"} onClick={() => setBaseline("disk")}>{labels().disk}</button>
      </div>
      <span>{labels().result}</span>
    </header>
    <div class="kiana-monaco" aria-busy={!view() && !failed()}>
      <div ref={host} class="kiana-monaco-surface" hidden={failed()} />
      <Show when={failed()}>
        <div class="kiana-monaco-merge-fallback">
          <textarea class="kiana-monaco-fallback" aria-label={labels()[baseline()]} value={original()} readOnly />
          <textarea class="kiana-monaco-fallback" aria-label={labels().result} value={props.text} readOnly={props.readOnly}
            onInput={event => {
              const text = event.currentTarget.value;
              props.onChange(props.text.includes("\r\n") ? text.replace(/\n/g, "\r\n") : text);
            }} />
        </div>
      </Show>
      <Show when={!failed() && !view()}><p class="wb-empty" role="status">{labels().loading}</p></Show>
    </div>
  </section>;
}
