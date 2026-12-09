/** Displays the daemon-backed workspace file tree and file actions. */

import { createEffect, createMemo, createSignal, For, on, onCleanup, Show } from "solid-js";
import type { Accessor } from "solid-js";
import { DaemonError } from "../api/kianaClient.ts";
import type { FileOpRequest, FileTreeNode, KianaDaemonClient } from "../api/kianaClient.ts";
import { Button, Dialog, Icon } from "../kit/index.ts";
import type { Translator } from "../i18n/index.ts";

interface TreeProps {
  client: KianaDaemonClient;
  spaceId: Accessor<string | undefined>;
  connected: Accessor<boolean>;
  writable: Accessor<boolean>;
  revision: Accessor<number>;
  activeFile: Accessor<string | undefined>;
  openFile: (path: string) => void;
  t: Translator;
}

const name = (path: string) => path.split("/").at(-1) ?? path;
type TreeCache = Record<string, readonly FileTreeNode[]>;
type FileAction = { op: FileOpRequest["op"]; path: string };
const actionLabels = {
  create: "ide.files.create", mkdir: "ide.files.mkdir", rename: "ide.files.rename", delete: "ide.files.delete",
} as const;

/** Renders workspace paths with navigation and file operations. */
export function LiveFileTree(props: TreeProps) {
  const [expanded, setExpanded] = createSignal<Record<string, readonly string[]>>({});
  const [cached, setCached] = createSignal<TreeCache>({});
  const [change, setChange] = createSignal(0);
  const [action, setAction] = createSignal<FileAction>();
  const [destination, setDestination] = createSignal("");
  const [pending, setPending] = createSignal(false);
  const [error, setError] = createSignal<string>();
  const currentExpanded = createMemo(() => expanded()[props.spaceId() ?? ""] ?? []);
  const revision = () => props.revision() + change();
  const canWrite = () => Boolean(props.spaceId()) && props.connected() && props.writable() && !pending();
  let scope = 0;
  createEffect(on(props.spaceId, () => {
    scope++;
    setAction(undefined);
    setPending(false);
    setError(undefined);
  }, { defer: true }));
  onCleanup(() => { scope++; });

  function toggle(path: string) {
    const spaceId = props.spaceId();
    if (!spaceId) return;
    setExpanded(old => {
      const paths = old[spaceId] ?? [];
      return { ...old, [spaceId]: paths.includes(path) ? paths.filter(item => item !== path) : [...paths, path] };
    });
  }

  function prompt(op: FileAction["op"], path = "") {
    if (!canWrite()) return;
    setDestination(op === "rename" ? path : "");
    setError(undefined);
    setAction({ op, path });
  }

  async function apply() {
    const space = props.spaceId();
    const selected = action();
    if (!space || !selected || !canWrite()) return;
    const path = destination().trim();
    if (selected.op !== "delete" && !path) return;
    const activeScope = scope;
    const operation: FileOpRequest = selected.op === "rename" ? { ...selected, op: "rename", to_path: path }
      : selected.op === "delete" ? { op: "delete", path: selected.path }
      : { op: selected.op, path };
    setPending(true);
    setError(undefined);
    try {
      if (!(await props.client.fileOp(space, operation)).ok) throw new Error("Invalid file operation response");
      if (activeScope === scope) {
        setChange(value => value + 1);
        setAction(undefined);
      }
    } catch (failure) {
      if (activeScope === scope) setError(failure instanceof DaemonError ? failure.code : "—");
    } finally {
      if (activeScope === scope) setPending(false);
    }
  }

  return <>
    <Show when={props.writable()}><div class="live-maintenance-actions">
      <Button type="button" variant="secondary" size="sm" disabled={!canWrite()} onClick={() => prompt("create")}>{props.t(actionLabels.create)}</Button>
      <Button type="button" variant="secondary" size="sm" disabled={!canWrite()} onClick={() => prompt("mkdir")}>{props.t(actionLabels.mkdir)}</Button>
    </div></Show>
    <TreeLevel {...props} revision={revision} path="" expanded={currentExpanded} toggle={toggle} cached={cached}
      cacheEntries={(key, entries) => setCached(cache => ({ ...cache, [key]: entries }))}
      actionsDisabled={() => !canWrite()} prompt={prompt} />
    <Dialog open={Boolean(action())} onOpenChange={open => { if (!open && !pending()) setAction(undefined); }}
      title={props.t(actionLabels[action()?.op ?? "create"])} closeLabel={props.t("app.dismiss")}>
      <form onSubmit={event => { event.preventDefault(); void apply(); }}>
        <Show when={action()?.op === "delete"} fallback={
          <label>{props.t("ide.files.path")}<input required value={destination()} disabled={pending()}
            onInput={event => setDestination(event.currentTarget.value)} /></label>
        }><p>{props.t("ide.files.confirm_delete", [action()?.path ?? ""])}</p></Show>
        <Show when={error()}>{code => <p role="alert">{props.t("ide.files.failed", [code()])}</p>}</Show>
        <Button type="submit" variant="primary" disabled={!canWrite() || (action()?.op !== "delete" && !destination().trim())}>
          {props.t(actionLabels[action()?.op ?? "create"])}
        </Button>
      </form>
    </Dialog>
  </>;
}

function TreeLevel(props: TreeProps & {
  path: string;
  expanded: Accessor<readonly string[]>;
  toggle: (path: string) => void;
  cached: Accessor<TreeCache>;
  cacheEntries: (key: string, entries: readonly FileTreeNode[]) => void;
  actionsDisabled: Accessor<boolean>;
  prompt: (op: FileAction["op"], path: string) => void;
}) {
  const [failed, setFailed] = createSignal(false);
  const key = createMemo(() => JSON.stringify([props.spaceId(), props.path]));
  const nodes = createMemo(() => props.cached()[key()]);
  const entries = createMemo(() => new Map(nodes()?.map(entry => [entry.path, entry])));
  createEffect(() => {
    const spaceId = props.spaceId();
    const currentKey = key();
    props.revision();
    if (!spaceId || !props.connected()) return;
    let active = true;
    onCleanup(() => { active = false; });
    setFailed(false);
    void props.client.tree(spaceId, { path: props.path, depth: 1 }).then(entries => {
      if (active) props.cacheEntries(currentKey, entries);
    }, () => { if (active) setFailed(true); });
  });

  return <>
    <Show when={props.connected() && failed()}><p class="wb-empty" role="status">{props.t("ide.live.tree_failed")}</p></Show>
    <Show when={!props.path && nodes()?.length === 0}><p class="wb-empty">{props.t("ide.panelEmpty")}</p></Show>
    <ul class="wb-file-tree live-file-tree">
      <For each={(nodes() ?? []).map(entry => entry.path)}>{path => {
        const entry = () => entries().get(path);
        const open = createMemo(() => props.expanded().includes(path));
        return <li>
          <div class="live-file-row">
            <Show when={entry()?.kind === "directory"} fallback={
              <button type="button" class="wb-file live-file-button" title={path} aria-label={name(path)}
                aria-current={props.activeFile() === path ? "true" : undefined} onClick={() => props.openFile(path)}>
                <Icon name="code" size={15} /><span>{name(path)}</span>
                <Show when={entry()?.git_status}>{status => <small class="live-git-status" title={status()}>{status()}</small>}</Show>
              </button>
            }>
              <button type="button" class="wb-file live-file-button" title={path}
                aria-expanded={open()} onClick={() => props.toggle(path)}>
                <Icon name={open() ? "chevron" : "chevron-right"} size={12} />
                <Icon name="folder" size={14} /><span>{name(path)}</span>
              </button>
            </Show>
            <Show when={props.writable()}>
              <Button type="button" variant="ghost" size="sm" disabled={props.actionsDisabled()}
                aria-label={props.t("ide.files.rename_item", [path])} onClick={() => props.prompt("rename", path)}>{props.t(actionLabels.rename)}</Button>
              <Button type="button" variant="ghost" size="sm" disabled={props.actionsDisabled()}
                aria-label={props.t("ide.files.delete_item", [path])} onClick={() => props.prompt("delete", path)}>{props.t(actionLabels.delete)}</Button>
            </Show>
          </div>
          <Show when={entry()?.kind === "directory" && open()}><TreeLevel {...props} path={path} /></Show>
        </li>;
      }}</For>
    </ul>
  </>;
}
