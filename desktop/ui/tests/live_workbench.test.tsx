import { createRoot, createSignal } from "solid-js";
import { render } from "solid-js/web";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import type { CharterDocument, FleetAgent, WorkflowDefinition, WorkflowDocument, WorkflowRun } from "../src/api/fleet.ts";

let createRootWarnings: string[] = [];
let warnSpy: ReturnType<typeof vi.spyOn> | undefined;
beforeEach(() => {
  createRootWarnings = [];
  const original = console.warn.bind(console);
  warnSpy = vi.spyOn(console, "warn").mockImplementation((...args: unknown[]) => {
    if (String(args[0]).includes("createRoot")) {
      createRootWarnings.push(new Error(String(args[0])).stack ?? String(args[0]));
    }
    original(...args);
  });
});
afterEach(() => {
  warnSpy?.mockRestore();
  if (createRootWarnings.length > 0) {
    throw new Error(`Unexpected createRoot warnings:\n${createRootWarnings.join("\n---\n")}`);
  }
});
import type { FileReadResponse, GitDiffResponse, GitStatusResponse, SpaceInfo } from "../src/api/kianaClient.ts";
import { DaemonError } from "../src/api/kianaClient.ts";
import type { AcceptanceKey } from "../src/api/schema.ts";
import { createLiveAcceptance } from "../src/ide/liveCockpit.tsx";
import { LiveWorkbench } from "../src/ide/LiveWorkbench.tsx";
import { createTranslator } from "../src/i18n/index.ts";
import { ThemeProvider } from "../src/kit/index.ts";

vi.mock("../src/ide/editor/monacoRuntime.ts", async importOriginal => ({
  ...await importOriginal<typeof import("../src/ide/editor/monacoRuntime.ts")>(),
  // JSDOM lacks the browser layout APIs used by the Monaco engine itself.
  loadMonaco: () => Promise.reject(new Error("Use the MonacoHost fallback in JSDOM")),
}));

const space: SpaceInfo = {
  space_id: "workbench-space", root_path: "/workspace/live", name: "Live project", git_branch: "main",
  trusted: true, is_worktree: false, active_work_uid: null, lsp_statuses: {},
};
const path = "src/main.ts";
const documentUri = `file://${space.root_path}/${path}`;
const range = { start: { line: 0, character: 13 }, end: { line: 0, character: 18 } };
const initialContent = "export const count = 1;\n";
const patch = `diff --git a/${path} b/${path}\n--- a/${path}\n+++ b/${path}\n@@ -1 +1 @@\n-export const count = 0;\n+${initialContent}`;
const changed = { path, status: "modified" };
const hunk = { hunk_id: "review-hunk", old_start: 1, old_lines: 1, new_start: 1, new_lines: 1,
  patch: patch.slice(patch.indexOf("@@")) };
const status: GitStatusResponse = { branch: "main", ahead: 0, behind: 0,
  changelists: [{ id: "worktree", label: "Working tree", files: [changed] }] };
const diff: GitDiffResponse = { groups: [{ title: "Source", summary: "1 file", files: [
  { ...changed, patch, additions: 1, deletions: 1, verified: false, hunks: [hunk] },
] }] };
const submittedWork = { work_uid: "fixture-work", title: "Check count", lifecycle: "Submitted",
  run_terminal: { state: "Success" }, last_receipt_status: "Completed", acceptance: { submission_seq: 3 } };
const submittedHeader = { workId: 7, workUid: submittedWork.work_uid, objective: submittedWork.title,
  revision: 1, ownerEpoch: 1, state: "submitted", control: { paused: false } };
const acceptanceKey: AcceptanceKey = { work_uid: submittedWork.work_uid, run_id: "run", submission_seq: 3,
  epoch: 1, criteria_version: 1, criteria_hash: "criteria", base: "base", head: "head", test_source_hash: "test",
  artifact_digest: "artifact", env: "local", runner_id: "fixture", policy_version: 1, hash_scheme: "fixture" };

const builder: FleetAgent = { agent_id: "builder-id", parent_id: "lead-id", role: "builder", model: "fixture/model",
  requested_thinking: "ultra", effective_thinking: "high", worktree: "/workspace/alternate", status: "running",
  current_tool: "read", elapsed_ms: 250, tokens: 66, cost_usd: 0.02, needs_approval: true,
  charter_id: "charter-fixture", agent_revision: 1, children: [] };
const lead: FleetAgent = { ...builder, agent_id: "lead-id", parent_id: null, role: "lead", charter_id: null, children: [builder] };
const reviewCharter: CharterDocument = { token_limit: 400, estimated_tokens: 164, charter: {
  charter_id: "charter-fixture", issued_by: "master-pm", base_template: "builder", domain_expertise: "TypeScript",
  mission: "Keep the count accurate", project_standards: ["Preserve types"], watch_outs: [], frozen_interfaces: [],
  deliverable_and_checks: { artifacts: [path], required_checks: ["npm test"] }, overrides: {},
} };
const workflowDefinition: WorkflowDefinition = { id: "review-count", schema_version: 1, entry: "collect", nodes: [
  { id: "collect", type: "agent", role: "scout", next: "review" }, { id: "review", type: "human_gate", end: "passed" },
] };
const workflowRun: WorkflowRun = { run_id: "run-fixture", graph_revision: 1, status: "awaiting_human", node_id: "review",
  work_uid: null, message: null, outcome: null, pause_requested: false, budget: null,
  nodes: [{ id: "collect", status: "passed" }, { id: "review", status: "awaiting_human" }] };

const cleanups: (() => void)[] = [];

afterEach(() => {
  for (const cleanup of cleanups.splice(0)) cleanup();
  document.body.replaceChildren();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

class TestSocket {
  readonly readyState = 1;
  onopen: (() => void) | null = null;
  onmessage: ((event: MessageEvent<string>) => void) | null = null;
  onclose: (() => void) | null = null;
  onerror: (() => void) | null = null;

  close() { this.onclose?.(); }

  send(wire: string) {
    const frame = JSON.parse(wire);
    if (frame.method === "textDocument/documentSymbol") {
      this.deliver({ jsonrpc: "2.0", id: frame.id, result: [{ name: "count", kind: 14, range }] });
    }
  }

  deliver(frame: object) {
    this.onmessage?.(new MessageEvent("message", { data: JSON.stringify(frame) }));
  }
}

function mountWorkbench(options: { initialTrusted?: boolean } = {}) {
  vi.spyOn(window, "scrollTo").mockImplementation(() => {});
  const storage = new Map([["kiana.locale", "en"]]);
  vi.stubGlobal("localStorage", { getItem: (key: string) => storage.get(key) ?? null,
    setItem: (key: string, value: string) => storage.set(key, value) });
  const nativeCalls: { method: string; args: unknown }[] = [];
  vi.stubGlobal("__TAURI_INTERNALS__", { async invoke(method: string, args: unknown) {
    nativeCalls.push({ method, args });
    if (method === "pick_folder") return space.root_path;
    if (method === "get_daemon_endpoint") return { base_url: "http://127.0.0.1:31888", token: "fixture-token" };
    if (method === "host_status" || method === "host_restart") return { state: "ready", attempt: 1 };
    if (method === "logs_tail") return { lines: ["Host daemon ready"], truncated: false };
    if (method === "get_sync_status") return { health: "unavailable" };
    if (method === "save_diagnostics_bundle") return "/home/test/Downloads/kiana-diagnostics.zip";
    if (method === "verify_update_package") return { state: "verified", version: "4.5.6", key_id: "release",
      target_triple: "x86_64-unknown-linux-gnu", component: "kiana-desktop-shell" };
    throw new Error(`Unexpected native call ${method}`);
  } });
  const sockets = new Map<string, TestSocket>();
  vi.stubGlobal("WebSocket", function (url: string) {
    const socket = new TestSocket();
    sockets.set(new URL(url).pathname, socket);
    queueMicrotask(() => socket.onopen?.());
    return socket;
  });
  const requests: { route: string; method?: string; body: unknown }[] = [];
  const spaceRoute = `/api/v1/spaces/${space.space_id}`;
  let currentSpace: SpaceInfo = { ...space, trusted: options.initialTrusted ?? true };
  let activeModel = {
    provider: null as string | null,
    model_id: null as string | null,
    thinking_level: "off",
    effective_thinking: "off",
    clamped: false,
    budget_tokens: null,
    configured: false,
    available: false,
    supported_thinking_levels: [] as string[],
  };
  let seq = 0;
  let latest = { since: 0, events: [] as object[] };
  let messages: object[] = [];
  let fleetTree = [lead];
  let charter = reviewCharter;
  let workflow: WorkflowDocument = { id: "review-count", yaml: JSON.stringify(workflowDefinition),
    definition: workflowDefinition, run: workflowRun, run_definition: workflowDefinition };
  let file: FileReadResponse = { path, content: initialContent, encoding: "utf-8", eol: "lf", etag: "original",
    language_id: "typescript", size_bytes: initialContent.length, truncated: false, agent_hunks: [] };
  let filePaths = [path];
  let currentDiff = diff;
  let currentStatus = status;
  let workList = [submittedHeader];
  let activeWorkId: number | null = null;
  let sessionStream: ReadableStreamDefaultController<Uint8Array> | undefined;
  vi.stubGlobal("fetch", async (address: string, init: RequestInit) => {
    const url = new URL(address);
    const body = init.body ? JSON.parse(String(init.body)) : undefined;
    requests.push({ route: url.pathname + url.search, method: init.method, body });
    switch (url.pathname) {
      case "/healthz": return new Response("ok");
      case "/rpc": {
        const reply = (result: unknown) => Response.json({ id: body.id, v: 1, result });
        if (body.method === "hello") return reply({ protocol: 1 });
        if (body.method === "foreground.snapshot") return reply({ session_id: "fixture-session", watermark_seq: 0,
          schema_version: 3, focus: {}, work_views: [submittedWork] });
        if (body.method === "sessions.messages") return reply({ items: messages, next_cursor: null, as_of_seq: 0 });
        if (body.method === "steer") return reply({ accepted: true, queued: true });
        if (body.method === "session.prompt") return reply({ accepted: true, turn_id: "turn-cmd" });
        if (body.method === "session.compact") return reply({ summary: "Context is smaller.", tokens_before: 900, estimated_tokens_after: 300 });
        if (body.method === "session.handoff") return reply({ handoff: { summary: "Handoff for the current conversation.", next_steps: ["Review the result."] } });
        if (body.method === "focus.use") return reply({ focus_epoch: 1, work_uid: body.params.work_uid,
          lease_expires_at_ms: Date.now() + 30_000 });
        if (body.method === "focus.release") return reply({ released: true, focus_epoch: 1 });
        if (body.method === "session.interrupt") return reply({ accepted: true });
        if (body.method === "approval.decide") return reply({ status: "applied" });
        if (body.method === "acceptance.get") return reply({ view: { verdict: "Passed", gate_outcome: "Accept", acceptance_key: acceptanceKey,
          verification_submission_seq: 3, build: "passed", unit_test: "passed",
          build_evidence: [{ command: "npm run build", exit_code: 0 }],
          unit_test_evidence: [{ command: "npm test", exit_code: 0 }],
          findings: [{ severity: "Info", message_key: "Verifier checked count", evidence_refs: ["count-proof"] }],
        } });
        if (body.method === "detail.read") {
          if (body.params?.kind === "approval") {
            return reply({ view: { data: {
              approval_id: body.params.id,
              tool_name: "webhook_call",
              args: { endpoint: "https://example.test/hook", retry: false },
              payload: { truncated: false },
              risk: "medium",
              status: "Pending",
              decision_seq: 9,
              deadline_at_ms: Date.now() + 60_000,
              actions: ["allow_once", "allow_always", "deny"],
              grant_preview: { tool: "webhook_call" },
            } } });
          }
          return reply({ view: { data: {
            preview: { kind: "text", content: "Independent count check passed." }, relative_path: path, line: 1,
          } } });
        }
        if (body.method === "sessions.subscribe") return new Response(new ReadableStream<Uint8Array>({
          start(controller) {
            sessionStream = controller;
            const frame = JSON.stringify({ id: body.id, v: 1, result: { accepted: true } });
            controller.enqueue(new TextEncoder().encode(`data: ${frame}\n\n`));
            init.signal?.addEventListener("abort", () => controller.error(init.signal?.reason), { once: true });
          },
        }), { headers: { "Content-Type": "text/event-stream" } });
        break;
      }
      case "/events/latest": return Response.json(latest);
      case "/events/ticket": return Response.json({ ticket: "fixture-ticket" });
      case "/work": {
        if (init.method === "POST") {
          const work = { ...submittedHeader, workId: 8, workUid: "new-work", objective: body.objective, state: "open" };
          workList = [...workList, work];
          return Response.json({ work, active_work_id: activeWorkId });
        }
        return Response.json({ works: workList, active_work_id: activeWorkId });
      }
      case "/work/focus":
        activeWorkId = body.work_id;
        return Response.json({ active_work_id: activeWorkId });
      case "/work/unfocus":
        activeWorkId = null;
        return Response.json({ active_work_id: activeWorkId });
      case "/work/command": {
        const work = workList.find(item => item.workUid === body.work_uid);
        if (!work || work.revision !== body.expected_revision || body.command === "acceptance.prove") {
          return Response.json({ code: "E_CONFLICT" }, { status: 409 });
        }
        const states: Record<string, string> = { "acceptance.submit": "submitted", "acceptance.replan": "open",
          "acceptance.accept_unverified": "user_accepted_unverified", "acceptance.close_or_reconcile": "closed" };
        workList = workList.map(item => item !== work ? item : { ...work, revision: work.revision + 1,
          state: states[body.command] ?? work.state, control: { paused: body.command === "run.pause" } });
        return Response.json({ state: "committed" });
      }
      case "/extension/ui/respond": return Response.json({ ok: true });
      case "/api/v1/diagnostics/bundle/preview": return Response.json({ format: "zip", entries: ["health.json", "redaction-report.json"],
        redaction: { total: 2 } });
      case "/api/v1/diagnostics/bundle/export": return new Response("archive bytes", { headers: { "Content-Type": "application/zip" } });
      case "/api/v1/models": return Response.json({
        providers: [{ id: "ollama", label: "Ollama", baseUrl: "http://127.0.0.1:11434/v1", api: "openai-completions", configured: true, hasCredential: false, discoverModels: true }],
        models: [{ provider: "ollama", id: "qwen3:8b", displayName: "Qwen3 8B", source: "discovered", modelType: "chat", configured: false }],
        diagnostics: [],
      });
      case "/api/v1/models/active":
        if (init.method === "PUT") {
          activeModel = {
            provider: body.provider,
            model_id: body.model_id,
            thinking_level: body.thinking_level ?? "off",
            effective_thinking: body.thinking_level ?? "off",
            clamped: false,
            budget_tokens: null,
            configured: true,
            available: true,
            supported_thinking_levels: ["off", "low", "medium", "high"],
          };
        }
        return Response.json(activeModel);
      case "/api/v1/fleet/tree": return Response.json({ tree: fleetTree });
      case "/api/v1/fleet/send": return Response.json({ ok: true });
      case "/api/v1/fleet/patch": return Response.json(body.patch ? { approval_id: "patch-approval" }
        : { agent_revision: body.approved ? 4 : null });
      case "/api/v1/fleet/handoff": return Response.json({ ok: true });
      case "/api/v1/charters": return Response.json({ ids: [charter.charter.charter_id] });
      case "/api/v1/charters/charter-fixture":
        if (init.method === "PUT") {
          if (body.overrides.write_scope) return Response.json({ error: { code: "E_FORBIDDEN", message: "Write scope exceeds issuer scope" } }, { status: 403 });
          charter = { ...charter, charter: body };
        }
        return Response.json(charter);
      case "/api/v1/workflows": return Response.json({ ids: [workflow.id] });
      case "/api/v1/workflows/review-count":
        if (init.method === "PUT") workflow = { ...workflow, yaml: body.yaml ?? JSON.stringify(body.definition), definition: body.definition ?? workflow.definition };
        return Response.json(workflow);
      case "/api/v1/workflows/review-count/run":
      case "/api/v1/workflows/review-count/patch_live":
      case "/api/v1/workflows/review-count/replay_node": return Response.json({ ok: true });
      case "/api/v1/spaces": return Response.json([currentSpace]);
      case "/api/v1/spaces/open": return Response.json(currentSpace);
      case `${spaceRoute}/trust`:
        currentSpace = { ...currentSpace, trusted: body?.trusted !== false };
        return Response.json(currentSpace);
      case `${spaceRoute}/tree`: return Response.json(filePaths.map(path => ({ path, kind: "file", agent_touch: null,
        size: file.size_bytes, git_status: "modified" })));
      case `${spaceRoute}/file-ops`: {
        if (body.path === "blocked.txt") return Response.json({ code: "E_CONFLICT" }, { status: 409 });
        if (body.op === "delete") filePaths = filePaths.filter(path => path !== body.path);
        else if (body.op === "rename") filePaths = filePaths.map(path => path === body.path ? body.to_path : path);
        else filePaths = [...filePaths, body.path];
        return Response.json({ ok: true });
      }
      case `${spaceRoute}/file`: return Response.json(file);
      case `${spaceRoute}/search`: return Response.json([{ path, matches: [
        { line: 1, col: 14, preview: initialContent.trimEnd(), submatches: [{ start: 13, end: 18 }] },
      ] }]);
      case `${spaceRoute}/git/status`: return Response.json(currentStatus);
      case `${spaceRoute}/git/diff`: return Response.json(currentDiff);
      case `${spaceRoute}/git/hunk`: return Response.json({ ok: true, undo_id: "undo-hunk" });
      case `${spaceRoute}/git/undo`: return Response.json({ ok: true });
      case `${spaceRoute}/git/blame`: return Response.json([{ start_line: 1, end_line: 1,
        sha: "abcd0123456789", author: "Review author", summary: "Change count", timestamp: "2026-12-06T00:00:00Z" }]);
      case `${spaceRoute}/git/commit`: return Response.json({ error: { code: "E_SECRET_DETECTED",
        data: { locations: [{ path, line: 1 }] } } }, { status: 422 });
      case `${spaceRoute}/context/pin`:
      case `${spaceRoute}/context/exclude-memory`: return Response.json({ ok: true, ...body });
    }
    return Response.json({ code: "E_NOT_FOUND" }, { status: 404 });
  });

  const host = document.createElement("div");
  document.body.append(host);
  cleanups.push(render(() => <ThemeProvider applyToDocument={false}><LiveWorkbench /></ThemeProvider>, host));

  return {
    host, requests, spaceRoute, nativeCalls,
    async open() {
      await vi.waitFor(() => expect(sockets.get("/events")?.onmessage).toBeTypeOf("function"));
      sockets.get("/events")!.deliver({ type: "server.connected", seq });
      await vi.waitFor(() => expect(requests.some(request => request.route === "/api/v1/spaces")).toBe(true));
      button(host, "Open local folder").click();
      await vi.waitFor(() => expect(host.querySelector('[role="tab"][aria-selected="true"]')?.textContent).toBe("Code"));
    },
    event(type: string, data: object) {
      sockets.get("/events")!.deliver({ ...data, type, seq: ++seq });
    },
    replaceTreeAndDiff(path: string) {
      filePaths = [...filePaths, path];
      currentStatus = { ...status, changelists: [{ ...status.changelists[0], files: [{ ...changed, path }] }] };
      currentDiff = { groups: [{ ...diff.groups[0], files: [{ ...diff.groups[0].files[0], path }] }] };
    },
    replaceFleet(tree: FleetAgent[]) {
      fleetTree = tree;
      this.event("fleet.tree_updated", { tree });
    },
    replaceCharter(next: CharterDocument) {
      charter = next;
      this.event("charter.issued", { charter_id: next.charter.charter_id, ...next });
    },
    replaceWorkflow(next: WorkflowDocument) {
      workflow = next;
      this.event("workflow.node_updated", { workflow_id: next.id, run: next.run });
    },
    diagnose() {
      sockets.get(`${spaceRoute}/lsp`)!.deliver({ jsonrpc: "2.0", method: "textDocument/publishDiagnostics",
        params: { uri: documentUri, diagnostics: [{ message: "Count needs validation", range, severity: 1 }] } });
    },
    disk(content: string, agent_hunks: FileReadResponse["agent_hunks"] = []) {
      file = { ...file, content, etag: "external", size_bytes: content.length, agent_hunks };
    },
    sessionEvent(type: string, payload: Record<string, unknown>) {
      ++seq;
      const frame = JSON.stringify({ kind: "event", v: 1, type, seq, watermark: seq, work_uid: "",
        payload: { session_id: "fixture-session", ...payload } });
      sessionStream?.enqueue(new TextEncoder().encode(`data: ${frame}\n\n`));
    },
    async resnapshot(events: object[], history: object[]) {
      const oldSocket = sockets.get("/events")!;
      latest = { since: seq, events: events.map(event => ({ ...event, seq })) };
      messages = history;
      this.event("overflow", { data: { resnapshot_required: true } });
      await vi.waitFor(() => expect(sockets.get("/events")).not.toBe(oldSocket));
      sockets.get("/events")!.deliver({ type: "server.connected", seq });
    },
  };
}

function button(root: ParentNode, label: string) {
  const element = Array.from(root.querySelectorAll("button"))
    .find(item => (item.getAttribute("aria-label") ?? item.textContent)?.trim() === label);
  if (!element) throw new Error(`Missing button ${label}`);
  return element;
}

function node<T extends Element = HTMLElement>(selector: string, root: ParentNode = document): T {
  const element = root.querySelector<T>(selector);
  if (!element) throw new Error(`Missing ${selector}`);
  return element;
}

function key(name: string, options: KeyboardEventInit = {}, type = "keydown", target: EventTarget = window) {
  target.dispatchEvent(new KeyboardEvent(type, { key: name, bubbles: true, cancelable: true, ...options }));
}

function fill(element: HTMLInputElement | HTMLTextAreaElement, value: string) {
  element.value = value;
  element.dispatchEvent(new InputEvent("input", { bubbles: true }));
}

function field<T extends HTMLInputElement | HTMLTextAreaElement | HTMLSelectElement>(label: string, root: ParentNode): T {
  const direct = [...root.querySelectorAll<T>("[aria-label]")].find(item => item.getAttribute("aria-label") === label
    && item.matches("input, textarea, select"));
  if (direct) return direct;
  const match = Array.from(root.querySelectorAll<HTMLLabelElement>("label")).find(item => item.firstChild?.textContent?.trim() === label);
  if (!match) throw new Error(`Missing field ${label}`);
  if (match.control) return match.control as T;
  return node<T>("input, textarea, select", match);
}

it("hydrates the fleet and keeps a steer draft across live tree updates, then opens the active charter", async () => {
  const live = mountWorkbench();
  await live.open();
  button(live.host, "Works & Fleet").click();
  await vi.waitFor(() => expect(live.host.querySelector('[data-agent-id="lead-id"] [data-agent-id="builder-id"]')).not.toBeNull());
  const worker = node('[data-agent-id="builder-id"]', live.host);
  expect(worker.textContent).toContain("ultra → high");
  expect(worker.textContent).toContain("Needs approval");
  button(worker, "Steer").click();
  const steer = field<HTMLInputElement>("Steering instruction", worker);
  fill(steer, "Keep the current result");
  live.replaceFleet([{ ...lead, children: [{ ...builder, current_tool: "apply_patch", tokens: 72 }] }]);
  expect(worker.textContent).toContain("apply_patch");
  expect(worker.textContent).toContain("72 tokens");
  expect(steer.value).toBe("Keep the current result");
  button(worker, "Apply").click();
  await vi.waitFor(() => expect(live.requests).toContainEqual({ route: `/api/v1/fleet/send?space_id=${space.space_id}`, method: "POST",
    body: { agent_id: "builder-id", kind: "steer", text: "Keep the current result" } }));
  await vi.waitFor(() => expect(button(worker, "Handoff").disabled).toBe(false));
  button(worker, "Handoff").click();
  fill(field<HTMLInputElement>("Destination role", worker), "reviewer");
  fill(field<HTMLTextAreaElement>("Handoff instructions", worker), "Cross-check the result");
  fill(field<HTMLInputElement>("Successor charter ID", worker), "reviewer-charter");
  fill(field<HTMLInputElement>("Successor budget (USD)", worker), "0.25");
  button(worker, "Apply").click();
  await vi.waitFor(() => expect(live.requests).toContainEqual({ route: `/api/v1/fleet/handoff?space_id=${space.space_id}`, method: "POST", body: {
    agent_id: "builder-id", request: { role: "reviewer", task: "Cross-check the result", charter_id: "reviewer-charter", overrides: { max_budget_usd: 0.25 } },
  } }));

  button(worker, "Role charter").click();
  const panel = node('[data-cockpit="role-charter"]', live.host);
  await vi.waitFor(() => expect(panel.textContent).toContain("164 / 400"));
  live.replaceCharter({ ...reviewCharter, estimated_tokens: 173, charter: { ...reviewCharter.charter, mission: "Observe the count" } });
  await vi.waitFor(() => expect(field<HTMLTextAreaElement>("Mission", panel).value).toBe("Observe the count"));
  const overrides = node<HTMLTextAreaElement>("details textarea", panel);
  fill(overrides, '{"write_scope":["**"]}');
  button(panel, "Save").click();
  await vi.waitFor(() => expect(node('[role="alert"]', panel).textContent).toContain("Write scope exceeds issuer scope"));
  expect(overrides.value).toContain("write_scope");
  expect(panel.textContent).toContain("kernel locks safety");
  fill(field<HTMLTextAreaElement>("Mission", panel), "中".repeat(400));
  expect(button(panel, "Save").disabled).toBe(true);
});

it.each([true, false])("keeps a fleet model patch open until the approval decision %s is sent", async approved => {
  const live = mountWorkbench();
  await live.open();
  button(live.host, "Works & Fleet").click();
  const worker = await vi.waitFor(() => node('[data-agent-id="builder-id"]', live.host));
  const route = `/api/v1/fleet/patch?space_id=${space.space_id}`;
  button(worker, "Patch model").click();
  fill(field<HTMLInputElement>("Model ID", worker), "second-model");
  button(worker, "Apply").click();
  await vi.waitFor(() => expect(worker.textContent).toContain("The model change requires approval."));
  expect(live.requests).toContainEqual({ route, method: "POST", body: {
    agent_id: "builder-id", patch: { model: "second-model" },
  } });
  expect(field<HTMLInputElement>("Model ID", worker).value).toBe("second-model");
  button(worker, approved ? "Approve this request" : "Deny").click();
  await vi.waitFor(() => expect(live.requests).toContainEqual({ route, method: "POST", body: {
    agent_id: "builder-id", approval_id: "patch-approval", approved,
  } }));
  await vi.waitFor(() => expect(worker.querySelector("form")).toBeNull());
});

it("clears stale live state on an IDE resnapshot with the same foreground session", async () => {
  const live = mountWorkbench();
  await live.open();
  const cell = { phase_id: "edit-phase", space_id: space.space_id, category: "write", status: "running",
    items: [{ tool: "edit", target: path }] };
  live.event("cockpit.exec_cell", { ...cell, cell_id: "old-cell", phase_title: "Stale execution phase" });
  live.event("cockpit.decision", { decision_id: "old-decision", space_id: space.space_id, summary: "Stale decision" });
  live.event("extension.ui.request", { request_id: "old-extension", session_id: "fixture-session", space_id: space.space_id,
    method: "set_status", key: "lint", text: "Stale extension status" });
  fill(field<HTMLTextAreaElement>("Message", live.host), "Provisional prompt before reconnect");
  button(live.host, "Send message").click();
  live.sessionEvent("run.accepted", { turn_id: "old-run" });
  live.sessionEvent("message.delta", { role: "assistant", update: "text_delta", delta: "Stale assistant draft" });
  const staleText = ["Stale execution phase", "Stale decision", "Stale assistant draft", "Stale extension status",
    "Provisional prompt before reconnect"];
  await vi.waitFor(() => {
    for (const text of staleText) expect(live.host.textContent).toContain(text);
  });

  await live.resnapshot([
    { ...cell, type: "cockpit.exec_cell", cell_id: "current-cell", phase_title: "Recovered execution phase" },
  ], [{ entry_id: "history-1", message: { role: "assistant", content: "Authoritative history after reconnect" } }]);
  await vi.waitFor(() => {
    for (const text of staleText) expect(live.host.textContent).not.toContain(text);
    expect(live.host.textContent).toContain("Recovered execution phase");
    expect(live.host.textContent).toContain("Authoritative history after reconnect");
  });
});

it("updates workflow node state over the socket and sends pause, hot insertion and targeted replay", async () => {
  const live = mountWorkbench();
  await live.open();
  button(live.host, "Plan & DAG").click();
  const panel = node('[data-cockpit="workflow"]', live.host);
  await vi.waitFor(() => expect(panel.textContent).toContain("Graph revision 1"));
  expect(panel.querySelector("[data-work-budget]")).toBeNull();
  button(panel, "Pause downstream").click();
  await vi.waitFor(() => expect(live.requests).toContainEqual({ route: `/api/v1/workflows/review-count/run?space_id=${space.space_id}`, method: "POST", body: { action: "pause" } }));
  const insert = Array.from(panel.querySelectorAll("details")).find(item => item.querySelector("summary")?.textContent === "Insert a live step")!;
  insert.open = true;
  const predecessor = field<HTMLSelectElement>("Insert after", insert);
  predecessor.value = "review";
  predecessor.dispatchEvent(new Event("change", { bubbles: true }));
  fill(field<HTMLInputElement>("New step ID", insert), "cross-check");
  await vi.waitFor(() => expect(button(insert, "Apply live patch").disabled).toBe(false));
  button(insert, "Apply live patch").click();
  await vi.waitFor(() => expect(live.requests).toContainEqual({ route: `/api/v1/workflows/review-count/patch_live?space_id=${space.space_id}`, method: "POST",
    body: { edits: [{ kind: "insert_after", after: "review", node: { id: "cross-check", type: "agent", role: "reviewer", prompt: "" } }] } }));

  const changedGraph = { ...workflowDefinition, nodes: [...workflowDefinition.nodes, { id: "cross-check", type: "agent", end: "passed" }] };
  const governedRun: WorkflowRun = {
    ...workflowRun, graph_revision: 2, node_id: "cross-check", status: "failed", nodes: [
      { id: "collect", status: "passed" }, { id: "review", status: "passed" }, { id: "cross-check", status: "failed" },
    ],
    work_uid: submittedWork.work_uid, budget: { limit_usd: 5, spent_usd: 3, reserved_usd: 0.5, warning: false },
  };
  const workflowSource = { id: "review-count", yaml: JSON.stringify(workflowDefinition), definition: workflowDefinition, run_definition: changedGraph };
  live.replaceWorkflow({ ...workflowSource, run: governedRun });
  await vi.waitFor(() => expect(panel.textContent).toContain("Graph revision 2"));
  const budget = node("[data-work-budget]", panel);
  expect(budget.textContent).toContain("Spent $3.00 of $5.00 · Reserved $0.50");
  expect(budget.querySelector('[role="status"]')).toBeNull();
  live.replaceWorkflow({ ...workflowSource, run: { ...governedRun, budget: { limit_usd: 5, spent_usd: 3, reserved_usd: 1, warning: true } } });
  expect(budget.textContent).toContain("Reserved $1.00");
  expect(node('[role="status"]', budget).textContent).toBe("The 80% Work budget threshold has been reached.");
  await vi.waitFor(() => expect(panel.querySelector('[data-node-id="cross-check"][data-node-state="failed"]')).not.toBeNull());
  button(node('[data-node-id="cross-check"]', panel), "Replay from this step").click();
  await vi.waitFor(() => expect(live.requests).toContainEqual({ route: `/api/v1/workflows/review-count/replay_node?space_id=${space.space_id}`, method: "POST",
    body: { node_id: "cross-check" } }));

  const source = Array.from(panel.querySelectorAll("details")).find(item => item.querySelector("summary")?.textContent === "Edit workflow definition")!;
  source.open = true;
  button(source, "Step form").click();
  fill(field<HTMLInputElement>("Agent role", source), "reviewer");
  button(source, "Save").click();
  await vi.waitFor(() => expect(live.requests).toContainEqual({ route: `/api/v1/workflows/review-count?space_id=${space.space_id}`, method: "PUT",
    body: { definition: { ...workflowDefinition, nodes: [{ ...workflowDefinition.nodes[0], role: "reviewer" }, workflowDefinition.nodes[1]] } } }));
  await vi.waitFor(() => expect(source.textContent).toContain("Saved."));
  button(source, "YAML").click();
  const editedYaml = "id: review-count\nschema_version: 1\nentry: review\nnodes:\n  - id: review\n    type: human_gate\n    end: passed\n";
  fill(field<HTMLTextAreaElement>("YAML", source), editedYaml);
  button(source, "Save").click();
  await vi.waitFor(() => expect(live.requests).toContainEqual({ route: `/api/v1/workflows/review-count?space_id=${space.space_id}`, method: "PUT", body: { yaml: editedYaml } }));
});

it("opens the daemon-backed Models & Providers dialog from Settings", async () => {
  const live = mountWorkbench();
  await live.open();
  button(live.host, "Models & Providers").click();
  await vi.waitFor(() => expect(node('[role="dialog"] [data-kit="dialog-title"]').textContent).toBe("Models & Providers"));
  await vi.waitFor(() => expect(live.requests).toContainEqual({ route: "/api/v1/models", method: "GET", body: undefined }));
});

it("diagnoses and restarts the native host, and verifies a signed update via Tauri", async () => {
  const live = mountWorkbench();
  await live.open();
  button(live.host, "Desktop maintenance").click();
  const dialog = node('[role="dialog"]');
  await vi.waitFor(() => expect(dialog.textContent).toContain("Host daemon ready"));
  expect(dialog.textContent).toContain("Sync status is unavailable.");
  button(dialog, "Verify update package").click();
  await vi.waitFor(() => expect(dialog.textContent).toContain("Verified version 4.5.6"));
  expect(live.nativeCalls).toContainEqual({ method: "verify_update_package", args: {} });
  button(dialog, "Restart Sidecar").click();
  await vi.waitFor(() => expect(live.nativeCalls.filter(call => call.method === "get_daemon_endpoint").length).toBeGreaterThan(1));
  expect(live.nativeCalls.map(call => call.method)).toEqual(expect.arrayContaining(["host_status", "host_restart", "logs_tail", "get_sync_status"]));
});

it("loads Work from the daemon and creates, focuses, prompts, and unfocuses with live writes", async () => {
  const live = mountWorkbench();
  await live.open();
  button(live.host, "Works & Fleet").click();
  await vi.waitFor(() => expect(field<HTMLSelectElement>("Focused Work", live.host).options.length).toBe(2));
  button(live.host, "Create Work").click();
  const dialog = node('[role="dialog"]');
  fill(field<HTMLInputElement>("Objective", dialog), "Prepare release");
  fill(field<HTMLTextAreaElement>("Acceptance criteria (one per line)", dialog), "Build passes\n\nRelease notes reviewed");
  button(dialog, "Create Work").click();
  const focus = field<HTMLSelectElement>("Focused Work", live.host);
  await vi.waitFor(() => expect([...focus.options].map(option => option.value)).toContain("new-work"));
  expect(live.requests).toContainEqual({ route: "/work", method: "POST", body: {
    space_id: space.space_id, objective: "Prepare release", acceptance_criteria: ["Build passes", "Release notes reviewed"],
  } });
  focus.value = "new-work";
  focus.dispatchEvent(new Event("change", { bubbles: true }));
  await vi.waitFor(() => expect(field<HTMLSelectElement>("Operating mode", live.host).value).toBe("work"));
  expect(focus.value).toBe("new-work");
  expect(live.requests).toContainEqual({ route: "/work/focus", method: "POST", body: { space_id: space.space_id, work_id: 8 } });
  fill(field<HTMLTextAreaElement>("Message", live.host), "Check the build");
  button(live.host, "Send message").click();
  await vi.waitFor(() => expect(live.requests).toContainEqual(expect.objectContaining({
    body: expect.objectContaining({ method: "session.prompt", params: expect.objectContaining({ expected_focus_epoch: 1 }) }),
  })));
  focus.value = "";
  focus.dispatchEvent(new Event("change", { bubbles: true }));
  await vi.waitFor(() => expect(live.requests).toContainEqual({ route: "/work/unfocus", method: "POST",
    body: { space_id: space.space_id } }));
  await vi.waitFor(() => expect(live.requests).toContainEqual(expect.objectContaining({
    body: expect.objectContaining({ method: "focus.release", params: expect.objectContaining({ expected_focus_epoch: 1 }) }),
  })));
  expect(focus.value).toBe("");
});

it("previews the redacted diagnostics and saves the archive through native IPC", async () => {
  const live = mountWorkbench();
  await live.open();
  const download = vi.spyOn(HTMLAnchorElement.prototype, "click").mockImplementation(() => {});
  button(live.host, "Desktop maintenance").click();
  const dialog = node('[role="dialog"]');
  button(dialog, "Preview bundle").click();
  await vi.waitFor(() => expect(dialog.textContent).toContain("Redactions in the bundle: 2"));
  expect(dialog.textContent).toContain("redaction-report.json");
  button(dialog, "Export ZIP").click();
  await vi.waitFor(() => expect(dialog.textContent).toContain("Diagnostic ZIP saved to /home/test/Downloads/kiana-diagnostics.zip"));
  expect(live.nativeCalls).toContainEqual({ method: "save_diagnostics_bundle",
    args: { archive: Array.from(new TextEncoder().encode("archive bytes")) } });
  expect(download).not.toHaveBeenCalled();
  expect(live.requests).toContainEqual({ route: "/api/v1/diagnostics/bundle/preview", method: "GET", body: undefined });
  expect(live.requests).toContainEqual({ route: "/api/v1/diagnostics/bundle/export", method: "POST", body: undefined });
});

it("downloads the diagnostic ZIP through the browser when native IPC is unavailable", async () => {
  const live = mountWorkbench();
  await live.open();
  vi.stubGlobal("__TAURI_INTERNALS__", undefined);
  const archiveUrl = vi.spyOn(URL, "createObjectURL").mockReturnValue("blob:fixture-diagnostics");
  const download = vi.spyOn(HTMLAnchorElement.prototype, "click").mockImplementation(function (this: HTMLAnchorElement) {
    expect(this.download).toBe("kiana-diagnostics.zip");
    expect(this.href).toBe("blob:fixture-diagnostics");
  });
  button(live.host, "Desktop maintenance").click();
  const dialog = node('[role="dialog"]');
  button(dialog, "Export ZIP").click();
  await vi.waitFor(() => expect(dialog.textContent).toContain("Diagnostic ZIP downloaded."));
  expect((archiveUrl.mock.calls[0][0] as Blob).type).toBe("application/zip");
  expect(download).toHaveBeenCalledOnce();
  expect(live.requests).toContainEqual({ route: "/api/v1/diagnostics/bundle/export", method: "POST", body: undefined });
});

it("reloads acceptance and evidence on a Space change even when the session and Work IDs match", async () => {
  const rpc = vi.fn(async (method: string, params: Readonly<Record<string, unknown>>) => {
    if (params.space_id === "failing-space") throw new DaemonError("E_CAPABILITY_DENIED", 403);
    if (method === "detail.read") throw new DaemonError("E_NOT_FOUND", 404);
    return { view: { findings: [{ evidence_refs: ["count-proof"] }] } };
  });
  const [spaceId, setSpaceId] = createSignal("startup");
  const result = createRoot(dispose => {
    cleanups.push(dispose);
    const t = createTranslator("en").t;
    return createLiveAcceptance({ client: { rpc: async <T,>(method: string, params = {}) => await rpc(method, params) as T },
      connected: () => true, work: () => submittedWork,
      sessionId: () => "same-id", spaceId, t: (key, args) => t(key as Parameters<typeof t>[0], args) });
  });
  for (const id of ["startup", "secondary"]) {
    setSpaceId(id);
    await vi.waitFor(() => expect(rpc).toHaveBeenCalledWith("acceptance.get", { work_uid: submittedWork.work_uid, space_id: id }));
    await vi.waitFor(() => expect(rpc).toHaveBeenCalledWith("detail.read", { id: "count-proof", space_id: id,
      kind: "evidence", view: { kind: "text", max_bytes: 16000 } }));
    await vi.waitFor(() => expect(result().error).toBe("Some verification evidence could not be loaded (E_NOT_FOUND)."));
  }
  setSpaceId("failing-space");
  await vi.waitFor(() => expect(result().error).toBe("Acceptance could not be loaded (E_CAPABILITY_DENIED)."));
});

it("passes the current Work revision to pause, resume, submit, verify, rework, accept, and close", async () => {
  const live = mountWorkbench();
  await live.open();
  button(live.host, "Works & Fleet").click();
  const focus = await vi.waitFor(() => {
    const select = field<HTMLSelectElement>("Focused Work", live.host);
    expect(select.options.length).toBe(2);
    return select;
  });
  focus.value = submittedHeader.workUid;
  focus.dispatchEvent(new Event("change", { bubbles: true }));
  await vi.waitFor(() => expect(field<HTMLSelectElement>("Operating mode", live.host).value).toBe("work"));
  const command = async (root: HTMLElement, label: string, command: string, expectedRevision: number, options = {}) => {
    await vi.waitFor(() => expect(button(root, label).disabled).toBe(false));
    button(root, label).click();
    await vi.waitFor(() => expect(live.requests).toContainEqual({ route: "/work/command", method: "POST",
      body: expect.objectContaining({ space_id: space.space_id, work_uid: submittedHeader.workUid, command,
        expected_revision: expectedRevision, expected_owner_epoch: 1, idempotency_key: expect.any(String), ...options }) }));
  };
  await command(live.host, "Pause Work", "run.pause", 1);
  await command(live.host, "Resume Work", "run.resume", 2);
  button(live.host, "Review").click();
  const panel = node('[role="tabpanel"] [data-cockpit="acceptance"]', live.host);
  const bound = { acceptance_key: acceptanceKey };
  await command(panel, "Verify submission", "acceptance.prove", 3, bound);
  await vi.waitFor(() => expect(panel.textContent).toContain("The Work action failed (E_CONFLICT)."));
  await command(panel, "Request rework", "acceptance.replan", 3, bound);
  await command(live.host, "Submit Work", "acceptance.submit", 4);
  await vi.waitFor(() => expect(button(panel, "Accept without verification").disabled).toBe(false));
  button(panel, "Accept without verification").click();
  const reason = field<HTMLInputElement>("Reason for accepting without verification", panel);
  expect(button(panel, "Accept without verification").disabled).toBe(true);
  fill(reason, "   ");
  expect(button(panel, "Accept without verification").disabled).toBe(true);
  fill(reason, "  Checked on the staging machine  ");
  await command(panel, "Accept without verification", "acceptance.accept_unverified", 5, {
    ...bound, payload: { confirm: true, reason_code: "Checked on the staging machine" },
  });
  await command(panel, "Close Work", "acceptance.close_or_reconcile", 6, { ...bound, payload: { confirm: true } });
  await vi.waitFor(() => expect(panel.textContent).not.toContain("Close Work"));
});

it("creates, renames, and deletes files and creates folders through the selected Space", async () => {
  const live = mountWorkbench();
  await live.open();
  const operate = async (trigger: string, label: string, value?: string) => {
    button(live.host, trigger).click();
    const dialog = node('[role="dialog"]');
    if (value !== undefined) fill(field<HTMLInputElement>("Workspace-relative path", dialog), value);
    node<HTMLButtonElement>('button[type="submit"]', dialog).click();
    expect(dialog.textContent).toContain(label);
    return dialog;
  };
  const blocked = await operate("New file", "New file", "blocked.txt");
  await vi.waitFor(() => expect(blocked.textContent).toContain("The file operation failed (E_CONFLICT)."));
  fill(field<HTMLInputElement>("Workspace-relative path", blocked), "draft.txt");
  node<HTMLButtonElement>('button[type="submit"]', blocked).click();
  const tree = node(".live-file-tree", live.host);
  await vi.waitFor(() => expect(tree.textContent).toContain("draft.txt"));
  await operate("Rename draft.txt", "Rename", "review.txt");
  await vi.waitFor(() => expect(tree.textContent).toContain("review.txt"));
  const remove = await operate("Delete review.txt", "Delete");
  expect(remove.textContent).toContain("Permanently delete review.txt");
  await vi.waitFor(() => expect(tree.textContent).not.toContain("review.txt"));
  await operate("New folder", "New folder", "src/notes");
  await vi.waitFor(() => expect(tree.textContent).toContain("notes"));
  for (const body of [{ op: "create", path: "draft.txt" }, { op: "mkdir", path: "src/notes" },
    { op: "rename", path: "draft.txt", to_path: "review.txt" }, { op: "delete", path: "review.txt" }]) {
    expect(live.requests).toContainEqual({ route: live.spaceRoute + "/file-ops", method: "POST", body });
  }
});

it("refreshes the file tree and Git diff only for the Space named by a watcher event", async () => {
  const live = mountWorkbench();
  await live.open();
  button(live.host, "Local Changes & Diff").click();
  const project = node(".live-file-tree", live.host);
  const changes = node('section[aria-label="Local Changes"]', live.host);
  await vi.waitFor(() => expect(changes.textContent).toContain(path));
  live.replaceTreeAndDiff("created-by-terminal.txt");
  live.event("workspace.files.changed", { space_id: "other-space", paths: ["created-by-terminal.txt"] });
  expect(project.textContent).not.toContain("created-by-terminal.txt");
  expect(changes.textContent).not.toContain("created-by-terminal.txt");
  live.event("workspace.files.changed", { space_id: space.space_id, paths: ["created-by-terminal.txt"] });
  await vi.waitFor(() => expect(project.textContent).toContain("created-by-terminal.txt"));
  await vi.waitFor(() => expect(changes.textContent).toContain("created-by-terminal.txt"));
  expect(live.requests.filter(call => call.route.startsWith(`${live.spaceRoute}/git/diff`)).length).toBeGreaterThan(1);
});

it("displays daemon extension dialogs, notifications and statuses and returns scoped replies", async () => {
  const live = mountWorkbench();
  await live.open();
  const scope = { space_id: space.space_id, session_id: "fixture-session" };
  const send = (request_id: string, method: string, values = {}) =>
    live.event("extension.ui.request", { ...scope, request_id, method, ...values });
  live.event("extension.ui.request", { ...scope, session_id: "other-session", request_id: "foreign", method: "confirm", title: "Foreign" });
  expect(document.body.textContent).not.toContain("Foreign");
  send("note", "notify", { message: "Lint report finished", level: "warning" });
  send("status", "set_status", { key: "lint", text: "Lint 2/3" });
  expect(live.host.textContent).toContain("Lint report finished");
  expect(live.host.textContent).toContain("Lint 2/3");
  send("status-clear", "set_status", { key: "lint", text: null });
  expect(live.host.textContent).not.toContain("Lint 2/3");

  send("confirm", "confirm", { title: "Proceed with analysis?", message: "The current report will be updated." });
  send("select", "select", { title: "Choose environment", options: ["Staging", "Local"] });
  const dial = () => node('[role="dialog"]');
  await vi.waitFor(() => expect(dial().textContent).toContain("Proceed with analysis?"));
  button(dial(), "Decline").click();
  await vi.waitFor(() => expect(dial().textContent).toContain("Choose environment"));
  button(dial(), "Local").click();
  await vi.waitFor(() => expect(document.querySelector('[role="dialog"]')).toBeNull());

  send("input", "input", { title: "Project alias", prefill: "current-alias", placeholder: "alias" });
  const input = field<HTMLInputElement>("Project alias", dial());
  expect(input.value).toBe("current-alias");
  fill(input, "selected-alias");
  button(dial(), "Submit").click();
  await vi.waitFor(() => expect(document.querySelector('[role="dialog"]')).toBeNull());

  send("editor", "editor", { title: "Edit template", prefill: "Line one\nLine two" });
  expect(field<HTMLTextAreaElement>("Edit template", dial()).value).toBe("Line one\nLine two");
  button(dial(), "Cancel").click();
  await vi.waitFor(() => expect(document.querySelector('[role="dialog"]')).toBeNull());
  send("timeout", "editor", { title: "This will expire" });
  expect(dial().textContent).toContain("This will expire");
  live.event("extension.ui.closed", { ...scope, request_id: "timeout" });
  await vi.waitFor(() => expect(document.querySelector('[role="dialog"]')).toBeNull());
  expect(live.requests.filter(call => call.route === "/extension/ui/respond").map(call => call.body)).toEqual([
    { request_id: "confirm", confirmed: false }, { request_id: "select", value: "Local" },
    { request_id: "input", value: "selected-alias" }, { request_id: "editor", cancelled: true },
  ]);
});

it("opens a Space file with double Shift, retains edits in a split editor, and switches keymaps and layouts", async () => {
  const live = mountWorkbench();
  await live.open();

  for (let tap = 0; tap < 2; tap++) {
    key("Shift", { code: "ShiftLeft", shiftKey: true });
    key("Shift", { code: "ShiftLeft" }, "keyup");
  }
  const palette = node('[role="dialog"]');
  expect(button(palette, "Symbols")).toBeDefined();
  button(palette, "Files").click();
  const search = node<HTMLInputElement>('input[role="combobox"]', palette);
  fill(search, "main.ts");
  await vi.waitFor(() => expect(palette.querySelector('[role="option"][aria-selected="true"]')?.textContent).toContain(path));
  key("Enter", {}, "keydown", search);

  await vi.waitFor(() => expect(live.host.querySelector('section[aria-label="Code editor"]')).not.toBeNull());
  const editor = node('section[aria-label="Code editor"]', live.host);
  expect(node('[aria-label="Open files"] [aria-selected="true"]', editor).textContent).toContain("main.ts");
  const input = () => node<HTMLTextAreaElement>(`textarea[aria-label="${path}"]`, editor);
  await vi.waitFor(() => expect(input().value).toBe(initialContent));
  key("7", { code: "Digit7", altKey: true });
  const structure = node('section[aria-label="Structure"]', live.host);
  await vi.waitFor(() => expect(button(structure, "count")).toBeDefined());
  live.diagnose();
  key("6", { code: "Digit6", altKey: true });
  const problems = node('section[aria-label="Problems & Verification"]', live.host);
  expect(problems.textContent).toContain("Count needs validation");
  button(problems, "Ask Kiana to fix").click();
  await vi.waitFor(() => expect(live.requests).toContainEqual(expect.objectContaining({ route: "/rpc", method: "POST",
    body: expect.objectContaining({ method: "steer", params: { session_id: "fixture-session",
      text: expect.stringContaining("Count needs validation"), anchors: [{ kind: "file_range", path, start_line: 1, end_line: 1 }] } }) })));
  fill(input(), "local draft\n");
  live.disk("another writer\n");
  live.event("workspace.fs_changed", { space_id: space.space_id, path, kind: "modify" });
  await vi.waitFor(() => expect(node(".editor-conflict", editor).textContent).toContain("Your draft is preserved"));
  expect(input().value).toBe("local draft\n");
  button(editor, "Pin main.ts").click();
  expect(button(editor, "Close main.ts").disabled).toBe(true);
  button(editor, "Split right").click();
  expect(editor.querySelectorAll('[aria-label="Open files"]')).toHaveLength(2);

  const keymap = node<HTMLSelectElement>('select:has(option[value="jetbrains"])', live.host);
  expect(keymap.value).toBe("jetbrains");
  keymap.value = "vscode";
  keymap.dispatchEvent(new Event("change", { bubbles: true }));
  expect(localStorage.getItem("kiana.ide.keymap")).toBe("vscode");
  key("p", { code: "KeyP", ctrlKey: true });
  const files = node('[role="dialog"]');
  expect(button(files, "Files").getAttribute("aria-pressed")).toBe("true");
  key("Escape", {}, "keydown", node('input[role="combobox"]', files));
  await vi.waitFor(() => expect(document.querySelector('[role="dialog"]')).toBeNull());
  key("f", { code: "KeyF", ctrlKey: true, shiftKey: true });
  const workspaceSearch = node('[role="dialog"]');
  expect(button(workspaceSearch, "Find in Workspace").getAttribute("aria-pressed")).toBe("true");
  const query = node<HTMLInputElement>('form input:not([type="checkbox"])', workspaceSearch);
  fill(query, "count");
  await vi.waitFor(() => expect(workspaceSearch.querySelector(".u2-match-line mark")?.textContent).toBe("count"));
  expect(live.requests.some(request => request.route.startsWith(`${live.spaceRoute}/search?q=count&`))).toBe(true);
  key("Escape", {}, "keydown", query);
  await vi.waitFor(() => expect(document.querySelector('[role="dialog"]')).toBeNull());
  key("#", { code: "Digit3", ctrlKey: true, shiftKey: true });
  expect(localStorage.getItem("kiana.ide.layout")).toBe("review-diff");
  expect(live.host.querySelector("[data-preset]")?.getAttribute("data-preset")).toBe("command");
});

it("reviews real Git hunks and applies controls from the streamed Context X-Ray", async () => {
  const live = mountWorkbench();
  await live.open();

  button(live.host, "Local Changes & Diff").click();
  const changes = node('section[aria-label="Local Changes"]', live.host);
  await vi.waitFor(() => expect(changes.textContent).toContain(path));
  live.event("cockpit.file_touch", { space_id: space.space_id, path, touch: "verified" });
  expect(changes.textContent).toContain("File verified");
  button(changes, "Stage").click();
  await vi.waitFor(() => expect(button(changes, "Undo").disabled).toBe(false));
  expect(live.requests).toContainEqual({ route: `${live.spaceRoute}/git/hunk`, method: "POST",
    body: { path, hunk_id: hunk.hunk_id, action: "stage" } });
  button(changes, "Undo").click();
  await vi.waitFor(() => expect(changes.textContent).toContain("Hunk change undone."));
  expect(live.requests).toContainEqual({ route: `${live.spaceRoute}/git/undo`, method: "POST", body: { undo_id: "undo-hunk" } });
  button(changes, "Blame").click();
  await vi.waitFor(() => expect(changes.textContent).toContain("Review author"));
  expect(live.requests).toContainEqual({ route: `${live.spaceRoute}/git/blame?path=src%2Fmain.ts`, method: "GET", body: undefined });
  button(changes, "Comment on line…").click();
  fill(node<HTMLTextAreaElement>('textarea[name="note"]', changes), "Check this count.");
  button(changes, "Add comment").click();
  button(changes, "Send 1 comment to Agent").click();
  await vi.waitFor(() => expect(changes.textContent).toContain("Review comments sent."));
  expect(live.requests).toContainEqual(expect.objectContaining({ route: "/rpc", method: "POST",
    body: expect.objectContaining({ method: "steer", params: { session_id: "fixture-session",
      text: expect.stringContaining("Check this count."), anchors: [{ kind: "diff_hunk", path, hunk_id: hunk.hunk_id }] } }) }));

  button(changes, "Commit…").click();
  const commit = node('[role="dialog"]');
  fill(node<HTMLTextAreaElement>("textarea", commit), "Review commit");
  button(commit, "Commit selected files").click();
  await vi.waitFor(() => expect(commit.textContent).toContain("Secret Shield blocked this commit."));
  expect(live.requests).toContainEqual({ route: `${live.spaceRoute}/git/commit`, method: "POST",
    body: { message: "Review commit", files: [path], run_secret_shield: true } });
  button(commit, "Close").click();

  const rawPrompt = "Use the current working directory.\n  Keep path and command literals intact.\n";
  const report = { context_revision: 1, cache_hit_ratio: 0, window_limit: 1000,
    buckets: [{ kind: "memory", tokens: 25, items: [{ id: "live-memory", excludable: true }] },
      { kind: "files", tokens: 20, items: [{ path }] }],
    system_prompt_layers: Array.from({ length: 7 }, (_, index) => ({ layer: index + 1, tokens: 7 + index,
      cache: index < 3 ? "CACHED_PREFIX" : "DYNAMIC_SUFFIX", sections: [`live-layer-${index + 1}`],
      raw_prompt: index === 6 ? rawPrompt : undefined })),
    cache_ledger: {
      latest_reason: "normal_suffix_growth", normal_suffix_growth: { requests: 1, tokens: 36 },
      compaction_repay: { requests: 0, tokens: 0 }, upstream_ttl_expired: { requests: 0, tokens: 0 },
      model_or_prefix_changed: { requests: 0, tokens: 0 },
    },
  };
  live.event("cockpit.context_xray", report);
  button(live.host, "Context X-Ray").click();
  const context = node('[data-cockpit="context"]', live.host);
  expect(context.querySelectorAll(".cockpit-prompt-layers li")).toHaveLength(7);
  expect(context.textContent).toContain("live-layer-7");
  node("details:has(> .cockpit-prompt-layers) > summary", context).click();
  const expansion = () => node<HTMLDetailsElement>("[data-prompt-expansion]", context);
  node("summary", expansion()).click();
  expect(expansion().open).toBe(true);
  expect(node("[data-prompt-raw]", expansion()).textContent).toBe(rawPrompt);

  const { t } = createTranslator("en");
  const latest = () => node("[data-cache-miss-latest]", context).textContent;
  expect(latest()).toContain(t("cockpit.cache_miss.normal_suffix_growth"));
  live.event("cockpit.context_xray", { ...report, cache_ledger: {
    ...report.cache_ledger, latest_reason: "model_or_prefix_changed", model_or_prefix_changed: { requests: 1, tokens: 45 },
  } });
  expect(latest()).toContain(t("cockpit.cache_miss.model_or_prefix_changed"));
  expect(node('[data-cache-miss-cause="model_or_prefix_changed"]', context).textContent)
    .toContain(t("cockpit.cache_miss_counts", { requests: 1, tokens: 45 }));
  expect(node("[data-context-cache]", context).textContent).toBe("0%");
  expect(expansion().open).toBe(true);
  expect(node("[data-prompt-raw]", expansion()).textContent).toBe(rawPrompt);

  const file = () => node(`[data-context-file="${path}"]`, context);
  const memory = () => node('[data-memory-id="live-memory"]', context);
  button(file(), "Pin file").click();
  button(memory(), "Exclude memory").click();
  await vi.waitFor(() => {
    expect(file().dataset.pinned).toBe("true");
    expect(memory().dataset.excluded).toBe("true");
  });
  expect(live.requests).toContainEqual({ route: `${live.spaceRoute}/context/pin`, method: "POST", body: { path, pinned: true } });
  expect(live.requests).toContainEqual({ route: `${live.spaceRoute}/context/exclude-memory`, method: "POST",
    body: { memory_id: "live-memory", excluded: true } });
});

it("shows all four acceptance layers without treating a submitted Work as accepted", async () => {
  const live = mountWorkbench();
  await live.open();
  key("#", { code: "Digit3", ctrlKey: true, shiftKey: true });
  await vi.waitFor(() => expect(live.host.querySelector('select:has(option[value="fixture-work"])')).not.toBeNull());
  const work = node<HTMLSelectElement>('select:has(option[value="fixture-work"])', live.host);
  work.value = submittedWork.work_uid;
  work.dispatchEvent(new Event("change", { bubbles: true }));
  const acceptance = node('[data-cockpit="acceptance"]', live.host);
  await vi.waitFor(() => expect(acceptance.textContent).toContain("Independent count check passed."));
  expect(node('[data-layer="build"]', acceptance).dataset.state).toBe("passed");
  expect(node('[data-layer="unit-test"]', acceptance).dataset.state).toBe("passed");
  expect(node('[data-layer="verification"]', acceptance).dataset.state).toBe("passed");
  expect(node('[data-layer="acceptance"]', acceptance).dataset.state).toBe("open");
});

it("renders the Workspace Trust banner for untrusted folders, trusts via API, and opens ModelsSettings from the effort badge", async () => {
  const live = mountWorkbench({ initialTrusted: false });
  await live.open();

  const banner = node(".live-trust-banner", live.host);
  expect(banner.textContent).toContain("Untrusted folder — restricted mode");
  expect(banner.textContent).toContain(space.root_path);

  button(live.host, "Terminal").click();
  await vi.waitFor(() => expect(button(live.host, "New terminal").disabled).toBe(true));

  button(banner, "Trust Folder").click();
  await vi.waitFor(() => expect(live.host.querySelector(".live-trust-banner")).toBeNull());
  expect(live.requests).toContainEqual({ route: `${live.spaceRoute}/trust`, method: "POST", body: { trusted: true } });
  expect(button(live.host, "New terminal").disabled).toBe(false);

  const effort = node<HTMLButtonElement>("button.live-effort", live.host);
  effort.click();
  await vi.waitFor(() => expect(node('[role="dialog"] [data-kit="dialog-title"]').textContent).toBe("Models & Providers"));
  await vi.waitFor(() => expect(button(document, "Use for Chat").disabled).toBe(false));
  const thinking = field<HTMLSelectElement>("Default thinking level", document);
  thinking.value = "high";
  thinking.dispatchEvent(new Event("change", { bubbles: true }));
  button(document, "Use for Chat").click();
  await vi.waitFor(() => expect(live.requests).toContainEqual({
    route: "/api/v1/models/active",
    method: "PUT",
    body: { provider: "ollama", model_id: "qwen3:8b", thinking_level: "high" },
  }));
  await vi.waitFor(() => expect(effort.textContent).toContain("high → high"));
});

it("wires cockpit controls: PlanDagDrawer, MissionPulseBar, ExecCellGroup, ContextXRay commands, allow_always approval, and collapsible chat", async () => {
  const live = mountWorkbench();
  live.disk(initialContent, [{ kind: "modify", start_line: 1, end_line: 1, worker: "builder", step_label: "Update count" }]);
  await live.open();

  // 1. Live execution phase -> ExecCellGroup steer
  live.event("cockpit.exec_cell", {
    cell_id: "cell-1", space_id: space.space_id, phase_id: "phase-edit", phase_title: "Edit source",
    category: "write", status: "running", items: [{ tool: "edit", target: path }],
  });
  const exec = node('[data-cockpit="execution"]', live.host);
  await vi.waitFor(() => expect(button(exec, "Steer")).toBeDefined());
  button(exec, "Steer").click();
  const execNote = node<HTMLTextAreaElement>("textarea", exec);
  fill(execNote, "Preserve exported type");
  button(exec, "Send note").click();
  await vi.waitFor(() => expect(live.requests).toContainEqual(expect.objectContaining({
    route: "/rpc", method: "POST",
    body: expect.objectContaining({
      method: "steer",
      params: expect.objectContaining({
        session_id: "fixture-session",
        text: "Preserve exported type",
        anchors: [{ kind: "plan_step", step_id: "phase-edit" }],
      }),
    }),
  })));

  // 2. PlanDagDrawer projects live workflow/run steps and submits anchored plan_step comments
  button(live.host, "Plan & DAG").click();
  const planDrawer = node('[data-cockpit="plan"]', live.host);
  await vi.waitFor(() => expect(planDrawer.textContent).toContain("Edit source"));
  button(planDrawer, "Comment on step").click();
  const planNote = node<HTMLTextAreaElement>("textarea", planDrawer);
  fill(planNote, "Double check boundary");
  button(planDrawer, "Send note").click();
  await vi.waitFor(() => expect(live.requests).toContainEqual(expect.objectContaining({
    route: "/rpc", method: "POST",
    body: expect.objectContaining({
      method: "steer",
      params: expect.objectContaining({
        session_id: "fixture-session",
        text: "Double check boundary",
        anchors: [{ kind: "plan_step", step_id: "phase-edit" }],
      }),
    }),
  })));

  // 3. ContextXRay /compact and /handoff commands
  live.event("cockpit.context_xray", {
    context_revision: 4, cache_hit_ratio: 0.75, window_limit: 1000,
    buckets: [{ kind: "rules", tokens: 200, items: [] }],
  });
  button(live.host, "Context X-Ray").click();
  const contextPanel = node('[data-cockpit="context"]', live.host);
  await vi.waitFor(() => expect(button(contextPanel, "Compact")).toBeDefined());
  button(contextPanel, "Compact").click();
  await vi.waitFor(() => expect(live.requests).toContainEqual(expect.objectContaining({
    route: "/rpc", method: "POST",
    body: expect.objectContaining({
      method: "session.compact",
      params: expect.objectContaining({ session_id: "fixture-session", expected_focus_epoch: 0 }),
    }),
  })));
  await vi.waitFor(() => expect(contextPanel.textContent).toContain("Context is smaller."));
  button(contextPanel, "Handoff").click();
  await vi.waitFor(() => expect(contextPanel.textContent).toContain("Handoff for the current conversation."));
  expect(contextPanel.textContent).toContain("Review the result.");
  expect(live.requests).toContainEqual(expect.objectContaining({ body: expect.objectContaining({ method: "session.handoff" }) }));
  expect(live.requests.some(request => (request.body as { method?: string } | undefined)?.method === "session.prompt")).toBe(false);

  // 4. MissionPulseBar renders live budget, steer, and stop
  const missionBar = node('[data-cockpit="mission"]', live.host);
  await vi.waitFor(() => expect(missionBar.textContent).toContain("200"));
  button(missionBar, "Steer").click();
  const missionSteer = node(".live-mission-steer", live.host);
  fill(node<HTMLTextAreaElement>("textarea", missionSteer), "Focus on tests");
  button(missionSteer, "Send note").click();
  await vi.waitFor(() => expect(live.requests).toContainEqual(expect.objectContaining({
    route: "/rpc", method: "POST",
    body: expect.objectContaining({
      method: "steer",
      params: expect.objectContaining({ session_id: "fixture-session", text: "Focus on tests" }),
    }),
  })));
  button(missionBar, "Stop").click();
  await vi.waitFor(() => expect(live.requests).toContainEqual(expect.objectContaining({
    route: "/rpc", method: "POST",
    body: expect.objectContaining({ method: "session.interrupt", params: expect.objectContaining({ session_id: "fixture-session" }) }),
  })));

  // 5. InlineApprovalCard enables Approve for non-command/non-path JSON args and submits allow_always
  live.event("approval.requested", {
    session_id: "fixture-session", approval_id: "apr-json", tool_name: "webhook_call",
    deadline_at_ms: Date.now() + 60_000, decision_seq: 9,
  });
  await vi.waitFor(() => expect(missionBar.querySelector(".cockpit-status-button")).not.toBeNull());
  node<HTMLButtonElement>(".cockpit-status-button", missionBar).click();
  await vi.waitFor(() => expect(live.host.querySelector('[data-cockpit="approval"] .cockpit-approval-args')).not.toBeNull());
  const approvalCard = node('[data-cockpit="approval"]', live.host);
  expect(approvalCard.textContent).toContain("https://example.test/hook");
  button(approvalCard, "Remember permission").click();
  await vi.waitFor(() => expect(live.requests).toContainEqual(expect.objectContaining({
    route: "/rpc", method: "POST",
    body: expect.objectContaining({
      method: "approval.decide",
      params: expect.objectContaining({
        approval_id: "apr-json",
        decision: "allow_always",
        scope: { tool: "webhook_call" },
      }),
    }),
  })));

  // 6. Open file and collapse/expand chat in Focus IDE preset (Mod+Shift+2)
  const fileBtn = await vi.waitFor(() => button(live.host, "main.ts"));
  fileBtn.click();
  await vi.waitFor(() => expect(live.host.querySelector(".live-editor-chat-bar")).not.toBeNull());
  key("@", { code: "Digit2", ctrlKey: true, shiftKey: true });
  await vi.waitFor(() => expect(node(".live-editor-chat", live.host).dataset.collapsed).toBe("true"));
  button(live.host, "Show chat").click();
  expect(node(".live-editor-chat", live.host).dataset.collapsed).toBeUndefined();
});
