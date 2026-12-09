/** Builds and displays a local project from browser-selected files. */

import { createEffect, createResource, createSignal, For, Match, onCleanup, onMount, Show, Switch } from "solid-js";
import { Button, Icon } from "../kit";
import { attachMonaco } from "../session/editor.ts";
import type { Translator } from "../i18n/index.ts";

/** Project identity and display name used by the workbench. */
export interface WorkbenchProject {
  id: string;
  name: string;
  path?: string;
}

/** Browser file and projected project-relative path. */
export interface ProjectFile {
  path: string;
  file: File;
}

interface FileDirectory {
  name: string;
  directories: FileDirectory[];
  files: ProjectFile[];
}

/** Local workspace with a directory tree and selected file inventory. */
export interface LocalProject extends WorkbenchProject {
  files: ProjectFile[];
  tree: FileDirectory;
}

/** Builds a project from browser file paths, when there are usable entries. */
export function readLocalProject(files: readonly File[], id: string): LocalProject | undefined {
  const first = files[0];
  if (!first) return;
  const name = first.webkitRelativePath.split("/")[0] || first.name;
  const project: LocalProject = { id, name, files: [], tree: { name, directories: [], files: [] } };
  const directories = new Map<string, FileDirectory>([["", project.tree]]);
  for (const file of files) {
    const segments = file.webkitRelativePath.split("/").filter(Boolean).slice(1);
    const path = segments.join("/") || file.name;
    const entry = { path, file };
    project.files.push(entry);
    let parent = project.tree;
    for (const [index, segment] of segments.slice(0, -1).entries()) {
      const key = segments.slice(0, index + 1).join("/");
      let directory = directories.get(key);
      if (!directory) {
        directory = { name: segment, directories: [], files: [] };
        parent.directories.push(directory);
        directories.set(key, directory);
      }
      parent = directory;
    }
    parent.files.push(entry);
  }
  for (const directory of directories.values()) {
    directory.directories.sort((a, b) => a.name.localeCompare(b.name));
    directory.files.sort((a, b) => a.path.localeCompare(b.path));
  }
  return project;
}

/** Renders the local directory tree and forwards file selection. */
export function FileTree(props: { directory: FileDirectory; active?: ProjectFile; onSelect: (file: ProjectFile) => void }) {
  return <ul class="wb-file-tree">
    <For each={props.directory.directories}>{directory =>
      <li><details><summary><Icon name="folder" size={15} /> {directory.name}</summary>
        <FileTree directory={directory} active={props.active} onSelect={props.onSelect} />
      </details></li>
    }</For>
    <For each={props.directory.files}>{entry =>
      <li><button type="button" class="wb-file" aria-current={props.active?.path === entry.path ? "true" : undefined}
        onClick={() => props.onSelect(entry)} title={entry.path}>
        <Icon name="code" size={15} /><span>{entry.file.name}</span>
      </button></li>
    }</For>
  </ul>;
}

const PREVIEW_LIMIT_BYTES = 1024 * 1024;

type ColorMode = "dark" | "light";

interface FilePreviewProps {
  entry?: ProjectFile;
  t: Translator;
  mode: ColorMode;
}

function MonacoPreview(props: { path: string; text: string; t: Translator; mode: ColorMode; onError: () => void }) {
  const [editor, setEditor] = createSignal<Awaited<ReturnType<typeof attachMonaco>>>();
  let host!: HTMLDivElement;
  onMount(() => {
    let active = true;
    void attachMonaco(host, { path: props.path, text: props.text, readOnly: true, themeMode: props.mode }).then(instance => {
      if (!active) {
        instance.dispose();
        return;
      }
      setEditor(instance);
      instance.focus();
    }, () => {
      if (active) props.onError();
    });
    onCleanup(() => {
      active = false;
      editor()?.dispose();
    });
  });
  createEffect(() => editor()?.setThemeMode(props.mode));
  return <div class="wb-monaco" aria-busy={!editor()}>
    <div ref={host} class="wb-monaco-surface" />
    <Show when={!editor()}><p class="wb-empty" role="status">{props.t("ide.editorLoading")}</p></Show>
  </div>;
}

function SelectedFile(props: FilePreviewProps & { entry: ProjectFile }) {
  const [editorOpen, setEditorOpen] = createSignal(false);
  const [editorFailed, setEditorFailed] = createSignal(false);
  const [preview] = createResource(async () => {
    if (props.entry.file.size > PREVIEW_LIMIT_BYTES) return { state: "unavailable" } as const;
    try {
      const text = await props.entry.file.text();
      return text.includes("\0") ? { state: "unavailable" } as const : { state: "ready" as const, text };
    } catch {
      return { state: "unavailable" } as const;
    }
  });
  const readable = () => {
    const result = preview();
    return result?.state === "ready" && result;
  };
  return <div class="wb-file-preview" aria-label={props.t("ide.preview")}>
    <div class="wb-file-path"><Icon name="code" size={14} /><span>{props.entry.path}</span>
      <Show when={readable()}>
        <Button variant="ghost" size="sm" onClick={() => { setEditorFailed(false); setEditorOpen(open => !open); }}>
          {props.t(editorOpen() ? "ide.editorReturn" : "ide.editorOpen")}
        </Button>
      </Show>
    </div>
    <Show when={editorFailed()}><p class="wb-empty" role="alert">{props.t("ide.editorUnavailable")}</p></Show>
    <Switch>
      <Match when={preview.loading}><p class="wb-empty" role="status">{props.t("ide.fileLoading")}</p></Match>
      <Match when={preview()?.state === "unavailable"}><p class="wb-empty">{props.t("ide.fileUnavailable")}</p></Match>
      <Match when={readable()}>{file => <Show when={editorOpen()} fallback={
        <Show when={file().text} fallback={<p class="wb-empty">{props.t("ide.fileEmpty")}</p>}>
          {text => <pre><code>{text()}</code></pre>}
        </Show>
      }>
        <MonacoPreview path={props.entry.path} text={file().text} mode={props.mode} t={props.t}
          onError={() => { setEditorOpen(false); setEditorFailed(true); }} />
      </Show>}</Match>
    </Switch>
  </div>;
}

/** Displays a selected project file with the appropriate preview. */
export function FilePreview(props: FilePreviewProps) {
  return <Show when={props.entry} keyed fallback={<p class="wb-empty">{props.t("ide.fileSelect")}</p>}>
    {entry => <SelectedFile entry={entry} t={props.t} mode={props.mode} />}
  </Show>;
}
