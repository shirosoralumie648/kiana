import assert from "node:assert/strict";
import { once } from "node:events";
import test from "node:test";
import { KianaDaemonClient, pickDaemonFolder } from "../src/api/kianaClient.ts";

const endpoint = { base_url: "http://127.0.0.1:31888", ws_url: "ws://127.0.0.1:31888", token: "local-test-token" };

class TestSocket extends EventTarget {
  onclose: (() => void) | null = null;
  onerror: (() => void) | null = null;
  onmessage: ((message: MessageEvent) => void) | null = null;
  binaryType: BinaryType = "blob";
  readonly url: URL;

  constructor(url: string) {
    super();
    this.url = new URL(url);
  }

  frame(value: unknown) {
    this.onmessage?.(new MessageEvent("message", { data: JSON.stringify(value) }));
  }

  close() {
    this.onclose?.();
  }
}

test("event replay resnapshots on overflow and a regressed watermark from the same session", { timeout: 8_000 }, async t => {
  const arrival = new EventTarget();
  const sockets: TestSocket[] = [];
  let snapshots = 0;
  let pages = 0;
  t.mock.method(globalThis, "WebSocket", function (url: string) {
    const socket = new TestSocket(url);
    sockets.push(socket);
    setTimeout(() => arrival.dispatchEvent(new Event("socket")), 0);
    return socket;
  });
  t.mock.method(globalThis, "fetch", async (path: string, options: RequestInit) => {
    const headers = new Headers(options.headers);
    switch (new URL(path).pathname) {
      case "/healthz":
        assert.equal(headers.get("authorization"), null);
        return new Response("ok");
      case "/rpc": {
        assert.equal(headers.get("authorization"), "Bearer local-test-token");
        const { id, method, params, v, schema_version } = JSON.parse(String(options.body));
        assert.equal(v, 1);
        assert.equal(schema_version, 3);
        if (method === "hello") {
          assert.deepEqual(params, {
            protocol: { min: 1, max: 1 }, protocol_schema: { min: 3, max: 3 }, client: { purpose: "daemon-rpc" },
          });
          return Response.json({ id, v: 1, result: { protocol: 1 } });
        }
        assert.equal(method, "foreground.snapshot");
        snapshots++;
        return Response.json({
          id, v: 1, result: { schema_version: 3, session_id: "test", watermark_seq: 91, focus: {}, work_views: [] },
        });
      }
      case "/events/latest": {
        assert.equal(headers.get("authorization"), "Bearer local-test-token");
        const since = [1, 12, 4][pages++];
        return Response.json({ since, events: [{ type: "workspace.fs_changed", seq: since }] });
      }
      case "/events/ticket":
        assert.equal(options.method, "POST");
        assert.equal(options.body, undefined);
        assert.equal(headers.get("authorization"), "Bearer local-test-token");
        return Response.json({ ticket: `test-ticket-${sockets.length}` });
      default:
        assert.fail(`Unexpected path ${path}`);
    }
  });
  const received: number[] = [];
  const statuses: string[] = [];
  const resnapshots: { session?: string; resnapshot?: boolean; eventsSeen: number }[] = [];
  const client = new KianaDaemonClient({ endpoint });
  const stop = client.start({
    onStatus: status => statuses.push(status),
    onEvent: event => received.push(event.seq),
    onSnapshot(_snapshot, _space, session, resnapshot) {
      resnapshots.push({ session, resnapshot, eventsSeen: received.length });
    },
  });
  t.after(stop);
  await once(arrival, "socket", { signal: AbortSignal.timeout(3_000) });
  assert.equal(sockets[0].url.searchParams.get("from_seq"), "1");
  assert.equal(sockets[0].url.searchParams.get("ticket"), "test-ticket-0");
  assert.equal(sockets[0].url.searchParams.has("token"), false);
  sockets[0].frame({ type: "server.connected", seq: 8 });
  assert.equal(client.lastSeq, 8);
  sockets[0].frame({ type: "workspace.fs_changed", seq: 2 });
  sockets[0].close();

  await once(arrival, "socket", { signal: AbortSignal.timeout(3_000) });
  // Connection watermarks arrive before replay and must never skip durable events.
  assert.equal(sockets[1].url.searchParams.get("from_seq"), "2");
  sockets[1].frame({ type: "server.connected", seq: 12 });
  sockets[1].frame({ type: "overflow", seq: 2, data: { resnapshot_required: true } });

  await once(arrival, "socket", { signal: AbortSignal.timeout(3_000) });
  assert.equal(sockets[2].url.searchParams.get("from_seq"), "12");
  sockets[2].frame({ type: "server.connected", seq: 12 });
  assert.deepEqual(received, [1, 2, 12]);
  assert.deepEqual(statuses, ["connecting", "online", "reconnecting", "online", "reconnecting", "online"]);
  assert.equal(pages, 2);
  assert.equal(snapshots, 3);
  sockets[2].close();

  await once(arrival, "socket", { signal: AbortSignal.timeout(3_000) });
  assert.equal(sockets[3].url.searchParams.get("from_seq"), "12");
  sockets[3].frame({ type: "server.connected", seq: 4, session_id: "test" });

  await once(arrival, "socket", { signal: AbortSignal.timeout(3_000) });
  assert.equal(sockets[4].url.searchParams.get("from_seq"), "4");
  sockets[4].frame({ type: "server.connected", seq: 4, session_id: "test" });
  assert.equal(statuses.at(-1), "online");
  assert.deepEqual(received, [1, 2, 12, 4]);
  assert.deepEqual(resnapshots, [
    { session: "test", resnapshot: false, eventsSeen: 0 },
    { session: "test", resnapshot: false, eventsSeen: 2 },
    { session: "test", resnapshot: true, eventsSeen: 2 },
    { session: "test", resnapshot: false, eventsSeen: 3 },
    { session: "test", resnapshot: true, eventsSeen: 3 },
  ]);
  assert.equal(pages, 3);
});

test("online requires both IDE WebSocket and WP21 stream admission", { timeout: 5_000 }, async t => {
  const attached = new EventTarget();
  const statuses = new EventTarget();
  const observed: string[] = [];
  let socket!: TestSocket;
  let stream!: ReadableStreamDefaultController<Uint8Array>;
  let subscriptionId!: string;
  let streamClosed = false;
  t.mock.method(globalThis, "WebSocket", function (url: string) {
    socket = new TestSocket(url);
    setTimeout(() => attached.dispatchEvent(new Event("socket")), 0);
    return socket;
  });
  t.mock.method(globalThis, "fetch", async (path: string, options: RequestInit) => {
    const url = new URL(path);
    if (url.pathname === "/healthz") return new Response("ok");
    if (url.pathname === "/events/latest") return Response.json({ since: 0, events: [] });
    if (url.pathname === "/events/ticket") return Response.json({ ticket: "ready-ticket" });
    assert.equal(url.pathname, "/rpc");
    const { id, method, params } = JSON.parse(String(options.body));
    if (method === "hello") return Response.json({ id, v: 1, result: { protocol: 1 } });
    if (method === "foreground.snapshot") {
      return Response.json({
        id, v: 1, result: { schema_version: 3, session_id: "ready", watermark_seq: 2, focus: {}, work_views: [] },
      });
    }
    assert.equal(method, "sessions.subscribe");
    assert.equal(url.searchParams.get("stream"), "1");
    assert.deepEqual(params, { session_id: "ready", since: 2 });
    subscriptionId = id;
    return new Response(new ReadableStream<Uint8Array>({
      start(controller) {
        stream = controller;
        options.signal?.addEventListener("abort", () => {
          if (!streamClosed) controller.error(options.signal?.reason);
        }, { once: true });
        attached.dispatchEvent(new Event("stream"));
      },
    }), { headers: { "Content-Type": "text/event-stream" } });
  });
  const socketReady = once(attached, "socket");
  const streamReady = once(attached, "stream");
  const client = new KianaDaemonClient({ endpoint });
  const stop = client.start({
    onStatus(status) {
      observed.push(status);
      statuses.dispatchEvent(new Event(status));
    },
    onSnapshot() {},
    onEvent() {},
    onSessionEvent() {},
  });
  t.after(stop);
  await Promise.all([socketReady, streamReady]);
  socket.frame({ type: "server.connected", seq: 0 });
  assert.deepEqual(observed, ["connecting"]);

  const online = once(statuses, "online");
  stream.enqueue(new TextEncoder().encode(`data: ${JSON.stringify({
    id: subscriptionId, v: 1, result: { accepted: true },
  })}\n\n`));
  await online;

  const reconnecting = once(statuses, "reconnecting");
  streamClosed = true;
  stream.close();
  await reconnecting;
  assert.deepEqual(observed, ["connecting", "online", "reconnecting"]);
});

test("Tauri endpoint and folder selection use native IPC", async t => {
  const methods: string[] = [];
  const prior = Object.getOwnPropertyDescriptor(globalThis, "__TAURI_INTERNALS__");
  Object.defineProperty(globalThis, "__TAURI_INTERNALS__", {
    configurable: true,
    value: {
      async invoke(method: string, args: object) {
        assert.deepEqual(args, {});
        methods.push(method);
        return method === "get_daemon_endpoint" ? endpoint : "/workspace";
      },
    },
  });
  t.after(() => {
    if (prior) Object.defineProperty(globalThis, "__TAURI_INTERNALS__", prior);
    else Reflect.deleteProperty(globalThis, "__TAURI_INTERNALS__");
  });
  t.mock.method(globalThis, "fetch", async (path: string, options: RequestInit) => {
    assert.equal(path, endpoint.base_url + "/api/v1/spaces");
    assert.equal(new Headers(options.headers).get("authorization"), "Bearer local-test-token");
    return Response.json([]);
  });
  assert.deepEqual(await new KianaDaemonClient().listSpaces(), []);
  assert.equal(await pickDaemonFolder(), "/workspace");
  assert.deepEqual(methods, ["get_daemon_endpoint", "pick_folder"]);
});

test("invalid endpoint cannot forward daemon credentials", async t => {
  const request = t.mock.method(globalThis, "fetch", async () => assert.fail("Credentials left the loopback"));
  const remote = new KianaDaemonClient({ endpoint: { base_url: "https://example.test", token: endpoint.token } });
  await assert.rejects(remote.listSpaces(), { code: "E_INVALID_DAEMON_ENDPOINT" });
  const crossedSocket = new KianaDaemonClient({
    endpoint: { ...endpoint, ws_url: "ws://127.0.0.1:31889" },
  });
  await assert.rejects(crossedSocket.terminalSocket("space", "pty"), { code: "E_INVALID_DAEMON_ENDPOINT" });
  assert.equal(request.mock.callCount(), 0);
});

test("trustSpace, active model endpoints, and DaemonError message propagation", async t => {
  const seen: { method: string; path: string; body: unknown }[] = [];
  t.mock.method(globalThis, "fetch", async (url: string, options: RequestInit) => {
    const path = new URL(url).pathname;
    const method = options.method ?? "GET";
    const body = options.body ? JSON.parse(String(options.body)) : undefined;
    seen.push({ method, path, body });
    if (path === "/api/v1/spaces/sp_demo/trust" && method === "POST") {
      return Response.json({
        space_id: "sp_demo", root_path: "/workspace/demo", name: "demo", git_branch: null,
        is_worktree: false, trusted: true, active_work_uid: null, lsp_statuses: {},
      });
    }
    if (path === "/api/v1/models/active" && method === "GET") {
      return Response.json({
        provider: "ollama", model_id: "qwen3:8b", thinking_level: "medium", effective_thinking: "medium",
        clamped: false, budget_tokens: null, configured: true, available: true,
        supported_thinking_levels: ["off", "low", "medium", "high"],
      });
    }
    if (path === "/api/v1/models/active" && method === "PUT") {
      return Response.json({
        code: "E_MODEL_AUTH",
        message: "Missing API key for provider 'openai'",
      }, { status: 400 });
    }
    return Response.json({ code: "E_NOT_FOUND", message: "Not found" }, { status: 404 });
  });

  const client = new KianaDaemonClient({ endpoint });
  const trusted = await client.trustSpace("sp_demo");
  assert.equal(trusted.trusted, true);
  const active = await client.getActiveModel();
  assert.equal(active.provider, "ollama");
  assert.equal(active.model_id, "qwen3:8b");
  await assert.rejects(
    client.setActiveModel({ provider: "openai", model_id: "gpt-4o", thinking_level: "high" }),
    (error: unknown) => {
      assert.ok(error instanceof Error);
      assert.equal(error.message, "Missing API key for provider 'openai'");
      assert.equal((error as { code?: string }).code, "E_MODEL_AUTH");
      return true;
    },
  );
  assert.deepEqual(seen, [
    { method: "POST", path: "/api/v1/spaces/sp_demo/trust", body: { trusted: true } },
    { method: "GET", path: "/api/v1/models/active", body: undefined },
    { method: "PUT", path: "/api/v1/models/active", body: { provider: "openai", model_id: "gpt-4o", thinking_level: "high" } },
  ]);
});
