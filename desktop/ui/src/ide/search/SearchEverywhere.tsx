/** Fuzzy quick search across files, symbols, Works, actions, and settings. */

import fuzzysort from "fuzzysort";
import type { Result as FuzzyResult } from "fuzzysort";
import { createEffect, createMemo, createSignal, createUniqueId, For, on, onCleanup, Show, untrack } from "solid-js";
import type { JSX } from "solid-js";
import type { FileTreeNode, SpaceInfo } from "../../api/kianaWire.ts";
import { Dialog, Icon } from "../../kit/index.ts";
import type { Translator } from "../../i18n/index.ts";
import { ideSpaceRoute, requestIde } from "./ideTransport.ts";
import type { IdeTransport } from "./ideTransport.ts";
import { searchLabels } from "./searchLabels.ts";
import { searchWorkspaceSymbols } from "./searchRequests.ts";
import type { WorkspaceSymbolHit } from "./searchRequests.ts";
import "./search.css";

/** Tabs available in the quick search dialog. */
export const SEARCH_TABS = ["All", "Files", "Symbols", "Works", "Actions", "Settings"] as const;
/** Selected quick search filter. */
export type SearchTab = typeof SEARCH_TABS[number];
/** Category of a searchable entry. */
export type SearchCategory = Exclude<SearchTab, "All">;
/** Quick search result and its possible action or file location. */
export interface SearchEntry {
  id: string;
  label: string;
  detail?: string;
  category: SearchCategory;
  onSelect: () => void;
}

/** Callback opening a workspace file at an optional position. */
export type OpenSearchFile = (path: string, line?: number, column?: number) => void;

interface SearchEverywhereProps {
  open: boolean;
  onOpenChange(open: boolean): void;
  entries: readonly SearchEntry[];
  t: Translator;
  locale?: string;
  initialCategory?: SearchTab;
  space?: Pick<SpaceInfo, "space_id" | "root_path" | "trusted">;
  connected?: boolean;
  revision?: number;
  activePath?: string;
  onOpenFile?: OpenSearchFile;
  transport?: IdeTransport;
}

interface SearchResult {
  entry: SearchEntry;
  label?: FuzzyResult;
  detail?: FuzzyResult;
}

const RECENT_STORAGE_KEY = "kiana.search.recent";
const RESULT_LIMIT = 24;
const RECENT_LIMIT = 40;
const categoryOrder = { Actions: 0, Works: 1, Settings: 2, Files: 3, Symbols: 4 };
const entryKey = (entry: SearchEntry) => `${entry.category}:${entry.id}`;

function initialRecents(): readonly string[] {
  try {
    const stored: unknown = JSON.parse(localStorage.getItem(RECENT_STORAGE_KEY) ?? "[]");
    return Array.isArray(stored) ? stored.filter((item): item is string => typeof item === "string").slice(0, RECENT_LIMIT) : [];
  } catch {
    return [];
  }
}

/** Ranks search candidates using their category and the fuzzy query. */
export function rankSearchEntries(entries: readonly SearchEntry[], category: SearchTab, query: string,
  recent: readonly string[] = []): SearchResult[] {
  const eligible = [...new Map(entries.filter(entry => category === "All" || category === entry.category)
    .map(entry => [entryKey(entry), entry])).values()];
  const order = new Map(recent.map((key, index) => [key, index]));
  const recentRank = (entry: SearchEntry) => order.get(entryKey(entry)) ?? Infinity;
  if (!query.trim()) {
    return eligible.sort((a, b) => recentRank(a) - recentRank(b) || categoryOrder[a.category] - categoryOrder[b.category])
      .slice(0, RESULT_LIMIT).map(entry => ({ entry }));
  }
  const keys = ["label", "detail"];
  const visited = eligible.filter(entry => order.has(entryKey(entry)));
  const other = eligible.filter(entry => !order.has(entryKey(entry)));
  const recentMatches = fuzzysort.go(query.trim(), visited, { keys, threshold: 0, limit: 0 })
    .toSorted((a, b) => recentRank(a.obj) - recentRank(b.obj));
  const otherMatches = recentMatches.length < RESULT_LIMIT
    ? fuzzysort.go(query.trim(), other, { keys, threshold: 0, limit: RESULT_LIMIT - recentMatches.length }) : [];
  return [...recentMatches, ...otherMatches].slice(0, RESULT_LIMIT)
    .map(result => ({ entry: result.obj, label: result[0], detail: result[1] }));
}

function filePaths(files: readonly FileTreeNode[]): string[] {
  return files.flatMap(node => node.kind === "file" ? [node.path] : node.children ? filePaths(node.children) : []);
}

function Highlight(props: { result?: FuzzyResult; text: string }): JSX.Element {
  return <Show when={props.result} fallback={props.text}>
    {result => result().highlight<JSX.Element>((text) => <mark>{text}</mark>)}
  </Show>;
}

/** Renders quick search and dispatches the selected result. */
export function SearchEverywhere(props: SearchEverywhereProps) {
  const [query, setQuery] = createSignal("");
  const [category, setCategory] = createSignal<SearchTab>("All");
  const [index, setIndex] = createSignal(0);
  const [recent, setRecent] = createSignal(initialRecents());
  const [files, setFiles] = createSignal<{ space: string; revision: number | undefined; transport: IdeTransport; paths: readonly string[] }>();
  const [fileState, setFileState] = createSignal<"loading" | "error">();
  const [symbols, setSymbols] = createSignal<readonly WorkspaceSymbolHit[]>([]);
  const [symbolState, setSymbolState] = createSignal<"loading" | "error" | "needs-file">();
  const listId = createUniqueId();
  const transport = () => props.transport ?? requestIde;
  const labels = () => searchLabels(props.locale);
  const spaceId = () => props.space?.space_id;
  const connected = () => props.connected !== false;
  const paths = () => files()?.space === spaceId() ? files()?.paths : undefined;
  const filePath = () => props.activePath || paths()?.find(path => /\.(?:rs|[cm]?[jt]sx?|py|go|cpp|c|cs|java|rb|php|swift|kt|zig|vue|svelte|lua|sh)$/i.test(path));
  const canSearchSymbols = () => category() === "All" || category() === "Symbols";
  const canSearchFiles = () => category() === "All" || category() === "Files";
  let input: HTMLInputElement | undefined;

  createEffect(on([() => props.open, () => props.initialCategory], ([open, start]) => {
    setCategory(open ? start ?? "All" : "All");
    setIndex(0);
    if (!open) setQuery("");
  }));

  createEffect(() => {
    const space = spaceId();
    const call = transport();
    const open = props.open;
    const revision = props.revision;
    if (!space || !open || !connected()) {
      setFileState(undefined);
      return;
    }
    const cached = untrack(files);
    if (cached && cached.space === space && cached.revision === revision && cached.transport === call) {
      setFileState(undefined);
      return;
    }
    setFileState("loading");
    const controller = new AbortController();
    onCleanup(() => controller.abort());
    void call<readonly FileTreeNode[]>(ideSpaceRoute(space, "tree", { depth: 32 }), { signal: controller.signal })
      .then(result => {
        if (!controller.signal.aborted) {
          setFiles({ space, revision, transport: call, paths: filePaths(result) });
          setFileState(undefined);
        }
      }, () => { if (!controller.signal.aborted) setFileState("error"); });
  });

  createEffect(() => {
    const space = props.space;
    const terms = query().trim();
    const path = filePath();
    const call = transport();
    setSymbols([]);
    setSymbolState(undefined);
    if (!props.open || !canSearchSymbols() || !terms || !space || !connected()) return;
    if (!space.trusted) {
      setSymbolState("error");
      return;
    }
    if (!path) {
      if (fileState() !== "loading") setSymbolState("needs-file");
      return;
    }
    const controller = new AbortController();
    setSymbolState("loading");
    const timer = window.setTimeout(() => {
      void searchWorkspaceSymbols(call, space.space_id, space.root_path, path, terms, controller.signal)
        .then(result => {
          if (!controller.signal.aborted) {
            setSymbols(result);
            setSymbolState(undefined);
          }
        }, () => { if (!controller.signal.aborted) setSymbolState("error"); });
    }, 150);
    onCleanup(() => { window.clearTimeout(timer); controller.abort(); });
  });

  const entries = createMemo<readonly SearchEntry[]>(() => {
    const space = spaceId();
    const openFile = props.onOpenFile;
    if (!space || !openFile) return props.entries;
    return [...props.entries, ...(paths() ?? []).map(path => ({
      id: `${space}:${path}`, category: "Files" as const, label: path.split("/").at(-1) ?? path, detail: path,
      onSelect: () => openFile(path),
    })), ...symbols().map(({ name, path, line, column }) => ({
      id: `${space}:${path}:${line ?? ""}:${column ?? ""}:${name}`, category: "Symbols" as const, label: name,
      detail: line === undefined ? path : `${path}:${line}`, onSelect: () => openFile(path, line, column),
    }))];
  });
  const results = createMemo(() => props.open ? rankSearchEntries(entries(), category(), query(), recent()) : []);
  const selected = () => Math.min(index(), results().length - 1);

  function choose(entry: SearchEntry) {
    const key = entryKey(entry);
    const updated = [key, ...recent().filter(previous => previous !== key)].slice(0, RECENT_LIMIT);
    setRecent(updated);
    try { localStorage.setItem(RECENT_STORAGE_KEY, JSON.stringify(updated)); } catch { /* Storage can be unavailable. */ }
    entry.onSelect();
    props.onOpenChange(false);
  }

  function searchKey(event: KeyboardEvent) {
    if (event.isComposing || !results().length) return;
    if (event.key === "Enter") {
      event.preventDefault();
      const result = results()[selected()];
      if (result) choose(result.entry);
    }
    if (event.key !== "ArrowUp" && event.key !== "ArrowDown") return;
    event.preventDefault();
    const direction = event.key === "ArrowDown" ? 1 : -1;
    const next = (selected() + direction + results().length) % results().length;
    setIndex(next);
    document.getElementById(`${listId}-${next}`)?.scrollIntoView?.({ block: "nearest" });
  }

  const busy = () => canSearchFiles() && fileState() === "loading" || canSearchSymbols() && symbolState() === "loading";

  return <Dialog open={props.open} onOpenChange={props.onOpenChange} title={props.t("ide.search")} closeLabel={props.t("ide.close")}
    class="u2-search-dialog" onOpenAutoFocus={event => { event.preventDefault(); input?.focus(); }}>
    <div class="wb-search u2-search">
      <div class="wb-search-input">
        <Icon name="search" size={17} />
        <input ref={input} value={query()} role="combobox" aria-label={props.t("ide.search")} aria-autocomplete="list"
          aria-expanded="true" aria-controls={listId} aria-activedescendant={results().length ? `${listId}-${selected()}` : undefined}
          placeholder={props.t("ide.searchHint")} onKeyDown={searchKey}
          onInput={event => { setQuery(event.currentTarget.value); setIndex(0); }} />
      </div>
      <div class="wb-search-categories" role="group" aria-label={props.t("ide.search")}>
        <For each={SEARCH_TABS}>{tab => <button type="button" aria-pressed={category() === tab}
          onClick={() => { setCategory(tab); setIndex(0); input?.focus(); }}>{props.t(`ide.search${tab}`)}</button>}</For>
      </div>
      <ul id={listId} role="listbox" aria-label={props.t("ide.search")} aria-busy={busy()} class="wb-search-results">
        <For each={results()}>{(result, i) => <li id={`${listId}-${i()}`} role="option" aria-selected={selected() === i()}
          onMouseDown={event => event.preventDefault()} onClick={() => choose(result.entry)}>
          <span><Highlight result={result.label} text={result.entry.label} /></span>
          <small><Highlight result={result.detail} text={result.entry.detail ?? props.t(`ide.search${result.entry.category}`)} /></small>
        </li>}</For>
      </ul>
      <Show when={busy()}><p role="status" class="wb-empty">{labels().searching}</p></Show>
      <Show when={canSearchFiles() && fileState() === "error"}><p role="status" class="wb-empty">{labels().filesUnavailable}</p></Show>
      <Show when={canSearchSymbols() && symbolState() === "error"}><p role="status" class="wb-empty">{labels().symbolsUnavailable}</p></Show>
      <Show when={category() === "Symbols" && symbolState() === "needs-file"}><p role="status" class="wb-empty">{labels().symbolsNeedFile}</p></Show>
      <Show when={!busy() && !results().length && (category() !== "Symbols" || !symbolState())}>
        <p role="status" class="wb-empty">{props.t("ide.searchEmpty")}</p>
      </Show>
    </div>
  </Dialog>;
}
