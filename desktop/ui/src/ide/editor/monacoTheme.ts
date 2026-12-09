/** Maps workbench theme tokens into Monaco editor colors. */

import { resolveTheme } from "../../kit/theme/registry.ts";
import type { Monaco } from "./monacoRuntime.ts";

type Mode = "light" | "dark";

const name = "kiana-workspace";
let currentSignature: string | undefined;

/** Applies Monaco colors derived from the workbench element and active mode. */
export function applyMonacoTheme(monaco: Monaco, element: HTMLElement, mode: Mode) {
  const style = getComputedStyle(element);
  const defaults = resolveTheme(undefined, mode);
  const color = (name: keyof typeof defaults) => {
    const token = style.getPropertyValue(`--${name}`).trim();
    return /^#[0-9a-f]{6}([0-9a-f]{2})?$/i.test(token) ? token : defaults[name];
  };
  const background = color("kiana-island");
  const foreground = color("kiana-text-base");
  const muted = color("kiana-text-muted");
  const border = color("kiana-island-border");
  const elevated = color("kiana-island-elevated");
  const accent = color("kiana-accent");
  const colors = {
    "editor.background": background, "editor.foreground": foreground,
    "editorGutter.background": background, "editorStickyScroll.background": background,
    "editorStickyScrollHover.background": elevated,
    "editorLineNumber.foreground": muted, "editorLineNumber.activeForeground": foreground,
    "editorCursor.foreground": color("kiana-text-strong"),
    "editor.lineHighlightBackground": elevated, "editor.lineHighlightBorder": background,
    "editor.selectionBackground": `${accent.slice(0, 7)}50`,
    "editorWidget.background": elevated, "editorWidget.foreground": foreground, "editorWidget.border": border,
    "editorHoverWidget.background": elevated, "editorHoverWidget.foreground": foreground, "editorHoverWidget.border": border,
    "editorOverviewRuler.border": border,
    "editorError.foreground": color("kiana-error"), "editorWarning.foreground": color("kiana-warning"),
    "editorInfo.foreground": color("kiana-info"),
    "peekView.border": border, "peekViewEditor.background": background, "peekViewResult.background": elevated,
    "diffEditor.insertedLineBackground": `${color("kiana-gutter-agent-add").slice(0, 7)}24`,
    "diffEditor.removedLineBackground": `${color("kiana-error").slice(0, 7)}24`,
  };
  const rules = [
    { token: "comment", foreground: color("syntax-comment").slice(1) },
    { token: "keyword", foreground: color("syntax-keyword").slice(1) },
    { token: "string", foreground: color("syntax-string").slice(1) },
    { token: "number", foreground: color("syntax-primitive").slice(1) },
  ];
  const signature = JSON.stringify([mode, colors, rules]);
  if (signature !== currentSignature) {
    monaco.editor.defineTheme(name, { base: mode === "light" ? "vs" : "vs-dark", inherit: true, colors, rules });
    currentSignature = signature;
  }
  monaco.editor.setTheme(name);
}

/** Subscribes to theme changes and returns a cleanup function. */
export function watchMonacoTheme(refresh: () => void) {
  const observer = new MutationObserver(refresh);
  observer.observe(document.documentElement, { attributes: true, attributeFilter: ["data-kiana-theme", "data-kiana-mode"] });
  return () => observer.disconnect();
}
