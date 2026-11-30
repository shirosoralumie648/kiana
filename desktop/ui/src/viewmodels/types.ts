export type RouteId = "/work" | "/work/:work_uid" | "/inbox" | "/approvals" | "/settings";
export type LayoutMode = "simple" | "work";
export type ViewportClass = "three_col" | "two_col" | "single_col" | "too_small";

export const LENS_TABS = [
  "overview", "plan_contract", "workers", "receipts", "facts_context", "budget", "governance", "debug",
] as const;
export type LensTab = typeof LENS_TABS[number];

export type Json = null | boolean | number | string | readonly Json[] | { readonly [key: string]: Json };
export type Translator = (key: string, args?: readonly (string | number | boolean | null)[]) => string;
export type VAttrs = Readonly<Record<string, string | number | boolean | undefined>>;
export interface VNode {
  tag: string;
  attrs?: VAttrs;
  children?: readonly VNode[];
  text?: string;
  action?: ViewAction;
}

export type ViewAction =
  | { kind: "command"; name: string; payload: Readonly<Record<string, Json>>; expiresAt?: number }
  | { kind: "copy"; value: string }
  | { kind: "dismiss" }
  | { kind: "select-approval"; id: string }
  | { kind: "review-approval"; id: string; open: boolean }
  | { kind: "layout"; mode: LayoutMode };

export interface ViewOptions {
  mode?: LayoutMode;
  readOnly?: boolean;
  translate?: Translator;
}

export function node(tag: string, attrs?: VAttrs, ...children: (VNode | string | false | undefined)[]): VNode {
  return {
    tag,
    attrs,
    children: children.flatMap(child => typeof child === "string" ? [{ tag: "#text", text: child }] : child ? [child] : []),
  };
}

export function display(value: Json | undefined): string {
  return value == null ? "Unknown" : typeof value === "string" ? value : JSON.stringify(value, null, 2);
}

const escaped: Record<string, string> = { "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" };
const escape = (value: string) => value.replace(/[&<>"']/g, character => escaped[character]);
const voidTags = new Set(["input", "br", "hr"]);
const booleanAttrs = new Set(["checked", "disabled", "hidden", "open", "required"]);

export function renderHtml(value: VNode): string {
  const content = escape(value.text ?? "") + (value.children ?? []).map(renderHtml).join("");
  if (value.tag === "#text") return content;
  const attrs = Object.entries(value.attrs ?? {}).map(([name, datum]) => {
    if (datum === undefined || datum === false && booleanAttrs.has(name)) return "";
    return datum === true && booleanAttrs.has(name) ? ` ${name}` : ` ${name === "tabIndex" ? "tabindex" : name}="${escape(String(datum))}"`;
  }).join("");
  return `<${value.tag}${attrs}>${voidTags.has(value.tag) ? "" : `${content}</${value.tag}>`}`;
}

export function write(
  label: string, name: string, payload: Readonly<Record<string, Json>>, disabled = false, expiresAt?: number,
): VNode {
  return {
    ...node("button", { type: "submit", "data-command": name, disabled }, label),
    action: { kind: "command", name, payload, expiresAt },
  };
}
