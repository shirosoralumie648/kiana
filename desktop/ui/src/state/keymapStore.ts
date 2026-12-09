/** Stores keyboard scheme and workbench layout preferences and resolves key bindings. */

import { createSignal } from "solid-js";

/** Available keyboard scheme identifiers. */
export const keymapSchemes = ["jetbrains", "vscode"] as const;
/** Selected keyboard scheme. */
export type KeymapScheme = typeof keymapSchemes[number];

/** Available workbench layout preset identifiers. */
export const layoutPresets = ["ide-split", "agent-focus", "review-diff"] as const;
/** Selected workbench layout preset. */
export type LayoutPreset = typeof layoutPresets[number];

/** Workbench or editor action dispatched by a key binding. */
export type KeymapAction = `layout.${LayoutPreset}`
  | "search.everywhere" | "search.files" | "search.actions" | "workspace.find" | "workspace.replace"
  | "editor.definition" | "editor.rename" | "editor.quick-fix"
  | "tool.project" | "tool.works" | "tool.run" | "tool.problems" | "tool.structure" | "tool.changes" | "tool.terminal";

type KeyStroke = Pick<KeyboardEvent, "key" | "code" | "altKey" | "ctrlKey" | "metaKey" | "shiftKey" | "repeat" | "isComposing">
  & Partial<Pick<KeyboardEvent, "location" | "keyCode" | "getModifierState">>;

const SHARED: Readonly<Record<string, KeymapAction>> = {
  "Mod+Shift+F": "workspace.find",
  "Mod+Shift+R": "workspace.replace",
  "Mod+Shift+1": "layout.ide-split",
  "Mod+Shift+2": "layout.agent-focus",
  "Mod+Shift+3": "layout.review-diff",
  F12: "editor.definition",
};

const SCHEMES: Record<KeymapScheme, Readonly<Record<string, KeymapAction>>> = {
  jetbrains: {
    "Mod+K": "search.everywhere",
    "Mod+B": "editor.definition",
    "Shift+F6": "editor.rename",
    "Alt+Enter": "editor.quick-fix",
    "Alt+1": "tool.project",
    "Alt+2": "tool.works",
    "Alt+4": "tool.run",
    "Alt+6": "tool.problems",
    "Alt+7": "tool.structure",
    "Alt+9": "tool.changes",
    "Alt+F12": "tool.terminal",
  },
  vscode: {
    "Mod+P": "search.files",
    "Mod+Shift+P": "search.actions",
    "Mod+Shift+H": "workspace.replace",
    F2: "editor.rename",
    "Mod+.": "editor.quick-fix",
    "Mod+Shift+E": "tool.project",
    "Alt+2": "tool.works",
    "Mod+Shift+O": "tool.structure",
    "Mod+Shift+M": "tool.problems",
    "Mod+Shift+G": "tool.changes",
    "Mod+`": "tool.terminal",
  },
};

const isComposition = (event: KeyStroke) => event.isComposing || event.keyCode === 229;

/** Resolves a keystroke for the active keyboard scheme. */
export function resolveKeymap(scheme: KeymapScheme, event: KeyStroke): KeymapAction | undefined {
  if (event.repeat || isComposition(event) || (event.ctrlKey && event.metaKey) || event.getModifierState?.("AltGraph")) return;
  // Physical digits remain digits when Shift or macOS Option changes the printed key.
  const physical = /^(?:Key([A-Z])|Digit([0-9]))$/.exec(event.code);
  const backquote = event.code === "Backquote" && !event.shiftKey ? "`" : undefined;
  const key = physical?.[1] ?? physical?.[2] ?? backquote ?? (event.key.length === 1 ? event.key.toUpperCase() : event.key);
  const chord = `${event.ctrlKey || event.metaKey ? "Mod+" : ""}${event.altKey ? "Alt+" : ""}${event.shiftKey ? "Shift+" : ""}${key}`;
  const shortcuts = SCHEMES[scheme];
  if (Object.hasOwn(shortcuts, chord)) return shortcuts[chord];
  if (Object.hasOwn(SHARED, chord)) return SHARED[chord];
}

const DOUBLE_SHIFT_MS = 300;

/** Creates a detector for the consecutive Shift gesture. */
export function createDoubleShift() {
  let down: { key: string; time: number } | undefined;
  let firstTap: number | undefined;
  const held = new Set<string>();

  function interrupt() {
    down = undefined;
    firstTap = undefined;
  }

  function reset() {
    held.clear();
    interrupt();
  }

  function handle(type: "keydown" | "keyup", event: KeyStroke, time: number): boolean {
    const key = event.code || `${event.key}:${event.location ?? 0}`;
    if (type === "keyup") held.delete(key);
    const plainShift = event.key === "Shift" && !event.altKey && !event.ctrlKey && !event.metaKey
      && !event.repeat && !isComposition(event) && !event.getModifierState?.("AltGraph");
    if (!plainShift || held.size) {
      interrupt();
      if (type === "keydown") held.add(key);
      return false;
    }
    if (type === "keydown") {
      down = { key, time };
      held.add(key);
      return false;
    }

    const tap = down;
    down = undefined;
    if (!tap || tap.key !== key || time < tap.time || time - tap.time > DOUBLE_SHIFT_MS) {
      firstTap = undefined;
      return false;
    }
    if (firstTap !== undefined && tap.time >= firstTap && time - firstTap <= DOUBLE_SHIFT_MS) {
      firstTap = undefined;
      return true;
    }
    firstTap = tap.time;
    return false;
  }

  return Object.assign(handle, { interrupt, reset });
}

type PreferenceStorage = Pick<Storage, "getItem" | "setItem">;
const SCHEME_KEY = "kiana.ide.keymap";
const LAYOUT_KEY = "kiana.ide.layout";

function browserStorage(): PreferenceStorage | undefined {
  try { return globalThis.localStorage; } catch { return undefined; }
}

/** Creates reactive keyboard preferences backed by optional storage. */
export function createKeymapStore(storage: PreferenceStorage | undefined = browserStorage()) {
  function read<T extends string>(key: string, values: readonly T[], fallback: T): T {
    try {
      const stored = storage?.getItem(key);
      return values.find(value => value === stored) ?? fallback;
    } catch {
      return fallback;
    }
  }

  function save(key: string, value: string) {
    try { storage?.setItem(key, value); } catch { /* Preferences still work for this session. */ }
  }

  const [scheme, updateScheme] = createSignal(read(SCHEME_KEY, keymapSchemes, "jetbrains"));
  const [layout, updateLayout] = createSignal(read(LAYOUT_KEY, layoutPresets, "ide-split"));
  return {
    scheme, layout,
    setScheme(value: KeymapScheme) { updateScheme(value); save(SCHEME_KEY, value); },
    setLayout(value: LayoutPreset) { updateLayout(value); save(LAYOUT_KEY, value); },
  };
}

/** Reactive preferences and actions returned by the keymap store. */
export type KeymapStore = ReturnType<typeof createKeymapStore>;

/** Binds a key handler to the target window and returns its cleanup function. */
export function bindKeymap(target: Window, store: KeymapStore, dispatch: (action: KeymapAction) => boolean | void) {
  const doubleShift = createDoubleShift();

  function run(event: KeyboardEvent, action?: KeymapAction) {
    if (!action || dispatch(action) === false) return;
    const preset = layoutPresets.find(value => action === `layout.${value}`);
    if (preset) store.setLayout(preset);
    event.preventDefault();
  }

  function onKeyDown(event: KeyboardEvent) {
    doubleShift("keydown", event, event.timeStamp);
    if (event.defaultPrevented) doubleShift.interrupt();
    else run(event, resolveKeymap(store.scheme(), event));
  }

  function onKeyUp(event: KeyboardEvent) {
    const activated = doubleShift("keyup", event, event.timeStamp);
    if (event.defaultPrevented) doubleShift.interrupt();
    else if (activated && store.scheme() === "jetbrains") run(event, "search.everywhere");
  }

  target.addEventListener("keydown", onKeyDown);
  target.addEventListener("keyup", onKeyUp);
  target.addEventListener("blur", doubleShift.reset);
  target.addEventListener("pointerdown", doubleShift.interrupt, true);
  target.addEventListener("compositionstart", doubleShift.interrupt, true);
  return () => {
    target.removeEventListener("keydown", onKeyDown);
    target.removeEventListener("keyup", onKeyUp);
    target.removeEventListener("blur", doubleShift.reset);
    target.removeEventListener("pointerdown", doubleShift.interrupt, true);
    target.removeEventListener("compositionstart", doubleShift.interrupt, true);
  };
}
