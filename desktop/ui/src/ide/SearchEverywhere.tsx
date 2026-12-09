/** Search dialog and entry filtering shared by local workbench views. */

import fuzzysort from "fuzzysort";
import { createMemo, createSignal, createUniqueId, For, Show } from "solid-js";
import { Dialog, Icon } from "../kit";
import type { Translator } from "../i18n/index.ts";

const categories = ["All", "Files", "Symbols", "Works", "Actions", "Settings"] as const;
/** Result category for a searchable entry. */
export type SearchCategory = Exclude<typeof categories[number], "All">;
/** Search result with a label, category, and action. */
export interface SearchEntry {
  id: string;
  label: string;
  detail?: string;
  category: SearchCategory;
  onSelect: () => void;
}

const categoryOrder = { Actions: 0, Works: 1, Settings: 2, Files: 3, Symbols: 4 } satisfies Record<SearchCategory, number>;

// Adapted from the MIT-licensed workspace command palette. See the desktop UI notice.
/** Filters workbench entries by category and search input. */
export function searchEntries(entries: readonly SearchEntry[], category: typeof categories[number], input: string) {
  const query = input.trim();
  const eligible = entries.filter(entry => category === "All" || category === entry.category);
  if (!query) return eligible.toSorted((a, b) => categoryOrder[a.category] - categoryOrder[b.category]).slice(0, 24);
  return fuzzysort.go(query, eligible, { keys: ["label", "detail"], limit: 24, threshold: 0 }).map(result => result.obj);
}

/** Renders the local workbench search dialog and its result actions. */
export function SearchEverywhere(props: { open: boolean; onOpenChange: (open: boolean) => void; entries: readonly SearchEntry[]; t: Translator }) {
  const [query, setQuery] = createSignal("");
  const [category, setCategory] = createSignal<typeof categories[number]>("All");
  const [index, setIndex] = createSignal(0);
  const listId = createUniqueId();
  const items = createMemo(() => props.open ? searchEntries(props.entries, category(), query()) : []);
  const selected = () => Math.min(index(), items().length - 1);
  let input: HTMLInputElement | undefined;

  function close() {
    props.onOpenChange(false);
    setQuery("");
    setCategory("All");
    setIndex(0);
  }
  function choose(entry: SearchEntry) {
    close();
    entry.onSelect();
  }
  function searchKey(event: KeyboardEvent) {
    if (event.isComposing || !items().length) return;
    if (event.key === "Enter") {
      event.preventDefault();
      const entry = items()[selected()];
      if (entry) choose(entry);
      return;
    }
    if (event.key !== "ArrowUp" && event.key !== "ArrowDown") return;
    event.preventDefault();
    const step = event.key === "ArrowDown" ? 1 : -1;
    const next = (selected() + step + items().length) % items().length;
    setIndex(next);
    document.getElementById(`${listId}-${next}`)?.scrollIntoView?.({ block: "nearest" });
  }

  return <Dialog open={props.open} onOpenChange={open => { if (open) props.onOpenChange(true); else close(); }}
    title={props.t("ide.search")} closeLabel={props.t("ide.close")}
    onOpenAutoFocus={event => { event.preventDefault(); input?.focus(); }}
    onCloseAutoFocus={event => event.preventDefault()}>
    <div class="wb-search">
      <div class="wb-search-input">
        <Icon name="search" size={17} />
        <input ref={input} value={query()}
          role="combobox" aria-label={props.t("ide.search")} aria-autocomplete="list" aria-expanded="true"
          aria-controls={listId} aria-activedescendant={items().length ? `${listId}-${selected()}` : undefined}
          placeholder={props.t("ide.searchHint")} onKeyDown={searchKey}
          onInput={event => { setQuery(event.currentTarget.value); setIndex(0); }} />
      </div>
      <div class="wb-search-categories" role="group" aria-label={props.t("ide.search")}>
        <For each={categories}>{item => <button type="button" aria-pressed={category() === item}
          onClick={() => { setCategory(item); setIndex(0); input?.focus(); }}>{props.t(`ide.search${item}`)}</button>}</For>
      </div>
      <ul id={listId} role="listbox" aria-label={props.t("ide.search")} class="wb-search-results">
        <For each={items()}>{(item, i) => <li id={`${listId}-${i()}`} role="option" aria-selected={selected() === i()}
          onMouseDown={event => event.preventDefault()} onClick={() => choose(item)}>
          <span>{item.label}</span><small>{item.detail ?? props.t(`ide.search${item.category}`)}</small>
        </li>}</For>
      </ul>
      <Show when={!items().length}><p role="status" class="wb-empty">{props.t("ide.searchEmpty")}</p></Show>
    </div>
  </Dialog>;
}
