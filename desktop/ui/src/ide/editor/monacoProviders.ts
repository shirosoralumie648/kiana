/** Adapts Kiana language server features to Monaco providers and diagnostics. */

import type { CancellationToken, editor, IPosition, IRange, languages, Uri } from "monaco-editor";
import type {
  LspBridge, LspCodeAction, LspCompletionItem, LspDiagnostic, LspDocumentSymbol, LspHover, LspPosition, LspRange,
  LspTextEdit, LspWorkspaceEdit,
} from "../../api/lspBridge.ts";
import type { Monaco } from "./monacoRuntime.ts";

/** URI scheme for Monaco models owned by the Kiana editor. */
export const editorModelScheme = "kiana-editor";

interface SharedDocument {
  readonly path: string;
  readonly bridge: LspBridge;
  resource(uri: string): Uri | undefined;
  versions(): ReadonlyMap<string, { model: editor.ITextModel; version: number }>;
  openEditTargets(paths: readonly string[], signal: AbortSignal): Promise<void>;
  t(key: string): string;
}

/** Converts a Monaco position to zero-based LSP coordinates. */
export function toLspPosition(position: IPosition): LspPosition {
  return { line: position.lineNumber - 1, character: position.column - 1 };
}

/** Converts a Monaco range to zero-based LSP coordinates. */
export function toLspRange(range: IRange): LspRange {
  return {
    start: { line: range.startLineNumber - 1, character: range.startColumn - 1 },
    end: { line: range.endLineNumber - 1, character: range.endColumn - 1 },
  };
}

/** Converts an LSP range to one-based Monaco coordinates. */
export function toMonacoRange(range: LspRange): IRange {
  return {
    startLineNumber: range.start.line + 1, startColumn: range.start.character + 1,
    endLineNumber: range.end.line + 1, endColumn: range.end.character + 1,
  };
}

/** Converts an LSP diagnostic into a Monaco editor marker. */
export function diagnosticMarker(monaco: Monaco, diagnostic: LspDiagnostic): editor.IMarkerData {
  const severity = monaco.MarkerSeverity;
  const byLevel = [severity.Error, severity.Warning, severity.Info, severity.Hint];
  return {
    ...toMonacoRange(diagnostic.range),
    severity: byLevel[(diagnostic.severity ?? 1) - 1] ?? severity.Error,
    message: diagnostic.message, source: diagnostic.source,
    code: diagnostic.code === undefined ? undefined : String(diagnostic.code),
  };
}

function hoverValue(part: string | { language: string; value: string }): string {
  if (typeof part === "string") return part;
  let backticks = 2;
  for (const match of part.value.matchAll(/`+/g)) backticks = Math.max(backticks, match[0].length);
  const fence = "`".repeat(backticks + 1);
  const language = /^[\w+.-]+$/.test(part.language) ? part.language : "";
  return `${fence}${language}\n${part.value}\n${fence}`;
}

function monacoHover(hover: LspHover): languages.Hover {
  return { contents: hover.contents.map(part => ({ value: hoverValue(part) })),
    range: hover.range && toMonacoRange(hover.range) };
}

function monacoSymbol(symbol: LspDocumentSymbol): languages.DocumentSymbol {
  // LSP SymbolKind starts at 1. Monaco starts at 0 in the same order.
  const kind = symbol.kind >= 1 && symbol.kind <= 26 ? symbol.kind - 1 : 0;
  return {
    name: symbol.name, detail: symbol.detail ?? "", kind,
    tags: symbol.deprecated || symbol.tags?.includes(1) ? [1] : [],
    range: toMonacoRange(symbol.range),
    selectionRange: toMonacoRange(symbol.selectionRange ?? symbol.range),
    children: symbol.children?.map(monacoSymbol),
  };
}

function monacoCompletion(monaco: Monaco, item: LspCompletionItem, fallback: IRange): languages.CompletionItem {
  const kind = monaco.languages.CompletionItemKind;
  const kinds = [kind.Text, kind.Method, kind.Function, kind.Constructor, kind.Field, kind.Variable,
    kind.Class, kind.Interface, kind.Module, kind.Property, kind.Unit, kind.Value, kind.Enum, kind.Keyword,
    kind.Snippet, kind.Color, kind.File, kind.Reference, kind.Folder, kind.EnumMember, kind.Constant,
    kind.Struct, kind.Event, kind.Operator, kind.TypeParameter];
  const edit = item.textEdit;
  const range = !edit ? fallback : "range" in edit ? toMonacoRange(edit.range)
    : { insert: toMonacoRange(edit.insert), replace: toMonacoRange(edit.replace) };
  const mode = monaco.languages.CompletionItemInsertTextRule;
  const documentation = item.documentation;
  return {
    label: item.labelDetails ? { label: item.label, ...item.labelDetails } : item.label,
    kind: kinds[(item.kind ?? 1) - 1] ?? kind.Text,
    tags: item.deprecated || item.tags?.includes(1) ? [monaco.languages.CompletionItemTag.Deprecated] : undefined,
    detail: item.detail,
    documentation: typeof documentation === "string" ? documentation
      : documentation?.kind === "markdown" ? { value: documentation.value } : documentation?.value,
    sortText: item.sortText, filterText: item.filterText, preselect: item.preselect,
    insertText: edit?.newText ?? item.insertText ?? item.label,
    insertTextRules: (item.insertTextFormat === 2 ? mode.InsertAsSnippet : mode.None)
      | (item.insertTextMode === 1 ? mode.KeepWhitespace : mode.None),
    range, commitCharacters: item.commitCharacters,
    additionalTextEdits: item.additionalTextEdits?.map(edit => ({ range: toMonacoRange(edit.range), text: edit.newText })),
  };
}

async function workspaceEdit(monaco: Monaco, document: SharedDocument, edit: LspWorkspaceEdit,
  versions: ReturnType<SharedDocument["versions"]>, signal: AbortSignal): Promise<languages.WorkspaceEdit> {
  const entries: [string, LspTextEdit[]][] = Object.entries(edit.changes ?? {});
  for (const change of edit.documentChanges ?? []) {
    if (!("textDocument" in change)) throw new Error(document.t("ide.editor.file_operation_required"));
    entries.push([change.textDocument.uri, change.edits]);
  }
  const editsByDocument = entries.filter(([, edits]) => edits.length > 0).map(([uri, edits]) => {
    const resource = document.resource(uri);
    if (!resource) throw new Error(document.t("ide.editor.edit_outside_workspace"));
    return { resource, path: resource.path.slice(1), edits };
  });
  await document.openEditTargets([...new Set(editsByDocument.map(({ path }) => path))], signal);
  signal.throwIfAborted();
  const edits = editsByDocument.flatMap(({ resource, path, edits }) => {
    const model = monaco.editor.getModel(resource);
    const previous = versions.get(path);
    if (!model || (previous && (previous.model !== model || previous.version !== model.getVersionId()))) {
      throw new Error(document.t("ide.editor.edit_stale"));
    }
    return edits.map(edit => {
      const range = toMonacoRange(edit.range);
      if (!monaco.Range.equalsRange(model.validateRange(range), range)) throw new Error(document.t("ide.editor.edit_invalid_range"));
      return { resource, versionId: model.getVersionId(), textEdit: { range, text: edit.newText } };
    });
  });
  return { edits };
}

/** Registers Monaco language providers for models with an associated Kiana document. */
export function registerSharedLspProviders(monaco: Monaco, lookup: (model: editor.ITextModel) => SharedDocument | undefined) {
  const selector = { scheme: editorModelScheme };

  async function query<T>(model: editor.ITextModel, token: CancellationToken,
    request: (document: SharedDocument, signal: AbortSignal) => Promise<T>): Promise<T | undefined> {
    const owner = lookup(model);
    if (!owner || token.isCancellationRequested) return;
    const abort = new AbortController();
    const cancel = () => abort.abort();
    const subscriptions = [token.onCancellationRequested(cancel), model.onDidChangeContent(cancel), model.onWillDispose(cancel)];
    const version = model.getVersionId();
    try {
      const result = await request(owner, abort.signal);
      if (!token.isCancellationRequested && !model.isDisposed() && model.getVersionId() === version) return result;
    } catch {
      // An untrusted, offline, or unconfigured server leaves the editor available for local editing.
    } finally {
      subscriptions.forEach(subscription => subscription.dispose());
    }
  }

  const locations = (model: editor.ITextModel, position: IPosition, token: CancellationToken,
    method: "definition" | "typeDefinition" | "implementation" | "references", includeDeclaration = false) =>
    query(model, token, async (document, signal) => {
      const point = toLspPosition(position);
      const { bridge, path } = document;
      const matches = method === "references" ? await bridge.references(path, point, includeDeclaration, signal)
        : await bridge[method](path, point, signal);
      return (matches ?? []).flatMap(match => {
        const uri = document.resource(match.uri);
        return uri ? [{ uri, range: toMonacoRange(match.range) }] : [];
      });
    });

  monaco.languages.registerHoverProvider(selector, {
    provideHover: (model, position, token) => query(model, token, async ({ bridge, path }, signal) => {
      const hover = await bridge.hover(path, toLspPosition(position), signal);
      return hover ? monacoHover(hover) : undefined;
    }),
  });
  monaco.languages.registerDefinitionProvider(selector, {
    provideDefinition: (model, position, token) => locations(model, position, token, "definition"),
  });
  monaco.languages.registerTypeDefinitionProvider(selector, {
    provideTypeDefinition: (model, position, token) => locations(model, position, token, "typeDefinition"),
  });
  monaco.languages.registerImplementationProvider(selector, {
    provideImplementation: (model, position, token) => locations(model, position, token, "implementation"),
  });
  monaco.languages.registerReferenceProvider(selector, {
    provideReferences: (model, position, context, token) => locations(model, position, token, "references", context.includeDeclaration),
  });
  monaco.languages.registerDocumentSymbolProvider(selector, {
    displayName: "Kiana",
    provideDocumentSymbols: (model, token) => query(model, token, async ({ bridge, path }, signal) =>
      (await bridge.documentSymbols(path, signal)).map(monacoSymbol)),
  });
  registerCompletion(monaco, selector, query);
  registerRefactors(monaco, selector, query);
}

type Query = <T>(model: editor.ITextModel, token: CancellationToken,
  request: (document: SharedDocument, signal: AbortSignal) => Promise<T>) => Promise<T | undefined>;

function registerCompletion(monaco: Monaco, selector: languages.LanguageSelector, query: Query) {
  const completionItems = new WeakMap<languages.CompletionItem, {
    model: editor.ITextModel; version: number; item: LspCompletionItem; fallback: IRange;
  }>();
  monaco.languages.registerCompletionItemProvider(selector, {
    triggerCharacters: [".", ":", ">", "\"", "'", "/"],
    provideCompletionItems: (model, position, context, token) => query(model, token, async ({ bridge, path }, signal) => {
      const version = model.getVersionId();
      const word = model.getWordUntilPosition(position);
      const fallback = new monaco.Range(position.lineNumber, word.startColumn, position.lineNumber, word.endColumn);
      const matches = await bridge.completion(path, toLspPosition(position), {
        triggerKind: context.triggerKind + 1, triggerCharacter: context.triggerCharacter,
      }, signal);
      const list = Array.isArray(matches) ? { items: matches } : matches;
      const suggestions = (list?.items ?? []).map(item => {
        const completion = monacoCompletion(monaco, item, fallback);
        completionItems.set(completion, { model, version, item, fallback });
        return completion;
      });
      return { suggestions, incomplete: list && "isIncomplete" in list ? list.isIncomplete : false };
    }),
    resolveCompletionItem: (item, token) => {
      const original = completionItems.get(item);
      if (!original || original.model.isDisposed() || original.version !== original.model.getVersionId()) return item;
      return query(original.model, token, async ({ bridge, path }, signal) => {
        const resolved = await bridge.resolveCompletion(path, original.item, signal);
        return monacoCompletion(monaco, { ...original.item, ...resolved }, original.fallback);
      });
    },
  });
}

function registerRefactors(monaco: Monaco, selector: languages.LanguageSelector, query: Query) {
  monaco.languages.registerRenameProvider(selector, {
    resolveRenameLocation: (model, position, token) => query(model, token, async ({ bridge, path, t }, signal) => {
      const result = await bridge.prepareRename(path, toLspPosition(position), signal).catch(error => {
        if (signal.aborted || error?.code !== "E_LSP_METHOD_UNSUPPORTED") throw error;
        return { defaultBehavior: true } as const;
      });
      if (result && "range" in result) return { range: toMonacoRange(result.range), text: result.placeholder };
      if (result && "start" in result) {
        const range = toMonacoRange(result);
        return { range, text: model.getValueInRange(range) };
      }
      if (result?.defaultBehavior) return;
      return { range: new monaco.Range(position.lineNumber, position.column, position.lineNumber, position.column),
        text: "", rejectReason: t("ide.editor.rename_unavailable") };
    }),
    provideRenameEdits: (model, position, newName, token) => query(model, token, async (document, signal) => {
      const versions = document.versions();
      try {
        const edit = await document.bridge.rename(document.path, toLspPosition(position), newName, signal);
        return edit ? await workspaceEdit(monaco, document, edit, versions, signal) : { edits: [] };
      } catch (error) {
        if (signal.aborted) throw error;
        return { edits: [], rejectReason: error instanceof Error ? error.message : document.t("ide.editor.rename_failed") };
      }
    }),
  });
  const codeActions = new WeakMap<languages.CodeAction, {
    model: editor.ITextModel; version: number; action: LspCodeAction; versions: ReturnType<SharedDocument["versions"]>;
  }>();
  monaco.languages.registerCodeActionProvider(selector, {
    provideCodeActions: (model, range, context, token) => query(model, token, async (document, signal) => {
      const { bridge, path } = document;
      const version = model.getVersionId();
      const versions = document.versions();
      const diagnostics = bridge.diagnosticsForPath(path).filter(item =>
        monaco.Range.areIntersectingOrTouching(range, toMonacoRange(item.range)));
      const actions = (await bridge.codeActions(path, toLspRange(range), {
        diagnostics, only: context.only ? [context.only] : undefined, triggerKind: context.trigger,
      }, signal) ?? []).filter(action => action.edit || action.data !== undefined || action.disabled)
        .map(action => {
          const item = { title: action.title, kind: action.kind, isPreferred: action.isPreferred,
            diagnostics: action.diagnostics?.map(item => diagnosticMarker(monaco, item)), disabled: action.disabled?.reason };
          codeActions.set(item, { model, version, action, versions });
          return item;
        });
      return { actions, dispose() {} };
    }),
    resolveCodeAction: (item, token) => {
      const original = codeActions.get(item);
      if (!original || original.model.isDisposed() || original.version !== original.model.getVersionId()) return;
      return query(original.model, token, async (document, signal) => {
        const { action, versions } = original;
        const edit = action.edit ?? (await document.bridge.resolveCodeAction(document.path, action, signal)).edit;
        if (edit) return { ...item, edit: await workspaceEdit(monaco, document, edit, versions, signal) };
      });
    },
  });
}
