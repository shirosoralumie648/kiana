/** Displays the daemon-backed workspace file tree and file actions. */

import { createEffect, createMemo, createSignal, For, onCleanup, Show } from "solid-js";
import type { Accessor } from "solid-js";
import type { FileTreeNode, KianaDaemonClient } from "../api/kianaClient.ts";
import { Icon } from "../kit";
import type { Translator } from "../i18n/index.ts";

interface TreeProps {
  client: KianaDaemonClient;
  spaceId: Accessor<string | undefined>;
  connected: Accessor<boolean>;
  revision: Accessor<number>;
  activeFile: Accessor<string | undefined>;
  openFile: (path: string) => void;
  t: Translator;
}

const name = (path: string) => path.split("/").at(-1) ?? path;
type TreeCache = Record<string, readonly FileTreeNode[]>;

/** Renders workspace paths with navigation and file operations. */
export function LiveFileTree(props: TreeProps) {
  const [expanded, setExpanded] = createSignal<Record<string, readonly string[]>>({});
  const [cached, setCached] = createSignal<TreeCache>({});
  const currentExpanded = createMemo(() => expanded()[props.spaceId() ?? ""] ?? []);

  function toggle(path: string) {
    const spaceId = props.spaceId();
    if (!spaceId) return;
    setExpanded(old => {
      const paths = old[spaceId] ?? [];
      return { ...old, [spaceId]: paths.includes(path) ? paths.filter(item => item !== path) : [...paths, path] };
    });
  }

  return <TreeLevel {...props} path="" expanded={currentExpanded} toggle={toggle} cached={cached}
    cacheEntries={(key, entries) => setCached(cache => ({ ...cache, [key]: entries }))} />;
}

function TreeLevel(props: TreeProps & {
  path: string;
  expanded: Accessor<readonly string[]>;
  toggle: (path: string) => void;
  cached: Accessor<TreeCache>;
  cacheEntries: (key: string, entries: readonly FileTreeNode[]) => void;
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
            <Show when={open()}><TreeLevel {...props} path={path} /></Show>
          </Show>
        </li>;
      }}</For>
    </ul>
  </>;
}
