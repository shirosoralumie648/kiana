import { node } from "./types.ts";
import type { ViewportClass, VNode } from "./types.ts";

export const KEYBOARD_LAYERS = ["global", "work", "approval", "editor", "terminal"] as const;
export type KeyboardLayer = typeof KEYBOARD_LAYERS[number];
export type Shortcut = { action: string; destructive?: boolean };
export interface KeyboardInput {
  key: string;
  isComposing?: boolean;
  keyCode?: number;
  ctrlKey?: boolean;
  metaKey?: boolean;
  altKey?: boolean;
  shiftKey?: boolean;
}

export function routeKey(
  event: KeyboardInput,
  layers: Partial<Record<KeyboardLayer, Readonly<Record<string, Shortcut>>>>,
  modal?: { dismissible: boolean },
): string | undefined {
  if (event.isComposing || event.keyCode === 229) return;
  if (modal) {
    if (event.key === "Escape" && modal.dismissible) return "dismiss-modal";
    if (event.key === "Tab") return event.shiftKey ? "trap-backward" : "trap-forward";
    return;
  }
  const key = [event.ctrlKey && "Ctrl", event.metaKey && "Meta", event.altKey && "Alt",
    event.shiftKey && "Shift", event.key.length === 1 ? event.key.toLowerCase() : event.key].filter(Boolean).join("+");
  for (const layer of KEYBOARD_LAYERS) {
    const shortcut = layers[layer]?.[key];
    if (shortcut && !(event.key === "Escape" && (shortcut.destructive || layer === "approval"))) return shortcut.action;
  }
}

export function classifyViewport(width: number, height: number): ViewportClass {
  if (width < 960 || height < 600) return "too_small";
  if (width >= 1440) return "three_col";
  return width >= 1024 ? "two_col" : "single_col";
}

export type AnnouncementKind = "blocking" | "approval" | "receipt" | "inbox";
export const ANNOUNCEMENT_WINDOW_MS = 500;

export class LiveAnnouncer {
  private start: number | undefined;
  private assertive = new Set<string>();
  private polite = new Set<string>();

  enqueue(kind: AnnouncementKind, object: string, action: string, now: number): VNode | undefined {
    if (!object.trim() || !action.trim()) return;
    const ready = this.flush(now);
    this.start ??= now;
    const channel = kind === "blocking" || kind === "approval" ? this.assertive : this.polite;
    channel.add(`${object}: ${action}`);
    return ready;
  }

  flush(now: number): VNode | undefined {
    if (this.start === undefined || now - this.start < ANNOUNCEMENT_WINDOW_MS) return;
    const result = node("div", { class: "live-announcer" },
      node("div", { "aria-live": "assertive", "aria-atomic": "true" }, [...this.assertive].join(". ")),
      node("div", { "aria-live": "polite", "aria-atomic": "true" }, [...this.polite].join(". ")));
    this.start = undefined;
    this.assertive.clear();
    this.polite.clear();
    return result;
  }
}
