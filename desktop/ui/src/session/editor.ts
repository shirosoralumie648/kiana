export interface EditorDocument {
  readonly path: string;
  readonly text: string;
  readonly language?: string;
  readonly readOnly?: boolean;
  readonly themeMode?: "dark" | "light";
  readonly onChange?: (text: string) => void;
}

let nextModel = 0;

export async function attachMonaco(container: HTMLElement, document: EditorDocument) {
  const [{ editor, Uri }, { default: EditorWorker }] = await Promise.all([
    import("monaco-editor/editor/editor.api.js"),
    import("monaco-editor/editor/editor.worker.js?worker"),
  ]);
  if (!globalThis.MonacoEnvironment) globalThis.MonacoEnvironment = { getWorker: () => new EditorWorker() };
  const uri = Uri.from({ scheme: "inmemory", path: `/preview/${++nextModel}/${document.path}` });
  const model = editor.createModel(document.text, document.language, uri);
  try {
    const readOnly = document.readOnly ?? true;
    const view = editor.create(container, {
      model, automaticLayout: true, readOnly, domReadOnly: readOnly, editContext: !readOnly,
      ariaLabel: document.path, minimap: { enabled: false },
      theme: document.themeMode === "light" ? "vs" : "vs-dark",
    });
    let applyingText = false;
    const changes = model.onDidChangeContent(() => {
      if (!applyingText) document.onChange?.(model.getValue());
    });
    return {
      focus: () => view.focus(),
      setThemeMode: (mode: "dark" | "light") => editor.setTheme(mode === "dark" ? "vs-dark" : "vs"),
      setReadOnly: (value: boolean) => view.updateOptions({ readOnly: value, domReadOnly: value }),
      setText(text: string) {
        if (model.getValue() === text) return;
        applyingText = true;
        try { model.setValue(text); } finally { applyingText = false; }
      },
      revealLine: (line: number) => view.revealLineInCenter(line),
      dispose() { changes.dispose(); view.dispose(); model.dispose(); },
    };
  } catch (error) {
    model.dispose();
    throw error;
  }
}
