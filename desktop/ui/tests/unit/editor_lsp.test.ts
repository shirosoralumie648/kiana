import { afterEach, describe, expect, it, vi } from "vitest";
import { createComponent, createSignal } from "solid-js";
import { render } from "solid-js/web";
import { KianaDaemonClient } from "../../src/api/kianaClient.ts";
import { LspBridge, liveLspCapabilities } from "../../src/api/lspBridge.ts";
import { DaemonError } from "../../src/api/kianaWire.ts";
import type { AgentFileHunk, DaemonEvent, FileReadResponse, FileWriteResponse, SpaceInfo } from "../../src/api/kianaWire.ts";
import { createTranslator } from "../../src/i18n/index.ts";
import type { MessageKey } from "../../src/i18n/index.ts";
import type { Translator } from "../../src/i18n/index.ts";
import { agentGutterDecorations, selectionAnchor } from "../../src/ide/editor/editorAnchors.ts";
import { EditorCooperation } from "../../src/ide/editor/EditorCooperation.tsx";
import { layoutBounds, removeGroup, splitLayout } from "../../src/ide/editor/editorLayout.ts";
import type { MonacoHostProps } from "../../src/ide/editor/MonacoHost.tsx";
import { MonacoMerge } from "../../src/ide/editor/MonacoMerge.tsx";
import { SplitContainer } from "../../src/ide/editor/SplitContainer.tsx";
import { createLiveWorkspace } from "../../src/ide/liveWorkspace.tsx";
import { diagnosticFileRange } from "../../src/ide/panels/ProblemsVerifyPanel.tsx";
import { symbolBreadcrumbs, symbolPosition } from "../../src/ide/panels/StructurePanel.tsx";
import { createEditorStore, editBuffer, previewReason, refreshBuffer, resolveBuffer, writeConflict } from "../../src/state/editorStore.ts";

vi.mock("../../src/ide/editor/MonacoHost.tsx", async () => {
  const { createEffect } = await import("solid-js");
  return { MonacoHost(props: MonacoHostProps) {
    const editor = document.createElement("textarea");
    editor.setAttribute("aria-label", props.path);
    createEffect(() => { editor.value = props.text; });
    editor.addEventListener("input", () => props.onChange(editor.value));
    return editor;
  } };
});

const path = "src/a b.rs";
const uri = "file:///test%20root/src/a%20b.rs";
const endpoint = { base_url: "http://127.0.0.1:4800", token: "test-bearer-token" };
const dir = "/api/v1/spaces/main/lsp";
const point = { line: 0, character: 2 };
const range = { start: point, end: { line: 0, character: 5 } };
const location = { uri, range };
const hunk: AgentFileHunk = { kind: "add", start_line: 1, end_line: 1, worker: "Worker 1", step_label: "Step 3" };
const symbol = { name: "func", kind: 12, range, selectionRange: range };
const hover = { contents: ["**func**", { language: "rust", value: "fn func()" }], range };
const completion = { label: "func", data: { resolve: "func" } };
const edit = { changes: { [uri]: [{ range, newText: "correct" }] } };
const codeAction = { title: "Fix type mismatch", kind: "quickfix", data: { id: 7 } };
const responses: Record<string, unknown> = {
  "textDocument/hover": hover,
  "textDocument/definition": [location],
  "textDocument/implementation": [location],
  "textDocument/references": [location],
  "textDocument/documentSymbol": [symbol],
  "workspace/symbol": [{ name: "func", kind: 12, location }],
  "textDocument/typeDefinition": [location],
  "textDocument/completion": { items: [completion], isIncomplete: false },
  "completionItem/resolve": { ...completion, detail: "Resolved signature" },
  "textDocument/prepareRename": { range, placeholder: "func" },
  "textDocument/rename": edit,
  "textDocument/codeAction": [codeAction],
  "codeAction/resolve": { ...codeAction, edit },
};

function file(etag: string, content: string, extra: Partial<FileReadResponse> = {}): FileReadResponse {
  return { path, content, etag, encoding: "utf-8", eol: "lf", language_id: "rust",
    size_bytes: content.length, truncated: false, agent_hunks: [], ...extra };
}

function conflict() {
  return new DaemonError("E_ETAG_CONFLICT", 409, { disk_etag: "E2", disk_content: "agent\n" });
}

function bridge(transport?: "websocket" | "http") {
  return new LspBridge({ spaceId: "main", rootPath: "/test root", endpoint, transport });
}

afterEach(() => {
  vi.useRealTimers();
  vi.unstubAllGlobals();
});

describe("ETag editor state", () => {
  it("refreshes a clean buffer and retains fresh disk metadata and Agent hunks", () => {
    const clean = refreshBuffer(undefined, file("E1", "original\n"));
    const disk = file("E2", "agent\n", { agent_hunks: [hunk] });
    expect(refreshBuffer(clean, disk)).toEqual({ kind: "clean", text: "agent\n", base: disk });
    expect(editBuffer(editBuffer(clean, "draft\n"), clean.text)).toEqual(clean);
  });

  it("rebases explicit conflict choices without losing either snapshot before resolution", () => {
    const base = file("E1", "original\n");
    const local = editBuffer(refreshBuffer(undefined, base), "draft\n");
    const disk = file("E2", "agent\n");
    const next = refreshBuffer(local, disk);
    expect(next).toMatchObject({ kind: "conflict", text: "draft\n", base, disk: { etag: "E2", content: "agent\n" } });
    expect(resolveBuffer(next, "local")).toEqual({ kind: "dirty", base: disk, text: "draft\n" });
    expect(resolveBuffer(next, "disk")).toEqual({ kind: "clean", base: disk, text: "agent\n" });
    expect(resolveBuffer(next, { text: "merged\n" })).toEqual({ kind: "dirty", base: disk, text: "merged\n" });
    expect(refreshBuffer(next, base)).toEqual(local);
    expect(refreshBuffer(local, file("E3", local.text)).kind).toBe("clean");
  });

  it("retains the draft on 409 and only allows a rebase after validating the disk preview", async () => {
    const readFile = vi.fn().mockResolvedValueOnce(file("E1", "original\n"))
      .mockRejectedValueOnce(new Error("transient read failure"))
      .mockResolvedValueOnce(file("E2", "agent\n"))
      .mockResolvedValue(file("E3", "draft\n"));
    const writeFile = vi.fn().mockRejectedValueOnce(conflict()).mockResolvedValueOnce({ etag: "E3" });
    const onSaved = vi.fn();
    const store = createEditorStore({ spaceId: "main", client: { readFile, writeFile }, connected: () => true, onSaved });
    store.open(path);
    await vi.waitFor(() => expect(store.files().get(path)?.buffer?.kind).toBe("clean"));
    store.edit(path, "draft\n");
    await store.save(path);
    expect(writeFile).toHaveBeenNthCalledWith(1, "main", { path, content: "draft\n", expected_etag: "E1" });
    expect(store.files().get(path)?.buffer).toMatchObject({ kind: "conflict", text: "draft\n", disk: { etag: "E2" } });
    expect(onSaved).not.toHaveBeenCalled();
    store.resolve(path, "E2", "local");
    expect(store.files().get(path)?.buffer?.kind).toBe("conflict");
    await store.refresh(path);
    store.resolve(path, "obsolete", "disk");
    expect(store.files().get(path)?.buffer?.kind).toBe("conflict");
    store.resolve(path, "E2", "local");
    await store.save(path);
    expect(writeFile).toHaveBeenNthCalledWith(2, "main", { path, content: "draft\n", expected_etag: "E2" });
    expect(onSaved).toHaveBeenCalledWith(path, "draft\n");
    expect(store.files().get(path)?.buffer).toMatchObject({ kind: "clean", base: { etag: "E3" } });
  });

  it("handles both live event variants and preserves typing during a write", async () => {
    const readFile = vi.fn().mockResolvedValue(file("E1", "original\n"));
    let finish!: (value: FileWriteResponse) => void;
    const writeFile = vi.fn(() => new Promise<FileWriteResponse>(resolve => { finish = resolve; }));
    const store = createEditorStore({ spaceId: "main", client: { readFile, writeFile }, connected: () => true });
    store.open(path);
    await vi.waitFor(() => expect(store.files().get(path)?.buffer?.kind).toBe("clean"));
    readFile.mockResolvedValue(file("E2", "agent\n", { agent_hunks: [hunk] }));
    store.onEvent({ type: "workspace.fs_changed", seq: 13, space_id: "main", path });
    await vi.waitFor(() => expect(store.files().get(path)?.buffer?.text).toBe("agent\n"));
    store.edit(path, "draft\n");
    readFile.mockResolvedValue(file("E3", "agent again\n", { agent_hunks: [hunk] }));
    store.onEvent({ type: "cockpit.file_touch", seq: 14, data: { space_id: "main", path, hunks: [hunk], touch: "conflict" } });
    await vi.waitFor(() => expect(store.files().get(path)).toMatchObject({ stale: true, hunks: [hunk], buffer: { kind: "conflict" } }));
    store.resolve(path, "E3", "local");
    const save = store.save(path);
    store.edit(path, "new typing\n");
    readFile.mockResolvedValue(file("E4", "draft\n"));
    finish({ etag: "E4" });
    await save;
    expect(store.files().get(path)?.buffer).toMatchObject({ kind: "dirty", text: "new typing\n", base: { etag: "E4", content: "draft\n" } });
  });

  it("keeps large and binary previews read-only and protects a draft when disk switches to binary", () => {
    expect(previewReason(file("E1", "part", { truncated: true }))).toBe("large");
    const binary = file("E2", "binary\0data");
    expect(previewReason(binary)).toBe("binary");
    const binaryBuffer = refreshBuffer(undefined, binary);
    expect(editBuffer(binaryBuffer, "replacement")).toBe(binaryBuffer);
    const local = editBuffer(refreshBuffer(undefined, file("E1", "text")), "draft");
    const current = refreshBuffer(local, binary);
    expect(resolveBuffer(current, "local")).toBe(current);
    expect(resolveBuffer(current, "disk")).toEqual(binaryBuffer);
    expect(writeConflict(local, new DaemonError("E_FILE_CHANGED", 409))).toBeUndefined();
  });
});

describe("live LSP wire contract", () => {
  it("maps every live query to JSON-RPC HTTP with zero-based positions and workspace anchor", async () => {
    const fetch = vi.fn(async (_url: string, init: RequestInit) => {
      const body = JSON.parse(String(init.body));
      const frame = body.request ?? body;
      return Response.json({ jsonrpc: "2.0", id: frame.id, result: responses[frame.method] });
    });
    vi.stubGlobal("fetch", fetch);
    const client = bridge("http");
    expect(client.uriForPath(path)).toBe(uri);
    expect(client.pathForUri(uri)).toBe(path);
    expect(client.pathForUri("file:///test%20root-other/leak.rs")).toBeUndefined();
    expect(client.pathForUri("file:///test%20root/src/..%2foutside.rs")).toBeUndefined();
    expect(() => client.uriForPath("../outside.rs")).toThrow("E_PATH_OUTSIDE_WORKSPACE");
    expect(await client.hover(path, point)).toEqual(hover);
    expect(await client.definition(path, point)).toEqual([location]);
    expect(await client.implementation(path, point)).toEqual([location]);
    expect(await client.references(path, point, true)).toEqual([location]);
    expect(await client.documentSymbols(path)).toEqual([symbol]);
    expect(await client.workspaceSymbols(path, "func")).toEqual(responses["workspace/symbol"]);
    expect(await client.typeDefinition(path, point)).toEqual([location]);
    expect(await client.completion(path, point, { triggerKind: 2, triggerCharacter: "." })).toEqual(responses["textDocument/completion"]);
    expect(await client.resolveCompletion(path, completion)).toEqual(responses["completionItem/resolve"]);
    expect(await client.prepareRename(path, point)).toEqual({ range, placeholder: "func" });
    expect(await client.rename(path, point, "correct")).toEqual(edit);
    const context = { diagnostics: [], only: ["quickfix"], triggerKind: 1 };
    expect(await client.codeActions(path, range, context)).toEqual([codeAction]);
    expect(await client.resolveCodeAction(path, codeAction)).toEqual({ ...codeAction, edit });
    expect(fetch.mock.calls.map(([url, init]) => [url, init.method, new Headers(init.headers).get("Authorization")]))
      .toEqual(Array(13).fill([endpoint.base_url + dir + "/request", "POST", "Bearer " + endpoint.token]));
    const bodies = fetch.mock.calls.map(([, init]) => JSON.parse(String(init.body)));
    expect(bodies[0]).toEqual({
      jsonrpc: "2.0", id: "lsp-1", method: "textDocument/hover", params: { position: point, textDocument: { uri } },
    });
    expect(bodies[3].params.context).toEqual({ includeDeclaration: true });
    expect(bodies[4].params).toEqual({ textDocument: { uri } });
    expect(bodies[5]).toEqual({ uri, request: { jsonrpc: "2.0", id: "lsp-6", method: "workspace/symbol", params: { query: "func" } } });
    expect(bodies[8]).toEqual({ uri, request: { jsonrpc: "2.0", id: "lsp-9", method: "completionItem/resolve", params: completion } });
    expect(bodies[10].params).toEqual({ textDocument: { uri }, position: point, newName: "correct" });
    expect(bodies[11].params).toEqual({ textDocument: { uri }, range, context });
    expect(bodies[12]).toEqual({ uri, request: { jsonrpc: "2.0", id: "lsp-13", method: "codeAction/resolve", params: codeAction } });
    expect(liveLspCapabilities).toMatchObject({ completion: true, typeDefinition: true, rename: true,
      diagnostics: true, documentSync: true, codeAction: true });
    client.dispose();
  });

  it("uses a ticketed socket and debounces versioned edits in lifecycle order", async () => {
    vi.useFakeTimers();
    type Frame = { id?: string; method?: string; params?: unknown };
    const frames: Frame[] = [];
    const sockets: string[] = [];
    class Socket {
      readyState = 0;
      onopen?: () => void;
      onmessage?: (message: { data: string }) => void;
      constructor(url: string) {
        sockets.push(url);
        queueMicrotask(() => { this.readyState = 1; this.onopen?.(); });
      }
      send(raw: string) {
        const frame: Frame = JSON.parse(raw);
        frames.push(frame);
        if (frame.id && frame.method) this.onmessage?.({
          data: JSON.stringify({ jsonrpc: "2.0", id: frame.id, result: responses[frame.method] }),
        });
      }
      close() { this.readyState = 3; }
    }
    vi.stubGlobal("WebSocket", Socket);
    const fetch = vi.fn(async () => Response.json({ ticket: "one-time" }));
    vi.stubGlobal("fetch", fetch);
    const client = bridge("websocket");
    client.openDocument(path, "rust", "let a\n");
    expect(await client.hover(path, point)).toEqual(hover);
    const first = { range: { start: { line: 0, character: 5 }, end: { line: 0, character: 5 } }, text: "b" };
    const second = { range: { start: { line: 0, character: 6 }, end: { line: 0, character: 6 } }, text: "c" };
    client.changeDocument(path, [first]);
    await vi.advanceTimersByTimeAsync(100);
    client.changeDocument(path, [second]);
    await vi.advanceTimersByTimeAsync(119);
    expect(frames.some(frame => frame.method === "textDocument/didChange")).toBe(false);
    await vi.advanceTimersByTimeAsync(1);
    client.saveDocument(path, "let abc\n");
    client.closeDocument(path);
    expect(await client.workspaceSymbols(path, "func")).toEqual(responses["workspace/symbol"]);
    expect(fetch).toHaveBeenCalledTimes(1);
    expect(fetch).toHaveBeenCalledWith(endpoint.base_url + "/events/ticket", expect.objectContaining({ method: "POST" }));
    expect(sockets).toEqual([`ws://127.0.0.1:4800${dir}?ticket=one-time`]);
    expect(frames[0]).toEqual({ uri, language_id: "rust" });
    const notifications = frames.filter(frame => frame.method && !frame.id);
    expect(notifications.map(frame => frame.method)).toEqual(["textDocument/didOpen", "textDocument/didChange", "textDocument/didSave", "textDocument/didClose"]);
    expect(notifications[1].params).toEqual({ textDocument: { uri, version: 3 }, contentChanges: [first, second] });
    expect(notifications[2].params).toEqual({ textDocument: { uri }, text: "let abc\n" });
    expect(frames.at(-1)?.params).toEqual({ query: "func" });
    client.dispose();
  });

  it("falls back to authenticated HTTP after a failed socket ticket and preserves host errors", async () => {
    vi.stubGlobal("WebSocket", class {});
    const fetch = vi.fn(async (url: string, init: RequestInit) => {
      if (url.endsWith("/events/ticket")) return Response.json({ code: "E_TOKEN_INVALID" }, { status: 401 });
      const frame = JSON.parse(String(init.body));
      return Response.json({ jsonrpc: "2.0", id: frame.id,
        error: { code: -32000, data: { code: "E_LSP_UNAVAILABLE", status: 503 } } }, { status: 503 });
    });
    vi.stubGlobal("fetch", fetch);
    const client = bridge("websocket");
    await expect(client.definition(path, point)).rejects.toMatchObject({ code: "E_LSP_UNAVAILABLE", status: 503 });
    expect(fetch.mock.calls.map(([url]) => url)).toEqual([endpoint.base_url + "/events/ticket", endpoint.base_url + dir + "/request"]);
    client.dispose();
  });
});

it("presents a live type diagnostic as an Alt+6 Problems button and opens its file", async () => {
  let publish!: (params: object) => void;
  class Socket {
    readyState = 0;
    onopen?: () => void;
    onmessage?: (message: { data: string }) => void;
    constructor() {
      publish = params => this.receive({ jsonrpc: "2.0", method: "textDocument/publishDiagnostics", params });
      queueMicrotask(() => { this.readyState = 1; this.onopen?.(); });
    }
    send(raw: string) {
      const { id, method } = JSON.parse(raw);
      if (id) this.receive({ jsonrpc: "2.0", id, result: responses[method] });
    }
    receive(frame: object) { this.onmessage?.({ data: JSON.stringify(frame) }); }
    close() { this.readyState = 3; }
  }
  vi.stubGlobal("WebSocket", Socket);
  vi.stubGlobal("fetch", vi.fn(async () => Response.json({ ticket: "one-time" })));
  const client = bridge("websocket");
  const root = document.createElement("div");
  document.body.append(root);
  const destination = "destination.rs";
  const target = client.uriForPath(destination);
  const readFile = vi.fn(async (_id: string, path: string) => ({ ...file("E1", path), path }));
  const en = createTranslator("en");
  const enT: Translator = (key, args) => en.t(key as MessageKey, args);
  const dispose = render(() => createComponent(SplitContainer, {
    space: { space_id: "main", root_path: "/test root", trusted: true },
    client: { readFile, writeFile: vi.fn() }, bridge: client, request: { path },
    connected: true, mode: "dark", t: enT,
  }), root);
  try {
    client.openDocument(destination, "rust", "let x: u32 = \"test\";");
    await client.hover(destination, point);
    const diagnostic = { range, message: "mismatched types: expected u32, found &str", severity: 1, data: { id: 5 } };
    root.querySelector("textarea")?.dispatchEvent(new KeyboardEvent("keydown", {
      key: "6", code: "Digit6", altKey: true, bubbles: true,
    }));
    const region = root.querySelector('section[aria-label="Problems & Verification"]');
    expect(region).not.toBeNull();
    publish({ uri: target, diagnostics: [diagnostic], version: 0 });
    publish({ uri: "file:///other/destination.rs", diagnostics: [diagnostic] });
    expect(region?.querySelector("button")).toBeNull();
    publish({ uri: target, diagnostics: [diagnostic] });
    const button = region?.querySelector("button");
    expect(button?.textContent).toContain("mismatched types: expected u32, found &str");
    expect(client.diagnosticsForPath(destination)).toEqual([diagnostic]);
    button?.click();
    expect(root.querySelector('[aria-selected="true"]')?.textContent).toContain(destination);
    publish({ uri: target, diagnostics: [] });
    expect(region?.querySelector("button")).toBeNull();
    publish({ uri: target, diagnostics: [diagnostic] });
    expect(region?.querySelector("button")).not.toBeNull();
    await vi.waitFor(() => expect(root.querySelector('textarea[aria-label="destination.rs"]')).not.toBeNull());
    [...root.querySelectorAll("button")].find(button => button.textContent === "Split right")?.click();
    const closeButtons = () => [...root.querySelectorAll<HTMLButtonElement>('button[aria-label="Close destination.rs"]')];
    expect(closeButtons()).toHaveLength(2);
    closeButtons()[0].click();
    expect(region?.querySelector("button")).not.toBeNull();
    closeButtons()[0].click();
    expect(region?.querySelector("button")).toBeNull();
    publish({ uri: target, diagnostics: [diagnostic] });
    expect(region?.querySelector("button")).toBeNull();
    expect(client.diagnosticsForPath(destination)).toEqual([]);
  } finally {
    dispose();
    client.dispose();
    root.remove();
  }
});

describe("editor navigation and collaboration ranges", () => {
  it("creates line decorations with the right token class and bounds", () => {
    const entries = agentGutterDecorations([
      hunk, { kind: "modify", start_line: 2, end_line: 99 }, { kind: "add", start_line: 10, end_line: 11 },
    ], 4, false);
    expect(entries.map(item => item.options.linesDecorationsClassName)).toEqual([
      "editor-agent-gutter editor-agent-gutter-add", "editor-agent-gutter editor-agent-gutter-mod",
    ]);
    expect(entries[1].range).toMatchObject({ startLineNumber: 2, endLineNumber: 4 });
    expect(agentGutterDecorations([hunk], 4, true)[0].options.glyphMarginClassName).toContain("stale");
  });

  it("uses inclusive file_range anchors for end-exclusive editor and diagnostic spans", () => {
    expect(selectionAnchor(path, { startLineNumber: 2, startColumn: 4, endLineNumber: 5, endColumn: 1 }))
      .toEqual({ kind: "file_range", path, start_line: 2, end_line: 4 });
    expect(selectionAnchor(path, { startLineNumber: 2, startColumn: 4, endLineNumber: 2, endColumn: 4 })).toBeUndefined();
    expect(diagnosticFileRange({ path, range: { start: point, end: { line: 4, character: 0 } }, message: "fix" }))
      .toEqual({ kind: "file_range", path, start_line: 1, end_line: 4 });
  });

  it("uses the selection range for outline navigation and keeps nested split positions stable", () => {
    const parent = { ...symbol, name: "module", range: { start: { line: 0, character: 0 }, end: { line: 3, character: 0 } }, children: [symbol] };
    expect(symbolPosition(symbol)).toEqual({ line: 1, column: 3 });
    expect(symbolBreadcrumbs([parent], 1, 4).map(item => item.name)).toEqual(["module", "func"]);
    expect(symbolBreadcrumbs([parent], 1, 6).map(item => item.name)).toEqual(["module"]);
    const layout = splitLayout(splitLayout({ group: 0 }, 0, 1, "side-by-side"), 1, 2, "stacked");
    expect(layoutBounds(layout).get(2)).toEqual({ x: 50, y: 50, width: 50, height: 50 });
    expect(layoutBounds(removeGroup(layout, 1)!).get(2)).toEqual({ x: 50, y: 0, width: 50, height: 100 });
  });
});

it("mounts the workspace, shares drafts across splits, and shows disk conflicts without replacing local text", async () => {
  const root = document.createElement("div");
  document.body.append(root);
  const [request, setRequest] = createSignal({ path });
  let disk = file("E1", "original");
  const readFile = vi.fn(async (_id: string, path: string) => ({ ...disk, path }));
  const writeFile = vi.fn(async () => ({ etag: "E-unused" }));
  let publish: ((event: DaemonEvent) => void) | undefined;
  const en = createTranslator("en");
  const enT: Translator = (key, args) => en.t(key as MessageKey, args);
  const dispose = render(() => createComponent(SplitContainer, {
    space: { space_id: "main", root_path: "/test root", trusted: false },
    client: { readFile, writeFile }, get request() { return request(); },
    connected: true, mode: "dark", t: enT,
    subscribeEvents(listener) { publish = listener; return () => { publish = undefined; }; },
  }), root);
  const button = (label: string) => [...root.querySelectorAll("button")].find(item =>
    item.textContent?.trim() === label || item.getAttribute("aria-label") === label)!;
  const editors = () => [...root.querySelectorAll<HTMLTextAreaElement>("textarea")];
  try {
    await vi.waitFor(() => expect(editors()[0]?.value).toBe("original"));
    button("Pin a b.rs").click();
    expect(button("Close a b.rs").disabled).toBe(true);
    button("Split right").click();
    expect(root.querySelectorAll(".editor-group")).toHaveLength(2);
    editors()[0].value = "my typing";
    editors()[0].dispatchEvent(new Event("input", { bubbles: true }));
    expect(editors().map(editor => editor.value)).toEqual(["my typing", "my typing"]);
    setRequest({ path: "second.rs" });
    await vi.waitFor(() => expect(root.querySelectorAll("[role=tab]")).toHaveLength(3));
    disk = file("E2", "agent", { agent_hunks: [hunk] });
    publish?.({ type: "workspace.fs_changed", seq: 1, path, space_id: "main" });
    await vi.waitFor(() => expect(root.textContent).toContain(en.t("ide.live.file.conflict")));
    expect(editors().filter(editor => editor.getAttribute("aria-label") === path).map(editor => editor.value))
      .toEqual(["my typing", "my typing"]);
    expect(writeFile).not.toHaveBeenCalled();
  } finally {
    dispose();
    root.remove();
  }
});

it("retains each Space's draft and pin while routing background changes to their own editor", async () => {
  const space = (spaceId: string): SpaceInfo => ({
    space_id: spaceId, root_path: `/projects/${spaceId}`, name: spaceId, git_branch: null,
    is_worktree: false, trusted: false, active_work_uid: null, lsp_statuses: {},
  });
  const [selected, setSelected] = createSignal(space("first"));
  const client = new KianaDaemonClient();
  let firstDisk = file("E1", "first version");
  vi.spyOn(client, "tree").mockResolvedValue([]);
  vi.spyOn(client, "readFile").mockImplementation(async id => id === "first" ? firstDisk : file("E2", "second version"));
  const root = document.createElement("div");
  document.body.append(root);
  let workspace!: ReturnType<typeof createLiveWorkspace>;
  const en = createTranslator("en");
  const enT: Translator = (key, args) => en.t(key as MessageKey, args);
  const dispose = render(() => {
    workspace = createLiveWorkspace({ client, space: selected, connected: () => true, mode: () => "dark", t: enT });
    return workspace.filePanel;
  }, root);
  const visible = () => root.querySelector(".live-space-editor:not([hidden])");
  const editor = () => visible()?.querySelector("textarea");
  const button = (label: string) => visible()?.querySelector<HTMLButtonElement>(`[aria-label="${label}"]`);

  try {
    workspace.openFile(path);
    await vi.waitFor(() => expect(editor()?.value).toBe("first version"));
    button("Pin a b.rs")?.click();
    const draft = editor()!;
    draft.value = "first local draft";
    draft.dispatchEvent(new Event("input", { bubbles: true }));

    setSelected(space("second"));
    workspace.openFile(path);
    await vi.waitFor(() => expect(editor()?.value).toBe("second version"));
    firstDisk = file("E3", "agent revision", { agent_hunks: [hunk] });
    workspace.onEvent({ type: "cockpit.file_touch", seq: 1, space_id: "first", path, hunks: [hunk], touch: "modified" });
    await vi.waitFor(() => expect(root.querySelector(".live-space-editor[hidden]")?.textContent).toContain(en.t("ide.live.file.conflict")));
    expect(editor()?.value).toBe("second version");

    setSelected(space("first"));
    expect(editor()?.value).toBe("first local draft");
    expect(button("Close a b.rs")?.disabled).toBe(true);
    expect(visible()?.textContent).toContain(en.t("ide.live.file.conflict"));
  } finally {
    dispose();
    root.remove();
  }
});

it("mounts MonacoMerge and switches theme without createRoot warnings and supports zh-CN labels", async () => {
  const warnings: unknown[] = [];
  const warnSpy = vi.spyOn(console, "warn").mockImplementation((...args: unknown[]) => {
    if (String(args[0]).includes("createRoot")) warnings.push(args[0]);
  });
  const zh = createTranslator("zh-CN");
  const zhT: Translator = (key, args) => zh.t(key as MessageKey, args);
  const [mode, setMode] = createSignal<"dark" | "light">("dark");
  const root = document.createElement("div");
  document.body.append(root);
  const dispose = render(() => createComponent(MonacoMerge, {
    path, language: "rust", base: "base", disk: "disk", text: "draft", get mode() { return mode(); },
    onChange() {}, t: zhT,
  }), root);
  try {
    await Promise.resolve();
    setMode("light");
    await Promise.resolve();
    expect(root.textContent).toContain(zh.t("ide.editor.merge_base"));
    expect(root.textContent).toContain(zh.t("ide.editor.merge_disk"));
    expect(warnings).toEqual([]);
  } finally {
    dispose();
    warnSpy.mockRestore();
    root.remove();
  }
});

it("enables Agent Gutter Revert hunk when onRevertHunk is wired", async () => {
  const en = createTranslator("en");
  const enT: Translator = (key, args) => en.t(key as MessageKey, args);
  const onRevertHunk = vi.fn(async () => undefined);
  let mouseMove: ((event: unknown) => void) | undefined;
  const gutter = document.createElement("div");
  gutter.className = "margin-view-overlays";
  const mockView = {
    getDomNode: () => gutter,
    getModel: () => ({ getLineCount: () => 5, onDidChangeContent: () => ({ dispose() {} }), getValueInRange: () => "" }),
    createDecorationsCollection: () => ({ set() {}, clear() {} }),
    getSelection: () => null,
    getScrolledVisiblePosition: () => ({ top: 20, left: 10 }),
    getLayoutInfo: () => ({ width: 800, height: 600 }),
    onDidChangeCursorSelection: () => ({ dispose() {} }),
    onDidScrollChange: () => ({ dispose() {} }),
    onMouseMove: (handler: (event: unknown) => void) => { mouseMove = handler; return { dispose() {} }; },
    onMouseLeave: () => ({ dispose() {} }),
  } as unknown as import("monaco-editor").editor.IStandaloneCodeEditor;
  const root = document.createElement("div");
  document.body.append(root);
  const dispose = render(() => createComponent(EditorCooperation, {
    path, view: mockView, etag: "E1", hunks: [hunk], stale: false, canMutate: true, t: enT,
    actions: { onRevertHunk },
  }), root);
  try {
    mouseMove?.({ target: { position: { lineNumber: 1 }, element: gutter } });
    const revert = [...root.querySelectorAll<HTMLButtonElement>("button")].find(b => b.textContent?.trim() === en.t("ide.editor.revert_hunk"));
    expect(revert).toBeDefined();
    expect(revert?.disabled).toBe(false);
    revert?.click();
    await vi.waitFor(() => expect(onRevertHunk).toHaveBeenCalledWith(path, "E1", hunk));
  } finally {
    dispose();
    root.remove();
  }
});
