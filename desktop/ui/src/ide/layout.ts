/** Workbench panel layout transitions, size constraints, and keyboard shortcuts. */

/** Supported workbench layout preset identifiers. */
export const PRESETS = ["dual", "focus", "command"] as const;
/** Selected combination of panel visibility and tools. */
export type WorkbenchPreset = typeof PRESETS[number];
/** Available central editor tabs. */
export const EDITOR_TABS = ["code", "diff", "review"] as const;
/** Selected central editor tab. */
export type EditorTab = typeof EDITOR_TABS[number];

/** Tools available on the left edge. */
export const LEFT_TOOLS = ["projectFiles", "works", "structure"] as const;
/** Tools available on the right edge. */
export const RIGHT_TOOLS = ["cockpit", "plan", "context", "inbox"] as const;
/** Tools available on the bottom edge. */
export const BOTTOM_TOOLS = ["problems", "changes", "terminal", "context"] as const;
/** A workbench edge that can host a tool panel. */
export type Edge = keyof WorkbenchTools;

type WorkbenchTools = {
  left?: typeof LEFT_TOOLS[number];
  right?: typeof RIGHT_TOOLS[number];
  bottom?: typeof BOTTOM_TOOLS[number];
};

interface WorkbenchLayout {
  preset: WorkbenchPreset;
  tools: WorkbenchTools;
  tab: EditorTab;
  sizes: Record<Edge, number>;
}

type ToolChange = {
  [E in Edge]: { type: "toggle-tool" | "open-tool"; edge: E; tool: NonNullable<WorkbenchTools[E]> }
}[Edge];

/** Input that changes the editor tab or an edge panel. */
export type WorkbenchAction = ToolChange
  | { type: "close-tool"; edge: Edge }
  | { type: "preset"; preset: WorkbenchPreset }
  | { type: "tab"; tab: EditorTab }
  | { type: "resize"; edge: Edge; size: number };

const presetLayouts = {
  dual: { tools: { left: "projectFiles", right: "cockpit" }, tab: "code" },
  focus: { tools: { left: "projectFiles" }, tab: "code" },
  command: { tools: { left: "works", right: "cockpit" }, tab: "review" },
} as const satisfies Record<WorkbenchPreset, Pick<WorkbenchLayout, "tools" | "tab">>;

/** Creates the initial layout for a selected preset. */
export const createWorkbenchLayout = (preset: WorkbenchPreset = "dual"): WorkbenchLayout => ({
  preset,
  ...presetLayouts[preset],
  sizes: { left: 238, right: 340, bottom: 210 },
});

/** Computes the next layout for a workbench action. */
export function transitionWorkbench(state: WorkbenchLayout, action: WorkbenchAction): WorkbenchLayout {
  switch (action.type) {
    case "preset":
      return { ...state, preset: action.preset, ...presetLayouts[action.preset] };
    case "tab":
      return { ...state, tab: action.tab };
    case "close-tool":
      return { ...state, tools: { ...state.tools, [action.edge]: undefined } };
    case "resize":
      return { ...state, sizes: { ...state.sizes, [action.edge]: action.size } };
    case "toggle-tool":
    case "open-tool": {
      const closing = action.type === "toggle-tool" && state.tools[action.edge] === action.tool;
      const tools = { ...state.tools, [action.edge]: closing ? undefined : action.tool };
      if (!closing && action.tool === "context") {
        const otherEdge = action.edge === "right" ? "bottom" : "right";
        if (tools[otherEdge] === "context") tools[otherEdge] = undefined;
      }
      return { ...state, tools };
    }
  }
}

/** Derives panel size constraints for the available viewport. */
export function panelLimits(edge: Edge, width: number, height: number) {
  const min = edge === "left" ? 152 : edge === "right" ? 200 : 90;
  const available = edge === "bottom" ? height * 0.55 : width * (width <= 860 ? 0.63 : edge === "left" ? 0.29 : 0.34);
  return { min, max: Math.max(min, Math.floor(available)) };
}

const toolShortcuts = {
  Digit1: { type: "toggle-tool", edge: "left", tool: "projectFiles" },
  Digit2: { type: "toggle-tool", edge: "left", tool: "works" },
  Digit7: { type: "toggle-tool", edge: "left", tool: "structure" },
  Digit6: { type: "toggle-tool", edge: "bottom", tool: "problems" },
  Digit9: { type: "toggle-tool", edge: "bottom", tool: "changes" },
  F12: { type: "toggle-tool", edge: "bottom", tool: "terminal" },
} as const satisfies Record<string, WorkbenchAction>;

type Key = Pick<KeyboardEvent, "altKey" | "ctrlKey" | "metaKey" | "shiftKey" | "code" | "key" | "isComposing" | "repeat">;
/** Maps a supported key combination to a workbench or search action. */
export function workbenchShortcut(event: Key): WorkbenchAction | { type: "search" } | undefined {
  if (event.isComposing || event.repeat) return;
  const code = event.code || (/^[1-9]$/.test(event.key) ? `Digit${event.key}` : event.key);
  const modifier = event.ctrlKey !== event.metaKey;
  if (modifier && !event.altKey && event.shiftKey && /^Digit[1-3]$/.test(code)) {
    return { type: "preset", preset: PRESETS[Number(code.at(-1)) - 1] };
  }
  if (modifier && !event.altKey && !event.shiftKey && event.key.toLowerCase() === "k") return { type: "search" };
  if (event.altKey && !event.ctrlKey && !event.metaKey && !event.shiftKey && Object.hasOwn(toolShortcuts, code)) {
    return toolShortcuts[code as keyof typeof toolShortcuts];
  }
}

const SHIFT_TAP_MS = 450;

/** Creates a detector for the consecutive Shift search gesture. */
export function createDoubleShift() {
  let start: number | undefined;
  let previousTap: number | undefined;
  return (type: "keydown" | "keyup", event: Key, now: number): boolean => {
    const plainShift = event.key === "Shift" && !event.isComposing && !event.altKey && !event.metaKey && !event.ctrlKey;
    if (!plainShift) {
      start = undefined;
      previousTap = undefined;
      return false;
    }
    if (type === "keydown") {
      if (!event.repeat) start = now;
      return false;
    }
    const cleanTap = start !== undefined && now - start <= SHIFT_TAP_MS;
    start = undefined;
    if (!cleanTap) {
      previousTap = undefined;
      return false;
    }
    if (previousTap !== undefined && now - previousTap <= SHIFT_TAP_MS) {
      previousTap = undefined;
      return true;
    }
    previousTap = now;
    return false;
  };
}
