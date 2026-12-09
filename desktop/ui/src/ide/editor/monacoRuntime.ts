/** Loads Monaco and shares document models between editor views. */

import type { editor } from "monaco-editor";
import type { LspBridge } from "../../api/lspBridge.ts";
import { editorModelScheme, registerSharedLspProviders, toLspRange } from "./monacoProviders.ts";

/** Type of the lazily loaded Monaco editor API. */
export type Monaco = typeof import("monaco-editor/editor/editor.api.js");

let runtime: Promise<Monaco> | undefined;
let nextScope = 0;

interface DocumentScope {
  readonly id: string;
  readonly models: Map<string, SharedModel>;
}

interface ModelListener {
  onChange(text: string): void;
  semanticReady(): boolean;
  openEditTargets(paths: readonly string[], signal: AbortSignal): Promise<void>;
  t(key: string): string;
  view?: editor.IStandaloneCodeEditor;
}

interface SharedModel {
  readonly path: string;
  readonly scope: DocumentScope;
  readonly model: editor.ITextModel;
  readonly listeners: Set<ModelListener>;
  readonly bridge?: LspBridge;
  appliedText: string;
  applying: boolean;
  dispose(): void;
}

interface ModelOptions {
  readonly scope: object;
  readonly path: string;
  readonly text: string;
  readonly language?: string;
  readonly bridge?: LspBridge;
}

const scopes = new WeakMap<object, DocumentScope>();
const owners = new WeakMap<editor.ITextModel, SharedModel>();

function resourceForPath(monaco: Monaco, scope: DocumentScope, path: string) {
  return monaco.Uri.from({ scheme: editorModelScheme, authority: scope.id, path: `/${path}` });
}

/** Loads the editor API and its configured editor contributions once. */
export function loadMonaco(): Promise<Monaco> {
  return runtime ??= Promise.all([
    import("monaco-editor/editor/editor.api.js"),
    import("monaco-editor/editor/editor.worker.js?worker"),
    import("./monacoFeatures.ts"),
  ]).then(([monaco, { default: Worker }]) => {
    if (!globalThis.MonacoEnvironment) globalThis.MonacoEnvironment = { getWorker: () => new Worker() };
    registerSharedLspProviders(monaco, model => {
      const owner = owners.get(model);
      const bridge = owner?.bridge;
      const listener = owner && [...owner.listeners].find(listener => listener.semanticReady());
      if (!owner || !bridge || !listener) return;
      return {
        bridge, path: owner.path, t: listener.t,
        resource: uri => {
          const path = bridge.pathForUri(uri);
          return path && resourceForPath(monaco, owner.scope, path) || undefined;
        },
        versions: () => new Map([...owner.scope.models].map(([path, { model }]) => [path, { model, version: model.getVersionId() }])),
        openEditTargets: (paths, signal) => listener.openEditTargets(paths, signal),
      };
    });
    return monaco;
  }).catch(error => {
    runtime = undefined;
    throw error;
  });
}

/** Returns a supported Monaco language ID for the requested language. */
export function monacoLanguage(monaco: Monaco, language?: string): string {
  const id = language === "toml" ? "ini" : language === "jsonc" ? "json" : language;
  return id && monaco.languages.getLanguages().some(candidate => candidate.id === id) ? id : "plaintext";
}

function newModel(monaco: Monaco, scope: DocumentScope, options: ModelOptions): SharedModel {
  const { path, text, bridge } = options;
  const model = monaco.editor.createModel(text, monacoLanguage(monaco, options.language), resourceForPath(monaco, scope, path));
  const shared: SharedModel = { scope, model, bridge, path, appliedText: text, applying: false, listeners: new Set(),
    dispose() {
      change.dispose();
      owners.delete(model);
      model.dispose();
    },
  };
  const change = model.onDidChangeContent(event => {
    const currentText = model.getValue(undefined, true);
    const contentChanges = event.isFlush || event.isEolChange
      ? [{ text: currentText }]
      : event.changes.map(change => ({ range: toLspRange(change.range), text: change.text }));
    bridge?.changeDocument(path, contentChanges, currentText);
    if (shared.applying) return;
    shared.appliedText = currentText;
    shared.listeners.values().next().value?.onChange(currentText);
  });
  owners.set(model, shared);
  return shared;
}

/** Acquires a shared document model and subscribes to its changes. */
export function acquireModel(monaco: Monaco, options: ModelOptions, listener: ModelListener) {
  let scope = scopes.get(options.scope);
  if (!scope) {
    scope = { id: String(++nextScope), models: new Map() };
    scopes.set(options.scope, scope);
  }
  let shared = scope.models.get(options.path);
  if (!shared) {
    shared = newModel(monaco, scope, options);
    scope.models.set(options.path, shared);
  }
  const { model, listeners } = shared;
  listeners.add(listener);
  const document = shared;
  return {
    model,
    setText(text: string) {
      if (document.appliedText === text) return;
      document.appliedText = text;
      if (model.getValue(undefined, true) === text) return;
      const views = [...listeners].flatMap(item => item.view ? [item.view] : []);
      const states = views.map(view => view.saveViewState());
      document.applying = true;
      try { model.setValue(text); } finally { document.applying = false; }
      views.forEach((view, index) => view.restoreViewState(states[index]));
    },
    dispose() {
      listeners.delete(listener);
      if (listeners.size) return;
      document.scope.models.delete(options.path);
      document.dispose();
    },
  };
}
