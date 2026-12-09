/** Manages a Monaco editor view connected to shared models and language features. */

import { createEffect, createSignal, onCleanup, onMount, Show, untrack } from "solid-js";
import type { editor, IDisposable } from "monaco-editor";
import type { LspBridge, LspDiagnostic } from "../../api/lspBridge.ts";
import type { Translator } from "../../i18n/index.ts";
import { diagnosticMarker, editorModelScheme } from "./monacoProviders.ts";
import { acquireModel, loadMonaco, monacoLanguage } from "./monacoRuntime.ts";
import type { Monaco } from "./monacoRuntime.ts";
import { applyMonacoTheme, watchMonacoTheme } from "./monacoTheme.ts";
import "./monaco.css";

/** Document, editor settings, and event callbacks for a Monaco view. */
export interface MonacoHostProps {
  modelScope?: object;
  path: string;
  text: string;
  language?: string;
  bridge?: LspBridge;
  readOnly?: boolean;
  semanticReady?: boolean;
  active?: boolean;
  managedKeymap?: boolean;
  diagnostics?: readonly LspDiagnostic[];
  mode: "dark" | "light";
  reveal?: { line: number; column?: number };
  onChange(text: string): void;
  onOpenFile?(path: string, line: number, column: number): boolean | Promise<boolean>;
  openEditTargets?(paths: readonly string[], signal: AbortSignal): Promise<void>;
  onView?(view: editor.IStandaloneCodeEditor | undefined): void;
  onCursor?(line: number, column: number): void;
  onFocus?(): void;
  onSave?(): void;
  loadingLabel?: string;
  t: Translator;
}

interface ViewBinding {
  readonly view: editor.IStandaloneCodeEditor;
  readonly document: ReturnType<typeof acquireModel>;
}

/** Mounts a Monaco editor and manages its view lifecycle. */
export function MonacoHost(props: MonacoHostProps) {
  let host!: HTMLDivElement;
  const fallbackScope = {};
  const [engine, setEngine] = createSignal<Monaco>();
  const [binding, setBinding] = createSignal<ViewBinding>();
  const [failed, setFailed] = createSignal(false);

  onMount(() => {
    let active = true;
    onCleanup(() => { active = false; });
    void loadMonaco().then(monaco => { if (active) setEngine(monaco); }, () => { if (active) setFailed(true); });
  });

  createEffect(() => {
    const monaco = engine();
    const { path, bridge, modelScope } = props;
    if (!monaco) return;
    setFailed(false);
    const listener = {
      onChange: (text: string) => props.onChange(text),
      semanticReady: () => props.semanticReady !== false,
      openEditTargets: (paths: readonly string[], signal: AbortSignal) => props.openEditTargets?.(paths, signal) ?? Promise.resolve(),
      t: (key: string) => props.t(key),
      view: undefined as editor.IStandaloneCodeEditor | undefined,
    };
    const refreshTheme = () => untrack(() => applyMonacoTheme(monaco, host, props.mode));
    const disposables: IDisposable[] = [];
    let model: ReturnType<typeof acquireModel> | undefined;
    let view: editor.IStandaloneCodeEditor | undefined;
    let stopWatching: (() => void) | undefined;
    function dispose() {
      stopWatching?.();
      stopWatching = undefined;
      disposables.splice(0).forEach(item => item.dispose());
      if (view) untrack(() => props.onView?.(undefined));
      view?.dispose();
      view = undefined;
      model?.dispose();
      model = undefined;
      setBinding(undefined);
    }
    onCleanup(dispose);
    try {
      const resource = untrack(() => acquireModel(monaco, {
        scope: bridge ?? modelScope ?? fallbackScope, path, bridge, text: props.text, language: props.language,
      }, listener));
      model = resource;
      refreshTheme();
      stopWatching = watchMonacoTheme(refreshTheme);
      const openView = monaco.editor.create(host, {
        model: resource.model, automaticLayout: true, ariaLabel: path,
        readOnly: untrack(() => props.readOnly ?? false), domReadOnly: untrack(() => props.readOnly ?? false),
        editContext: false, useShadowDOM: false, wordBasedSuggestions: "off", glyphMargin: true, autoDetectHighContrast: false,
        folding: true, stickyScroll: { enabled: true }, bracketPairColorization: { enabled: true },
        guides: { bracketPairs: true, indentation: true }, minimap: { enabled: false },
        multiCursorModifier: "alt", scrollBeyondLastLine: false,
      });
      listener.view = openView;
      view = openView;
      disposables.push(monaco.editor.registerEditorOpener({
        openCodeEditor(source, resource, location) {
          const current = openView.getModel()?.uri;
          if (source !== openView || !current || resource.scheme !== editorModelScheme
            || resource.authority !== current.authority || resource.toString() === current.toString()) return false;
          const line = location && ("lineNumber" in location ? location.lineNumber : location.startLineNumber);
          const column = location && ("column" in location ? location.column : location.startColumn);
          return props.onOpenFile?.(resource.path.slice(1), line ?? 1, column ?? 1) ?? false;
        },
      }));
      disposables.push(...installShortcuts(monaco, openView, () => props.onSave?.(), untrack(() => props.managedKeymap)));
      disposables.push(openView.onDidFocusEditorText(() => props.onFocus?.()));
      disposables.push(openView.onDidChangeCursorPosition(({ position }) => {
        if (props.active !== false) props.onCursor?.(position.lineNumber, position.column);
      }));
      setBinding({ view: openView, document: resource });
      untrack(() => props.onView?.(openView));
    } catch {
      dispose();
      setFailed(true);
    }
  });

  createEffect(() => {
    const editor = binding();
    if (!editor) return;
    editor.document.setText(props.text);
  });
  createEffect(() => {
    if (!failed()) return;
    const { path, text, bridge } = props;
    bridge?.changeDocument(path, [{ text }], text);
  });
  createEffect(() => {
    const current = binding();
    const monaco = engine();
    if (!current || !monaco) return;
    const model = current.document.model;
    const language = monacoLanguage(monaco, props.language);
    if (model.getLanguageId() !== language) monaco.editor.setModelLanguage(model, language);
    const readOnly = props.readOnly ?? false;
    current.view.updateOptions({ readOnly, domReadOnly: readOnly });
  });
  createEffect(() => {
    const monaco = engine();
    if (monaco && binding()) applyMonacoTheme(monaco, host, props.mode);
  });
  createEffect(() => {
    const monaco = engine();
    const model = binding()?.document.model;
    const diagnostics = props.diagnostics;
    if (monaco && model) monaco.editor.setModelMarkers(model, "kiana-lsp", (diagnostics ?? []).map(item => diagnosticMarker(monaco, item)));
  });
  createEffect(() => {
    const editor = binding()?.view;
    if (!editor || props.active === false) return;
    editor.layout();
  });
  createEffect(() => {
    const editor = binding()?.view;
    const target = props.reveal;
    const position = target && editor?.getModel()?.validatePosition({ lineNumber: target.line, column: target.column ?? 1 });
    if (editor && position && untrack(() => props.active !== false)) {
      editor.setPosition(position);
      editor.revealPositionInCenter(position);
      editor.focus();
    }
  });

  return <div class="kiana-monaco" aria-busy={!failed() && !binding()}>
    <div ref={host} class="kiana-monaco-surface" hidden={failed()} />
    <Show when={failed()}>
      <textarea class="kiana-monaco-fallback" aria-label={props.path} readOnly={props.readOnly} value={props.text}
        onFocus={() => props.onFocus?.()} onInput={event => {
          const text = event.currentTarget.value;
          props.onChange(props.text.includes("\r\n") ? text.replace(/\n/g, "\r\n") : text);
        }} onKeyDown={event => {
          if ((event.metaKey || event.ctrlKey) && event.key.toLowerCase() === "s") {
            event.preventDefault();
            props.onSave?.();
          }
        }} />
    </Show>
    <Show when={!failed() && !binding()}><p class="wb-empty" role="status">{props.loadingLabel ?? "Loading editor…"}</p></Show>
  </div>;
}

function installShortcuts(monaco: Monaco, view: editor.IStandaloneCodeEditor, save: () => void, managedKeymap?: boolean) {
  const command = monaco.KeyMod.CtrlCmd;
  const action = (id: string, label: string, key: number, run: () => void | Promise<void>) => view.addAction({
    id, label, run, keybindings: [key], keybindingContext: "editorTextFocus",
  });
  const shortcuts = [
    action("kiana.save", "Save File", command | monaco.KeyCode.KeyS, save),
    action("kiana.references", "Find References", monaco.KeyMod.Alt | monaco.KeyCode.F7,
      () => view.getAction("editor.action.referenceSearch.trigger")?.run()),
  ];
  if (!managedKeymap) shortcuts.push(action("kiana.definition", "Go to Definition", command | monaco.KeyCode.KeyB,
    () => view.getAction("editor.action.revealDefinition")?.run()));
  return shortcuts;
}

