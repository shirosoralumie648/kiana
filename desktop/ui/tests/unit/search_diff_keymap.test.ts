import { createComponent, createRoot, createSignal } from "solid-js";
import type { JSX } from "solid-js";
import { render } from "solid-js/web";
import { afterEach, describe, expect, it, vi } from "vitest";
import { DaemonError } from "../../src/api/kianaWire.ts";
import { ContextXRayPanel, contextBucketShare, contextReportFromEvent } from "../../src/cockpit/ContextXRayPanel.tsx";
import { FourLayerAcceptance } from "../../src/cockpit/FourLayerAcceptance.tsx";
import type { AcceptancePanelState } from "../../src/cockpit/FourLayerAcceptance.tsx";
import { createTranslator } from "../../src/i18n/index.ts";
import { createLiveCockpit } from "../../src/ide/liveCockpit.tsx";
import { ChangesDiffPanel } from "../../src/ide/panels/ChangesDiffPanel.tsx";
import { createIdeTransport, ideSpaceRoute } from "../../src/ide/search/ideTransport.ts";
import type { IdeTransport } from "../../src/ide/search/ideTransport.ts";
import { SearchEverywhere } from "../../src/ide/search/SearchEverywhere.tsx";
import { WorkbenchSearch } from "../../src/ide/search/WorkbenchSearch.tsx";
import { applyWorkspaceReplace, previewWorkspaceReplace, searchWorkspaceSymbols, undoWorkspaceReplace, workspaceMatchParts } from "../../src/ide/search/searchRequests.ts";
import { bindKeymap, createDoubleShift, createKeymapStore, resolveKeymap } from "../../src/state/keymapStore.ts";

const cleanups: Array<() => void> = [];
const translator = createTranslator("en");

afterEach(() => {
  for (const cleanup of cleanups.splice(0)) cleanup();
  document.body.replaceChildren();
  vi.useRealTimers();
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

function mount(view: () => JSX.Element) {
  const host = document.createElement("div");
  document.body.append(host);
  cleanups.push(render(view, host));
  return host;
}

function button(host: ParentNode, label: string) {
  const found = [...host.querySelectorAll("button")].find(element =>
    element.textContent?.trim() === label || element.getAttribute("aria-label") === label);
  if (!found) throw new Error(`Button not found: ${label}`);
  return found;
}

function typeInto(input: HTMLInputElement | HTMLTextAreaElement, value: string) {
  input.value = value;
  input.dispatchEvent(new InputEvent("input", { bubbles: true }));
}

const key = (name: string, options?: KeyboardEventInit) => new KeyboardEvent("keydown", { key: name, ...options });
const shift = key("Shift", { code: "ShiftLeft" });

function tap(detector: ReturnType<typeof createDoubleShift>, start: number, end: number, event = shift) {
  expect(detector("keydown", event, start)).toBe(false);
  return detector("keyup", event, end);
}

describe("IDE shortcuts", () => {
  it("recognizes two releases at the 300 ms boundary and consumes the pair", () => {
    const detector = createDoubleShift();
    expect(tap(detector, 0, 35)).toBe(false);
    expect(tap(detector, 270, 300)).toBe(true);
    expect(tap(detector, 320, 355)).toBe(false);
    detector.reset();
    expect(tap(detector, 0, 35)).toBe(false);
    expect(tap(detector, 271, 301)).toBe(false);
  });

  it("cancels Shift sequences for uppercase input, chords, repeat, overlapping Shift and a long hold", () => {
    const detector = createDoubleShift();
    const uppercase = key("A", { code: "KeyA", shiftKey: true });
    const ctrl = key("Control", { code: "ControlLeft", ctrlKey: true });
    for (const interruption of [uppercase, ctrl, key("Shift", { code: "ShiftRight" }), key("Shift", { repeat: true, code: "ShiftLeft" })]) {
      detector.reset();
      expect(tap(detector, 0, 20)).toBe(false);
      detector("keydown", shift, 100);
      detector("keydown", interruption, 120);
      detector("keyup", interruption, 130);
      expect(detector("keyup", shift, 150)).toBe(false);
    }
    detector.reset();
    expect(tap(detector, 0, 301)).toBe(false);
    expect(tap(detector, 310, 340)).toBe(false);
    expect(tap(detector, 350, 380, key("Shift", { code: "ShiftLeft", isComposing: true }))).toBe(false);
    expect(tap(detector, 390, 415)).toBe(false);
  });

  it("resolves JetBrains defaults and hot-switches to VS Code while preserving shared shortcuts", () => {
    const values = new Map<string, string>();
    const storage = { getItem: (name: string) => values.get(name) ?? null, setItem: (name: string, value: string) => { values.set(name, value); } };
    const store = createKeymapStore(storage);
    expect(store.scheme()).toBe("jetbrains");
    expect(store.layout()).toBe("ide-split");
    expect(resolveKeymap(store.scheme(), key("F12"))).toBe("editor.definition");
    expect(resolveKeymap(store.scheme(), key("b", { metaKey: true }))).toBe("editor.definition");
    expect(resolveKeymap(store.scheme(), key("F6", { shiftKey: true }))).toBe("editor.rename");
    expect(resolveKeymap(store.scheme(), key("Enter", { altKey: true }))).toBe("editor.quick-fix");
    expect(resolveKeymap(store.scheme(), key("¢", { code: "Digit4", altKey: true }))).toBe("tool.run");

    const dispatch = vi.fn();
    cleanups.push(bindKeymap(window, store, dispatch));
    window.dispatchEvent(key("F2"));
    expect(dispatch).toHaveBeenCalledTimes(0);
    store.setScheme("vscode");
    window.dispatchEvent(key("F2"));
    window.dispatchEvent(key("p", { ctrlKey: true }));
    window.dispatchEvent(key("P", { code: "KeyP", shiftKey: true, metaKey: true }));
    window.dispatchEvent(key("F", { ctrlKey: true, shiftKey: true }));
    window.dispatchEvent(key("H", { code: "KeyH", ctrlKey: true, shiftKey: true }));
    window.dispatchEvent(key("R", { ctrlKey: true, shiftKey: true }));
    window.dispatchEvent(key("E", { code: "KeyE", ctrlKey: true, shiftKey: true }));
    window.dispatchEvent(key("G", { code: "KeyG", ctrlKey: true, shiftKey: true }));
    window.dispatchEvent(key("M", { code: "KeyM", ctrlKey: true, shiftKey: true }));
    window.dispatchEvent(key("O", { code: "KeyO", ctrlKey: true, shiftKey: true }));
    window.dispatchEvent(key("`", { code: "Backquote", ctrlKey: true }));
    window.dispatchEvent(key("2", { code: "Digit2", altKey: true }));
    window.dispatchEvent(key("@", { code: "Digit2", ctrlKey: true, shiftKey: true }));
    expect(store.layout()).toBe("agent-focus");
    window.dispatchEvent(key("!", { code: "Digit1", metaKey: true, shiftKey: true }));
    expect(store.layout()).toBe("ide-split");
    window.dispatchEvent(key("#", { code: "Digit3", ctrlKey: true, shiftKey: true }));
    expect(dispatch.mock.calls.map(([action]) => action)).toEqual([
      "editor.rename", "search.files", "search.actions", "workspace.find", "workspace.replace", "workspace.replace",
      "tool.project", "tool.changes", "tool.problems", "tool.structure", "tool.terminal", "tool.works",
      "layout.agent-focus", "layout.ide-split", "layout.review-diff",
    ]);
    const restored = createKeymapStore(storage);
    expect(restored.layout()).toBe("review-diff");
    expect(restored.scheme()).toBe("vscode");
  });
});

describe("four-layer acceptance", () => {
  it.each<AcceptancePanelState>([
    { receipt: "submitted", verification: "unverified", settlement: "accepted" },
    { receipt: "submitted", verification: "failed", settlement: "accepted" },
    { receipt: "submitted", verification: "passed", settlement: "accepted", unitTest: "failed" },
    { receipt: "submitted", verification: "passed", settlement: "open" },
    { receipt: "submitted", verification: "passed", settlement: "accepted", submissionSeq: 2, verificationSubmissionSeq: 1 },
  ])("withholds acceptance for incomplete or failed evidence %#", data => {
    const host = mount(() => createComponent(FourLayerAcceptance, { data, locale: "en" }));
    expect(host.querySelectorAll("[data-layer]")).toHaveLength(4);
    expect(host.querySelector('[data-layer="acceptance"]')?.getAttribute("data-state")).toBe("open");
    expect(host.textContent).not.toMatch(/\bAccepted\b/);
  });

  it("displays both sides of a spec/test conflict and only accepts a current passing verdict", () => {
    const [data, setData] = createSignal<AcceptancePanelState>({ verification: "specTestConflict", settlement: "accepted",
      specTestConflict: { frozen_clause_refs: ["spec.md#3"], reproduction_evidence_refs: ["report:test-12"] } });
    const host = mount(() => createComponent(FourLayerAcceptance, { get data() { return data(); }, locale: "en" }));
    const conflict = host.querySelector('[role="alert"]');
    expect(conflict?.textContent).toContain("Spec and test conflict");
    expect(conflict?.textContent).toContain("spec.md#3");
    expect(conflict?.textContent).toContain("report:test-12");
    expect(host.textContent).not.toMatch(/\bAccepted\b/);
    setData({ verification: "passed", settlement: "accepted", build: "passed", unitTest: "passed" });
    expect(host.querySelector('[data-layer="acceptance"][data-state="accepted"] dd')?.textContent).toBe("Accepted");
  });
});

const contextEvent = {
  type: "cockpit.context_xray", seq: 1, context_revision: 1, window_limit: 200, total_tokens: 100, cache_hit_ratio: 0.75,
  buckets: [
    { kind: "rules", tokens: 10, items: [] },
    { kind: "plan", tokens: 10, items: [] },
    { kind: "memory", tokens: 30, items: [{ id: "mem-1", tokens: 30, stale: true, excludable: true }] },
    { kind: "files", tokens: 40, items: [{ path: "src/main.ts", tokens: 40, pinned: true }] },
    { kind: "history", tokens: 10, items: [] },
  ],
  system_prompt_layers: [
    ["mode_contract"], ["truth_and_cockpit"], ["tools", "rules", "docs"],
    ["role_template", "role_charter", "workflow_node"], ["project_context"], ["skills"], ["cwd", "memory"],
  ].map((sections, index) => ({
    layer: index + 1, cache: index < 3 ? "CACHED_PREFIX" : "DYNAMIC_SUFFIX", tokens: (index + 1) * 10,
    sections,
  })),
};

describe("Context X-Ray", () => {
  it("routes an unscoped daemon report to the startup Space and retains scoped file attribution", () => {
    createRoot(dispose => {
      cleanups.push(dispose);
      const cockpit = createLiveCockpit();
      cockpit.onEvent(contextEvent);
      expect(cockpit.contextReport("other", "startup")).toBeUndefined();
      expect(cockpit.contextReport("startup", "startup")).toBe(contextEvent);
      const next = { ...contextEvent, space_id: "other", seq: 2 };
      cockpit.onEvent(next);
      expect(cockpit.contextReport("other", "startup")).toBe(next);
      expect(cockpit.contextReport("startup", "startup")).toBe(contextEvent);

      const file = { space_id: "startup", path: "src/main.ts", work_uid: "work-a" };
      cockpit.onEvent({ ...file, seq: 3, type: "cockpit.file_touch", touch: "modified" });
      cockpit.onEvent({ ...file, seq: 4, type: "cockpit.file_touch", touch: "verified" });
      expect(cockpit.fileFootprints("startup")?.get(file.path)).toEqual({ workIds: new Set(["work-a"]), verified: true });
      expect(cockpit.fileFootprints("other")).toBeUndefined();
      cockpit.onEvent({ ...file, seq: 5, type: "workspace.fs_changed", op: "write" });
      expect(cockpit.fileFootprints("startup")?.get(file.path)).toEqual({ workIds: new Set(["work-a"]), verified: false });
      cockpit.reset();
      expect(cockpit.contextReport("startup", "startup")).toBeUndefined();
      expect(cockpit.fileFootprints("startup")).toBeUndefined();
    });
  });

  it("MAW-12 renders live bucket shares, ordered prompt layers and cache use, then applies memory and pin choices", async () => {
    const calls = vi.fn(async (_route: string, options?: { body?: unknown }) => ({ ok: true, ...(options?.body as object) }));
    const command = vi.fn();
    const host = mount(() => createComponent(ContextXRayPanel, {
      locale: "en", spaceId: "sp_example", wireReport: contextEvent, request: calls as IdeTransport, onCommand: command,
    }));
    expect(contextBucketShare(contextReportFromEvent(contextEvent), "memory")).toBe(30);
    expect(host.querySelector('[data-context-share="memory"]')?.textContent).toContain("30%");
    const layers = [...host.querySelectorAll<HTMLLIElement>(".cockpit-prompt-layers li")];
    expect(layers.map(layer => layer.value)).toEqual([1, 2, 3, 4, 5, 6, 7]);
    const promptTypes = ["mode", "truth", "tools", "role", "project", "skills", "workspace"] as const;
    for (const [index, layer] of layers.entries()) {
      const expected = contextEvent.system_prompt_layers[index]!;
      expect(layer.querySelector("strong")?.textContent).toBe(translator.t(`cockpit.prompt.${promptTypes[index]!}`));
      expect(layer.textContent).toContain(`${expected.tokens} tokens`);
      expect(layer.querySelector("[data-prompt-cache]")?.getAttribute("data-prompt-cache")).toBe(expected.cache);
      expect(layer.querySelector("code")?.textContent).toBe(expected.sections.join(", "));
    }
    expect(host.textContent).toContain("75%");
    const memory = host.querySelector('[data-memory-id="mem-1"]')!;
    button(memory, "Exclude memory").click();
    await vi.waitFor(() => expect(host.querySelector('[data-memory-id="mem-1"]')?.getAttribute("data-excluded")).toBe("true"));
    expect(calls).toHaveBeenCalledWith("/api/v1/spaces/sp_example/context/exclude-memory", expect.objectContaining({
      method: "POST", body: { memory_id: "mem-1", excluded: true },
    }));
    const file = host.querySelector('[data-context-file="src/main.ts"]')!;
    button(file, "Unpin").click();
    await vi.waitFor(() => expect(calls).toHaveBeenCalledWith("/api/v1/spaces/sp_example/context/pin", expect.objectContaining({
      method: "POST", body: { path: "src/main.ts", pinned: false },
    })));
    button(host, "Compact").click();
    expect(command).toHaveBeenCalledWith("/compact");
  });
});

const patch = "diff --git a/src/main.ts b/src/main.ts\n--- a/src/main.ts\n+++ b/src/main.ts\n@@ -1 +1 @@\n-export const x = 1;\n+export const x = 2;\n";
const fileDiff = { path: "src/main.ts", status: "modified", additions: 1, deletions: 1, verified: false, patch,
  hunks: [{ hunk_id: "h_123", old_start: 1, old_lines: 1, new_start: 1, new_lines: 1, patch: patch.slice(patch.indexOf("@@")) }] };

function changesRequest(route: string) {
  if (route.includes("/git/status")) return { branch: "main", ahead: 0, behind: 0,
    changelists: [{ id: "worktree", label: "Unstaged", files: [fileDiff] }] };
  if (route.includes("/git/diff")) return { groups: [{ title: "Worktree", summary: "1 file", files: [fileDiff] }] };
  if (route.endsWith("/git/hunk")) return { ok: true, undo_id: "undo-123" };
  if (route.endsWith("/git/undo")) return { ok: true };
  throw new Error(`Unexpected request: ${route}`);
}

describe("Changes hunk review", () => {
  it.each(["Stage", "Revert"])("uses the daemon's hunk ID and undo ID for %s without duplicating Accept", async label => {
    const calls = vi.fn(async (route: string, _options?: unknown) => changesRequest(route));
    const host = mount(() => createComponent(ChangesDiffPanel, { spaceId: "sp_example", request: calls as IdeTransport }));
    await vi.waitFor(() => expect(button(host, label)).toBeDefined());
    expect([...host.querySelectorAll("button")].some(el => el.textContent?.trim() === "Accept")).toBe(false);
    button(host, label).click();
    await vi.waitFor(() => expect(button(host, "Undo")).toBeDefined());
    expect(calls).toHaveBeenCalledWith("/api/v1/spaces/sp_example/git/hunk", expect.objectContaining({
      method: "POST", body: { path: "src/main.ts", hunk_id: "h_123", action: label.toLowerCase() },
    }));
    button(host, "Undo").click();
    await vi.waitFor(() => expect(calls).toHaveBeenCalledWith("/api/v1/spaces/sp_example/git/undo", expect.objectContaining({
      method: "POST", body: { undo_id: "undo-123" },
    })));
  });

  it("renders localized zh-CN labels in ChangesDiffPanel and FourLayerAcceptance", async () => {
    const zh = createTranslator("zh-CN");
    const calls = vi.fn(async (route: string) => changesRequest(route));
    const host = mount(() => createComponent(ChangesDiffPanel, {
      spaceId: "sp_example", request: calls as IdeTransport, locale: "zh-CN",
      t: (name, args) => zh.t(name as Parameters<typeof zh.t>[0], args),
    }));
    await vi.waitFor(() => expect(button(host, zh.t("ide.changes.hunk.stage"))).toBeDefined());
    expect(host.querySelector("section")?.getAttribute("aria-label")).toBe(zh.t("ide.changes.title"));
    expect(button(host, zh.t("ide.changes.hunk.revert"))).toBeDefined();
    expect(button(host, zh.t("ide.changes.commit_open"))).toBeDefined();

    const acceptance = mount(() => createComponent(FourLayerAcceptance, {
      data: { verification: "passed", settlement: "accepted", build: "passed", unitTest: "passed" }, locale: "zh-CN",
    }));
    expect(acceptance.querySelector('[data-layer="acceptance"] dd')?.textContent).toBe(zh.t("cockpit.settlement.accepted"));
  });

  it("expires a hunk undo toast after ten seconds", async () => {
    vi.useFakeTimers();
    const calls = vi.fn(async (route: string) => changesRequest(route));
    const host = mount(() => createComponent(ChangesDiffPanel, { spaceId: "sp_example", request: calls as IdeTransport }));
    await vi.advanceTimersByTimeAsync(0);
    button(host, "Stage").click();
    await vi.advanceTimersByTimeAsync(0);
    expect(button(host, "Undo")).toBeDefined();
    await vi.advanceTimersByTimeAsync(9_999);
    expect(button(host, "Undo")).toBeDefined();
    await vi.advanceTimersByTimeAsync(1);
    expect(host.querySelector('[aria-label="Git undo notifications"]')).toBeNull();
  });

  it("marks file and message locations when Secret Shield blocks a commit", async () => {
    const calls = vi.fn(async (route: string, _options?: unknown) => {
      if (!route.endsWith("/git/commit")) return changesRequest(route);
      throw new DaemonError("E_SECRET_DETECTED", 422, { locations: [{ path: "src/main.ts", line: 1 }, { path: "<commit-message>", line: 2 }] });
    });
    const openFile = vi.fn();
    const host = mount(() => createComponent(ChangesDiffPanel, { spaceId: "sp_example", request: calls as IdeTransport, onOpenFile: openFile }));
    await vi.waitFor(() => expect(button(host, "Commit…").disabled).toBe(false));
    button(host, "Commit…").click();
    const dialog = document.querySelector<HTMLElement>('[role="dialog"]')!;
    const message = dialog.querySelector("textarea")!;
    typeInto(message, "Review the changes");
    button(dialog, "Commit selected files").click();
    await vi.waitFor(() => expect(dialog.querySelector('[role="alert"]')?.textContent).toContain("Secret Shield"));
    expect(calls).toHaveBeenLastCalledWith("/api/v1/spaces/sp_example/git/commit", expect.objectContaining({
      method: "POST", body: { message: "Review the changes", files: ["src/main.ts"], run_secret_shield: true },
    }));
    expect([...dialog.querySelectorAll("mark")].map(mark => mark.textContent)).toEqual(["src/main.ts:1", "Commit message:2"]);
    expect(message.getAttribute("aria-invalid")).toBe("true");
    button(dialog, "Open file").click();
    expect(openFile).toHaveBeenCalledWith("src/main.ts", 1);
  });

  it("batches multiple comments into one precise hunk anchor and opens blamed lines", async () => {
    const calls = vi.fn(async (route: string) => {
      if (route.includes("/git/blame?")) return [{ start_line: 1, end_line: 2, sha: "e5a1d550c314a2ebae8d14350f374ce29d0f9941",
        author: "Reviewer", timestamp: "2026-12-06T00:00:00Z", summary: "Add fixture" }];
      return changesRequest(route);
    });
    const onFeedback = vi.fn(async (_text: string, _anchors: unknown) => undefined);
    const onOpenFile = vi.fn();
    const host = mount(() => createComponent(ChangesDiffPanel, {
      spaceId: "sp_example", request: calls as IdeTransport, onFeedback, onOpenFile,
    }));
    await vi.waitFor(() => expect(button(host, "Comment on line…")).toBeDefined());
    for (const note of ["Validate the input", "Cover the empty case"]) {
      button(host, "Comment on line…").click();
      typeInto(host.querySelector('textarea[name="note"]')!, note);
      button(host, "Add comment").click();
    }
    button(host, "Send 2 comments to Agent").click();
    await vi.waitFor(() => expect(onFeedback).toHaveBeenCalledOnce());
    const [[text, anchors]] = onFeedback.mock.calls;
    expect(text).toContain("src/main.ts:1 (new, h_123)\nValidate the input");
    expect(text).toContain("src/main.ts:1 (new, h_123)\nCover the empty case");
    expect(anchors).toEqual([{ kind: "diff_hunk", path: "src/main.ts", hunk_id: "h_123" }]);

    button(host, "Blame").click();
    await vi.waitFor(() => expect(host.querySelector("table")?.textContent).toContain("Reviewer"));
    expect(calls).toHaveBeenCalledWith("/api/v1/spaces/sp_example/git/blame?path=src%2Fmain.ts", expect.any(Object));
    button(host, "1–2").click();
    expect(onOpenFile).toHaveBeenCalledWith("src/main.ts", 1);
  });
});

describe("Search Everywhere", () => {
  it("highlights fuzzy matches, supports arrow selection, and puts the chosen result first on reopen", () => {
    const setItem = vi.fn();
    vi.stubGlobal("localStorage", { getItem: () => null, setItem });
    const [open, setOpen] = createSignal(true);
    const chooseFirst = vi.fn();
    const chooseSecond = vi.fn();
    mount(() => createComponent(SearchEverywhere, {
      get open() { return open(); }, onOpenChange: setOpen,
      t: (name, args) => translator.t(name as Parameters<typeof translator.t>[0], args),
      entries: [
        { id: "one", label: "refreshGuard", category: "Files", onSelect: chooseFirst },
        { id: "two", label: "refreshGuardTests", category: "Files", onSelect: chooseSecond },
      ],
    }));
    for (const label of ["All", "Files", "Symbols", "Works & Sessions", "Actions", "Settings"]) expect(button(document, label)).toBeDefined();
    const input = document.querySelector<HTMLInputElement>('[role="combobox"]')!;
    typeInto(input, "rG");
    const options = [...document.querySelectorAll('[role="option"]')];
    expect(options.map(option => option.querySelector("span")?.textContent)).toEqual(["refreshGuard", "refreshGuardTests"]);
    expect(options.every(option => option.querySelector("mark"))).toBe(true);
    input.dispatchEvent(key("ArrowDown", { bubbles: true }));
    input.dispatchEvent(key("Enter", { bubbles: true }));
    expect(chooseSecond).toHaveBeenCalledOnce();
    expect(chooseFirst).not.toHaveBeenCalled();
    expect(setItem).toHaveBeenCalledWith("kiana.search.recent", '["Files:two"]');
    setOpen(true);
    expect(document.querySelector('[role="option"][aria-selected="true"]')?.textContent).toContain("refreshGuardTests");
  });

  it("caches workspace tree across reopens when revision is unchanged and refetches on revision bump", async () => {
    const [open, setOpen] = createSignal(true);
    const [revision, setRevision] = createSignal(1);
    const transport = vi.fn(async (route: string) => {
      if (route.includes("/tree?")) return [{ path: "src/main.ts", kind: "file" }];
      return [];
    });
    mount(() => createComponent(SearchEverywhere, {
      get open() { return open(); }, onOpenChange: setOpen, entries: [],
      t: (name, args) => translator.t(name as Parameters<typeof translator.t>[0], args),
      space: { space_id: "sp_cache", root_path: "/workspace", trusted: true },
      connected: true, get revision() { return revision(); }, transport: transport as IdeTransport,
    }));
    await vi.waitFor(() => expect(transport).toHaveBeenCalledTimes(1));
    setOpen(false);
    setOpen(true);
    await Promise.resolve();
    expect(transport).toHaveBeenCalledTimes(1);
    setRevision(2);
    await vi.waitFor(() => expect(transport).toHaveBeenCalledTimes(2));
  });
});

describe("workspace search API", () => {
  it("previews the exact selected patch with pinned ETags and forwards the undo token", async () => {
    const files = [{ path: "src/main.ts", replacements: 1, patch }];
    const token = "replace-123";
    const calls = vi.fn(async (route: string, options?: { body?: unknown }) => {
      if (route.includes("/search?")) return [{ path: "src/main.ts", matches: [{ line: 1 }] }];
      if (route.includes("/file?")) return { etag: "original" };
      if (route.endsWith("/undo")) return { ok: true, files: [{ path: "src/main.ts", etag: "original" }] };
      const dry_run = (options?.body as { dry_run: boolean }).dry_run;
      return { dry_run, replacements: 1, files, ...(dry_run ? {} : { undo_token: token }) };
    });
    const request = calls as IdeTransport;
    const target = { q: "1", replacement: "2", glob: "*.ts" };
    const preview = await previewWorkspaceReplace(request, "sp_example", target);
    expect(preview.files).toEqual(files);
    expect(calls.mock.calls.map(([route, options]) => [route, options?.body])).toEqual([
      ["/api/v1/spaces/sp_example/search?q=1&regex=false&case=true&glob=*.ts&limit=2000", undefined],
      ["/api/v1/spaces/sp_example/replace", { q: "1", replacement: "2", files: ["src/main.ts"], dry_run: true, expected_etags: {} }],
      ["/api/v1/spaces/sp_example/file?path=src%2Fmain.ts", undefined],
      ["/api/v1/spaces/sp_example/replace", { q: "1", replacement: "2", files: ["src/main.ts"], dry_run: true, expected_etags: { "src/main.ts": "original" } }],
    ]);
    const applied = await applyWorkspaceReplace(request, preview);
    expect(calls).toHaveBeenLastCalledWith("/api/v1/spaces/sp_example/replace", expect.objectContaining({ method: "POST", body: {
      q: "1", replacement: "2", files: ["src/main.ts"], dry_run: false, expected_etags: { "src/main.ts": "original" },
    } }));
    expect(applied.undo_token).toBe(token);
    await undoWorkspaceReplace(request, "sp_example", applied.undo_token!);
    expect(calls).toHaveBeenLastCalledWith("/api/v1/spaces/sp_example/replace/undo", { method: "POST", body: { undo_token: token } });
  });

  it("parses workspace symbol locations and converts UTF-8 search offsets for navigation", async () => {
    const request = vi.fn(async () => ({ jsonrpc: "2.0", id: "workspace-search", result: [
      { name: "main", location: { uri: "file:///work/my%20project/src/main.ts", range: { start: { line: 2, character: 4 } } } },
      { name: "other", location: { uri: "file:///work/elsewhere/main.ts" } },
    ] }));
    await expect(searchWorkspaceSymbols(request as IdeTransport, "sp_example", "/work/my project", "src/main.ts", "main")).resolves.toEqual([
      { name: "main", path: "src/main.ts", line: 3, column: 5 },
    ]);
    expect(request).toHaveBeenCalledWith("/api/v1/spaces/sp_example/lsp/request", expect.objectContaining({ method: "POST", body: {
      uri: "file:///work/my%20project/src/main.ts", request: { jsonrpc: "2.0", id: "workspace-search", method: "workspace/symbol", params: { query: "main" } },
    } }));
    expect(workspaceMatchParts({ line: 1, col: 7, preview: "你好ab", submatches: [{ start: 6, end: 8 }] })).toEqual({
      column: 3, parts: [{ text: "你好", matched: false }, { text: "ab", matched: true }],
    });
  });
});

describe("replace in workspace", () => {
  it("opens from the keyboard, shows a server patch before writing, and undoes from the toast", async () => {
    const files = [{ path: "src/main.ts", replacements: 1, patch }];
    const calls = vi.fn(async (route: string, options?: { body?: unknown }) => {
      if (route.includes("/search?")) return [];
      if (route.includes("/file?")) return { etag: "original" };
      if (route.endsWith("/undo")) return { ok: true, files: [{ path: "src/main.ts", etag: "original" }] };
      const dry_run = (options?.body as { dry_run: boolean }).dry_run;
      return { dry_run, replacements: 1, files, ...(dry_run ? {} : { undo_token: "toast-undo" }) };
    });
    const onMutated = vi.fn();
    mount(() => createComponent(WorkbenchSearch, {
      t: (name, args) => translator.t(name as Parameters<typeof translator.t>[0], args), entries: [],
      space: { space_id: "sp_example", root_path: "/workspace", trusted: true }, transport: calls as IdeTransport, onMutated,
    }));
    window.dispatchEvent(key("R", { code: "KeyR", ctrlKey: true, shiftKey: true, cancelable: true }));
    const dialog = document.querySelector<HTMLElement>('[role="dialog"]')!;
    expect(dialog.textContent).toContain("Replace in Workspace");
    const [find, replace] = dialog.querySelectorAll("input");
    typeInto(find, "1");
    typeInto(replace, "2");
    button(dialog, "Preview replacement").click();
    await vi.waitFor(() => expect(dialog.querySelector("pre")?.textContent).toBe(patch));
    expect(calls.mock.calls.filter(([route]) => route.endsWith("/replace")).map(([, options]) => options?.body))
      .toEqual([expect.objectContaining({ dry_run: true }), expect.objectContaining({ dry_run: true })]);
    button(dialog, "Apply replacement").click();
    await vi.waitFor(() => expect(button(document, "Undo all replacements")).toBeDefined());
    button(document, "Undo all replacements").click();
    await vi.waitFor(() => expect(onMutated.mock.calls).toEqual([["sp_example"], ["sp_example"]]));
    expect(calls).toHaveBeenCalledWith("/api/v1/spaces/sp_example/replace/undo", { method: "POST", body: { undo_token: "toast-undo" } });
  });
});

describe("IDE transport", () => {
  it("only sends credentials to a validated loopback origin and preserves Secret Shield locations", async () => {
    const locations = [{ path: "src/main.ts", line: 9 }];
    const fetch = vi.fn<typeof globalThis.fetch>().mockResolvedValue(new Response(JSON.stringify({ code: "E_SECRET_DETECTED", locations }), {
      status: 422, headers: { "Content-Type": "application/json" },
    }));
    vi.stubGlobal("fetch", fetch);
    const request = createIdeTransport(async () => ({ base_url: "http://127.0.0.1:1421", token: "test-token" }));
    const route = ideSpaceRoute("sp/example", "git/commit");
    await expect(request(route, { method: "POST", body: {} })).rejects.toMatchObject({
      code: "E_SECRET_DETECTED", status: 422, details: { locations },
    });
    expect(fetch).toHaveBeenCalledWith("http://127.0.0.1:1421/api/v1/spaces/sp%2Fexample/git/commit", expect.objectContaining({
      method: "POST", credentials: "omit", redirect: "error",
    }));
    expect(new Headers(fetch.mock.calls[0][1]?.headers).get("Authorization")).toBe("Bearer test-token");
    const unsafe = createIdeTransport(async () => ({ base_url: "http://example.test", token: "test-token" }));
    await expect(unsafe(route)).rejects.toBeInstanceOf(DaemonError);
    expect(fetch).toHaveBeenCalledTimes(1);
  });
});
