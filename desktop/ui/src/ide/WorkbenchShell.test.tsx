import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { render } from "solid-js/web";
import { createTranslator } from "../i18n/index.ts";
import { createDoubleShift, createWorkbenchLayout, transitionWorkbench, workbenchShortcut } from "./layout.ts";
import { WorkbenchShell } from "./WorkbenchShell.tsx";
import type { WorkbenchShellProps } from "./WorkbenchShell.tsx";
import { searchEntries } from "./SearchEverywhere.tsx";

const cleanups: (() => void)[] = [];
const translator = createTranslator("en");
const key = (name: string, options?: KeyboardEventInit) => new KeyboardEvent("keydown", { key: name, ...options });

beforeEach(() => vi.spyOn(window, "scrollTo").mockImplementation(() => {}));

afterEach(() => {
  for (const cleanup of cleanups.splice(0)) cleanup();
  document.body.replaceChildren();
  vi.restoreAllMocks();
});

function fixture(props: Partial<WorkbenchShellProps> = {}) {
  const host = document.createElement("div");
  document.body.append(host);
  cleanups.push(render(() => <WorkbenchShell
    t={(key, args) => translator.t(key as Parameters<typeof translator.t>[0], args)}
    locale="en" onLocaleChange={vi.fn()} theme={{ id: "default", mode: "dark", options: [{ id: "default", name: "Islands" }],
      onThemeChange: vi.fn(), onModeChange: vi.fn() }} connected={false} {...props} />, host));
  return host;
}

const button = (host: ParentNode, label: string) => Array.from(host.querySelectorAll("button"))
  .find(item => (item.getAttribute("aria-label") ?? item.textContent)?.trim() === label);

describe("Workbench layout", () => {
  it("switches presets, docks context on one edge, and retains user resize dimensions", () => {
    const dual = createWorkbenchLayout();
    const resized = transitionWorkbench(dual, { type: "resize", edge: "right", size: 390 });
    const focused = transitionWorkbench(resized, { type: "preset", preset: "focus" });
    expect(focused.tools.right).toBeUndefined();
    expect(focused.sizes.right).toBe(390);
    const command = transitionWorkbench(focused, { type: "preset", preset: "command" });
    expect(command.tab).toBe("review");
    expect(command.tools.left).toBe("works");
    const right = transitionWorkbench(command, { type: "open-tool", edge: "right", tool: "context" });
    const bottom = transitionWorkbench(right, { type: "open-tool", edge: "bottom", tool: "context" });
    expect(bottom.tools.right).toBeUndefined();
    expect(bottom.tools.bottom).toBe("context");
  });

  it("handles supported key combinations and ignores composed, repeated, or mixed keys", () => {
    expect(workbenchShortcut(key("F12", { code: "F12", altKey: true }))).toEqual({ type: "toggle-tool", edge: "bottom", tool: "terminal" });
    expect(workbenchShortcut(key("@", { code: "Digit2", shiftKey: true, ctrlKey: true }))).toEqual({ type: "preset", preset: "focus" });
    expect(workbenchShortcut(key("K", { ctrlKey: true, shiftKey: true }))).toBeUndefined();
    expect(workbenchShortcut(key("k", { metaKey: true }))).toEqual({ type: "search" });
    expect(workbenchShortcut(key("1", { altKey: true, isComposing: true }))).toBeUndefined();
    expect(workbenchShortcut(key("1", { altKey: true, repeat: true }))).toBeUndefined();
  });

  it("recognizes consecutive plain Shift taps and resets after typing or a hold", () => {
    const shift = key("Shift");
    const tap = createDoubleShift();
    tap("keydown", shift, 0);
    expect(tap("keyup", shift, 60)).toBe(false);
    tap("keydown", shift, 200);
    expect(tap("keyup", shift, 250)).toBe(true);
    tap("keydown", shift, 400);
    expect(tap("keyup", shift, 940)).toBe(false);
    tap("keydown", shift, 1100);
    tap("keyup", shift, 1150);
    tap("keydown", key("A", { shiftKey: true }), 1220);
    tap("keydown", shift, 1275);
    expect(tap("keyup", shift, 1310)).toBe(false);
  });
});

describe("WorkbenchShell", () => {
  it("shows Inbox only when the shell has an Inbox panel", () => {
    const withoutInbox = fixture();
    expect(withoutInbox.querySelector('[aria-label="Inbox"]')).toBeNull();
    const withInbox = fixture({ inboxPanel: <p>Waiting for review</p> });
    button(withInbox, "Inbox")?.click();
    expect(withInbox.textContent).toContain("Waiting for review");
  });
  it("allows longer abbreviations without hiding a valid subsequence", () => {
    const settings = { id: "settings", category: "Settings", label: "Settings", onSelect: vi.fn() } as const;
    expect(searchEntries([settings], "All", "sttng")).toEqual([settings]);
  });
  it("offers welcome actions, honors a disconnected route, and renders all four tool edges", () => {
    const configure = vi.fn();
    const connect = vi.fn();
    const open = vi.fn();
    const host = fixture({ onConfigure: configure, onConnect: connect, onOpenProject: open });
    expect(host.querySelector("h1")?.textContent).toBe("Welcome to Kiana");
    expect(host.querySelectorAll("nav")).toHaveLength(3);
    expect(host.querySelector("header")?.getAttribute("aria-label")).toBe("Main toolbar");
    button(host, "Open local folder")?.click();
    button(host, "Configure models")?.click();
    button(host, "Connect local daemon")?.click();
    expect(open).toHaveBeenCalledOnce();
    expect(configure).toHaveBeenCalledOnce();
    expect(connect).toHaveBeenCalledOnce();
    const route = fixture({ children: <section>Settings route</section> });
    expect(route.querySelector("main")?.textContent).toBe("Settings route");
    expect(route.querySelector("h1")).toBeNull();
  });

  it("keeps retained content visible, switches layouts and tabs, and opens drawers on key commands", () => {
    const onTabChange = vi.fn();
    const host = fixture({ project: { id: "one", name: "retained" }, codePanel: <p>Retained code</p>,
      diffPanel: <p>Retained diff</p>, cockpitPanel: <p>Agent flow</p>, planPanel: <p>Plan details</p>,
      terminalPanel: <p>Terminal output</p>, onTabChange });
    expect(host.querySelector("footer")?.textContent).toContain("Disconnected · Read-only");
    expect(host.querySelector('[role="tabpanel"]:not([hidden])')?.textContent).toContain("Retained code");
    host.querySelector('[role="tab"][aria-selected="true"]')?.dispatchEvent(key("ArrowRight", { bubbles: true }));
    expect(host.querySelector('[role="tabpanel"]:not([hidden])')?.textContent).toContain("Retained diff");
    expect(onTabChange).toHaveBeenLastCalledWith("diff");
    window.dispatchEvent(key("@", { ctrlKey: true, shiftKey: true, code: "Digit2" }));
    expect(host.querySelector("[data-preset]")?.getAttribute("data-preset")).toBe("focus");
    expect(button(host, "Agent Cockpit")?.getAttribute("aria-pressed")).toBe("false");
    button(host, "Plan & DAG")?.click();
    expect(host.textContent).toContain("Plan details");
    window.dispatchEvent(key("F12", { altKey: true, code: "F12" }));
    expect(host.textContent).toContain("Terminal output");
    const separator = host.querySelector('[aria-label="Resize Terminal"]');
    const initial = Number(separator?.getAttribute("aria-valuenow"));
    separator?.dispatchEvent(key("ArrowUp", { bubbles: true }));
    expect(Number(separator?.getAttribute("aria-valuenow"))).toBe(initial + 12);
  });

  it("reuses a single linked editor panel across active tabs", () => {
    const renderEditor = vi.fn((tab: () => string) => <p>{tab()}</p>);
    const host = fixture({ project: { id: "one", name: "repo" }, renderEditor });
    expect(host.querySelector('[role="tabpanel"]')?.textContent).toBe("code");
    const diff = button(host, "Diff");
    diff?.click();
    const panel = host.querySelector('[role="tabpanel"]');
    expect(panel?.id).toBe(diff?.getAttribute("aria-controls"));
    expect(panel?.getAttribute("aria-labelledby")).toBe(diff?.id);
    expect(panel?.textContent).toBe("diff");
    expect(renderEditor).toHaveBeenCalledOnce();
  });

  it("uses keyboard selection in the fuzzy search and returns focus to its trigger", async () => {
    const openFile = vi.fn();
    const host = fixture({ searchEntries: [{ id: "file", category: "Files", label: "refresh_guard.rs", detail: "src/auth/refresh_guard.rs", onSelect: openFile }] });
    const trigger = button(host, "Search Everywhere");
    trigger?.focus();
    trigger?.click();
    const input = document.querySelector<HTMLInputElement>('[role="combobox"]');
    expect(input).not.toBeNull();
    if (!input) return;
    await vi.waitFor(() => expect(document.activeElement).toBe(input));
    input.value = "rG";
    input.dispatchEvent(new InputEvent("input", { bubbles: true }));
    expect(document.querySelector('[role="option"][aria-selected="true"]')?.textContent).toContain("refresh_guard.rs");
    input.dispatchEvent(key("Enter", { bubbles: true }));
    await Promise.resolve();
    expect(openFile).toHaveBeenCalledOnce();
    expect(document.activeElement).toBe(trigger);
  });

  it("opens a user-selected offline directory and previews its file as text", async () => {
    const host = fixture();
    const chooser = host.querySelector<HTMLInputElement>('input[type="file"]');
    expect(chooser?.hasAttribute("webkitdirectory")).toBe(true);
    const file = new File(["const answer = 42;"], "main.ts");
    Object.defineProperty(file, "webkitRelativePath", { value: "my-repo/src/main.ts" });
    if (!chooser) return;
    Object.defineProperty(chooser, "files", { value: [file] });
    chooser.dispatchEvent(new Event("change", { bubbles: true }));
    expect(host.querySelector("h1")).toBeNull();
    expect(host.textContent).toContain("my-repo");
    const fileButton = button(host, "main.ts");
    expect(fileButton).toBeDefined();
    fileButton?.click();
    await vi.waitFor(() => expect(host.querySelector("pre")?.textContent).toBe("const answer = 42;"));
  });

  it("mounts panel getter props at most once without double-evaluation", () => {
    const mounts = { project: 0, cockpit: 0, plan: 0, context: 0, problems: 0, terminal: 0 };
    const Probe = (props: { name: keyof typeof mounts }) => {
      mounts[props.name] += 1;
      return <div data-probe={props.name}>{props.name}</div>;
    };
    const host = document.createElement("div");
    document.body.append(host);
    const onPresetChange = vi.fn();
    cleanups.push(render(() => <WorkbenchShell
      t={(name, args) => translator.t(name as Parameters<typeof translator.t>[0], args)}
      locale="en" onLocaleChange={vi.fn()} theme={{ id: "default", mode: "dark", options: [{ id: "default", name: "Islands" }],
        onThemeChange: vi.fn(), onModeChange: vi.fn() }} connected={true} workspaceReady={true}
      onPresetChange={onPresetChange}
      projectPanel={<Probe name="project" />}
      cockpitPanel={<Probe name="cockpit" />}
      planPanel={<Probe name="plan" />}
      contextPanel={<Probe name="context" />}
      problemsPanel={<Probe name="problems" />}
      terminalPanel={<Probe name="terminal" />} />, host));

    expect(mounts.project).toBe(1);
    expect(mounts.cockpit).toBe(1);
    expect(mounts.plan).toBe(0);
    expect(mounts.context).toBe(0);
    expect(mounts.problems).toBe(0);
    expect(mounts.terminal).toBe(0);

    button(host, "Plan & DAG")?.click();
    expect(mounts.plan).toBe(1);
    button(host, "Context X-Ray")?.click();
    expect(mounts.context).toBe(1);
    button(host, "Problems & Verification")?.click();
    expect(mounts.problems).toBe(1);
    button(host, "Terminal")?.click();
    expect(mounts.terminal).toBe(1);

    window.dispatchEvent(key("@", { code: "Digit2", ctrlKey: true, shiftKey: true, cancelable: true }));
    expect(host.querySelector("[data-preset]")?.getAttribute("data-preset")).toBe("focus");
    expect(onPresetChange).toHaveBeenCalledWith("focus");
    window.dispatchEvent(key("!", { code: "Digit1", ctrlKey: true, shiftKey: true, cancelable: true }));
    expect(host.querySelector("[data-preset]")?.getAttribute("data-preset")).toBe("dual");
    expect(onPresetChange).toHaveBeenCalledWith("dual");
  });
});
