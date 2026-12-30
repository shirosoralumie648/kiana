import assert from "node:assert/strict";
import { getEventListeners } from "node:events";
import path from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";

import {
  allowPermission,
  assertResultOk,
  buildCliArgs,
  CiExitCode,
  denyPermission,
  KianaAuthError,
  KianaBinaryNotFoundError,
  KianaBudgetError,
  KianaCancelledError,
  KianaClient,
  KianaConfigError,
  KianaPermissionError,
  KianaProcessExitError,
  KianaProtocolError,
  KianaTimeoutError,
  KianaUnsupportedProtocolError,
  validateOptions,
} from "../dist/index.js";
import type { KianaOptions } from "../dist/index.js";

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const FAKE_SCRIPT = path.join(__dirname, "fake-kiana.mjs");

function fakeKianaOptions(mode: string, extra: KianaOptions = {}): KianaOptions {
  return {
    executable: FAKE_SCRIPT,
    extraArgs: [mode],
    ...extra,
  };
}

test("default options enforce safe read-only baseline and validate conflicts", () => {
  const { args } = buildCliArgs({});
  assert.deepEqual(args, [
    "--print",
    "--input-format",
    "stream-json",
    "--output-format",
    "stream-json",
    "--permission-mode",
    "read-only",
  ]);

  const withCaps = buildCliArgs({
    capabilities: { writeWorkspace: true, execute: true, network: false },
  });
  assert.ok(withCaps.args.includes("--permission-mode"));
  assert.ok(withCaps.args.includes("workspace"));
  assert.ok(withCaps.args.includes("--sandbox"));
  assert.ok(withCaps.args.includes("workspace-write"));
  assert.ok(withCaps.args.includes("--deny=tool:web_fetch"));
  assert.ok(withCaps.args.includes("--deny=tool:web_search"));
  assert.ok(!withCaps.args.includes("bypass"));

  assert.throws(() => validateOptions({ noTools: true, tools: ["read"] }), KianaConfigError);
  assert.throws(() => validateOptions({ autoApproveAsk: true }), KianaConfigError);
  assert.throws(() => validateOptions({ sandbox: "danger-full-access" }), KianaConfigError);
  assert.throws(
    () =>
      validateOptions({
        permissionMode: "bypass",
        onPermission: () => allowPermission(),
      }),
    KianaConfigError,
  );
  assert.throws(() => validateOptions({ maxCostUsd: -1 }), KianaConfigError);
  assert.throws(
    () => validateOptions({ session: { type: "continue" }, sessionId: "abc" }),
    KianaConfigError,
  );
});

test("connect exposes binary-not-found and startup crashes immediately with CiExitCode", async () => {
  await assert.rejects(
    () => KianaClient.connect({ executable: "/nonexistent/kiana-binary-xyz" }),
    (err: unknown) => {
      assert.ok(err instanceof KianaBinaryNotFoundError);
      assert.equal(err.ciExitCode, CiExitCode.UsageOrConfigError);
      assert.match(err.message, /KIANA_BIN/);
      return true;
    },
  );

  await assert.rejects(
    () => KianaClient.connect(fakeKianaOptions("startup_auth_crash")),
    (err: unknown) => {
      assert.ok(err instanceof KianaAuthError);
      assert.equal(err.ciExitCode, CiExitCode.AuthError);
      assert.match(err.message, /ANTHROPIC_API_KEY/);
      return true;
    },
  );

  await assert.rejects(
    () => KianaClient.connect(fakeKianaOptions("startup_permission_crash")),
    (err: unknown) => {
      assert.ok(err instanceof KianaPermissionError);
      assert.equal(err.ciExitCode, CiExitCode.PermissionDenied);
      return true;
    },
  );

  await assert.rejects(
    () => KianaClient.connect(fakeKianaOptions("startup_budget_crash")),
    (err: unknown) => {
      assert.ok(err instanceof KianaBudgetError);
      assert.equal(err.ciExitCode, CiExitCode.BudgetOrTimeoutExceeded);
      return true;
    },
  );

  await assert.rejects(
    () => KianaClient.connect(fakeKianaOptions("startup_exit_crash")),
    (err: unknown) => {
      assert.ok(err instanceof KianaProcessExitError);
      assert.equal(err.exitCode, 42);
      assert.match(err.stderr ?? "", /fatal startup failure/);
      return true;
    },
  );
});

test("streaming textDeltas merges both wire formats and captures sessionId & stderr", async () => {
  const stderrLines: string[] = [];
  const session = await KianaClient.connect(
    fakeKianaOptions("delta_stream", {
      onStderrLine: (line) => stderrLines.push(line),
    }),
  );

  // sessionId is populated right after connect().
  assert.equal(session.sessionId, "ts-fixture-session");

  const query = await session.query("hello", { queryId: "q-ts-1" });
  const chunks: string[] = [];
  for await (const delta of query.textDeltas()) {
    chunks.push(delta);
  }
  const res = await query.result();
  assert.equal(chunks.join(""), "Hello, TypeScript!");
  assert.equal(res.query_id, "q-ts-1");

  const diag = await session.close();
  assert.match(diag.stderr, /project not trusted/);
  assert.ok(stderrLines.some((line) => line.includes("project not trusted")));
});

test("overlapping query readers fail before consuming each other's events", async (t) => {
  for (const collectFirst of [true, false]) {
    const session = await KianaClient.connect(fakeKianaOptions("delta_stream"));
    t.after(() => session[Symbol.asyncDispose]());
    const query = await session.query("hello");
    const chunks: string[] = [];
    if (collectFirst) {
      const collected = query.collectTurn((event) => {
        if (event.type === "text_delta") chunks.push(String(event.delta));
        if (event.type === "message_update") {
          const update = event.assistantMessageEvent as { type?: string; delta?: string };
          if (update.type === "text_delta") chunks.push(update.delta ?? "");
        }
      });
      await assert.rejects(query.result(), /active event reader/);
      const summary = await collected;
      assert.equal(chunks.join(""), "Hello, TypeScript!");
      assert.equal(summary.text, "Hello, TypeScript!");
      assert.equal((await query.result()).subtype, "success");
    } else {
      const result = query.result();
      await assert.rejects(query.collectTurn(), /active event reader/);
      assert.equal((await result).subtype, "success");
      assert.equal((await query.result()).subtype, "success");
    }
    await session.close();
  }
});

test("a retained iterator releases its reader when explicitly closed", async (t) => {
  const session = await KianaClient.connect(fakeKianaOptions("delta_stream"));
  t.after(() => session[Symbol.asyncDispose]());
  const query = await session.query("hello");
  const iterator = query[Symbol.asyncIterator]();
  const startup = await iterator.next();
  assert.equal(startup.value?.type, "session");
  assert.equal(startup.value?.id, "ts-fixture-session");
  const delta = await iterator.next();
  assert.equal(delta.value?.type, "text_delta");
  assert.equal(delta.value?.delta, "Hello, ");
  await assert.rejects(query.result(), /active event reader/);
  await iterator.return?.();
  assert.equal((await query.result()).subtype, "success");
});

test("cancelling an active iterator releases it and drains before the next turn", async (t) => {
  const session = await KianaClient.connect(fakeKianaOptions("delayed_interrupt"));
  t.after(() => session[Symbol.asyncDispose]());
  const controller = new AbortController();
  const first = await session.query("first", { signal: controller.signal });
  const iterator = first[Symbol.asyncIterator]();
  const startup = await iterator.next();
  assert.equal(startup.value?.type, "session");
  assert.equal(startup.value?.id, "ts-fixture-session");
  const delta = await iterator.next();
  assert.equal(delta.value?.type, "text_delta");
  assert.equal(delta.value?.delta, "started");
  const pending = iterator.next();
  controller.abort();
  await assert.rejects(pending, KianaCancelledError);
  const second = await session.query("second", { queryId: "next" });
  const result = await second.result();
  assert.equal(result.result, "Turn 2");
  assert.equal(result.query_id, "next");
});

test("one-shot prompt and promptStructured work cleanly with multimodal blocks", async () => {
  const answer = await KianaClient.prompt(fakeKianaOptions("delta_stream"), "hi");
  assert.equal(answer.text, "Hello, TypeScript!");
  assert.match(answer.diagnostics.stderr, /project not trusted/);

  interface StructuredReply {
    ok: boolean;
    count: number;
  }
  const structured = await KianaClient.promptStructured<StructuredReply>(
    fakeKianaOptions("structured"),
    "return json",
    { type: "object", properties: { ok: { type: "boolean" }, count: { type: "number" } } },
  );
  assert.deepEqual(structured.data, { ok: true, count: 2 });

  const echo = await KianaClient.promptStructured<{
    permissionMode: string;
    blocks: Array<{ type: string; text?: string; media_type?: string; data?: string }>;
  }>(fakeKianaOptions("multimodal_echo"), [
    { type: "text", text: "inspect screenshot" },
    { type: "image", media_type: "image/png", data: "iVBORw0K" },
  ]);
  assert.equal(echo.data.permissionMode, "read-only");
  assert.equal(echo.data.blocks.length, 2);
  assert.equal(echo.data.blocks[1].media_type, "image/png");
});

test("bidirectional permission callback, cancel signal, and custom host tool work end-to-end", async () => {
  const session = await KianaClient.connect(
    fakeKianaOptions("permission_and_tool", {
      onPermission: async (req) => {
        assert.equal(req.tool_name, "Write");
        return denyPermission("read-only policy");
      },
      initialize: {
        host_tools: [{ name: "get_version", description: "Read version", inputSchema: { type: "object" } }],
      },
      toolHandlers: {
        get_version: async (req) => ({
          content: { env: (req.input as { env: string }).env, version: "2.0.0" },
        }),
      },
    }),
  );

  const res = await session.promptStructured<{
    permissionBehavior: string;
    permissionToolUseID: string;
    toolContent: { env: string; version: string };
  }>("trigger callbacks");
  assert.equal(res.data.permissionBehavior, "deny");
  assert.equal(res.data.permissionToolUseID, "tu-perm-1");
  assert.deepEqual(res.data.toolContent, { env: "prod", version: "2.0.0" });
  await session.close();

  let startedResolve!: () => void;
  const started = new Promise<void>((r) => {
    startedResolve = r;
  });
  let aborted = false;
  const cancelSession = await KianaClient.connect(
    fakeKianaOptions("permission_cancel", {
      onPermission: async (_req, signal) => {
        startedResolve();
        await new Promise<void>((resolve) => {
          signal.addEventListener(
            "abort",
            () => {
              aborted = true;
              resolve();
            },
            { once: true },
          );
        });
        return allowPermission();
      },
    }),
  );
  const q = await cancelSession.query("cancel me");
  await started;
  await cancelSession.interrupt();
  const cancelledResult = await q.result();
  assert.equal(cancelledResult.result, "cancelled cleanly");
  assert.equal(aborted, true);
  await cancelSession.close();
});

test("host tool handlers must be declared during initialization", () => {
  const toolHandlers = { get_version: () => ({ content: "2.0.0" }) };
  for (const initialize of [undefined, { host_tools: [] }]) {
    assert.throws(
      () => validateOptions({ toolHandlers, initialize }),
      /get_version.*initialize\.host_tools/,
    );
  }
});

test("a pre-aborted query never writes a user frame", async (t) => {
  const session = await KianaClient.connect(fakeKianaOptions("count_turns"));
  t.after(() => session[Symbol.asyncDispose]());
  await assert.rejects(
    session.query("skip", { signal: AbortSignal.abort() }),
    KianaCancelledError,
  );
  const controller = new AbortController();
  await assert.rejects(session.query([{
    type: "text",
    get text() {
      controller.abort();
      return "skip";
    },
  }], { signal: controller.signal }), KianaCancelledError);
  assert.equal((await session.prompt("send")).text, "Turn 1");
});

test("serialization cannot overwrite a query it starts synchronously", async (t) => {
  const session = await KianaClient.connect(fakeKianaOptions("count_turns"));
  t.after(() => session[Symbol.asyncDispose]());
  let nested: ReturnType<typeof session.query> | undefined;
  const outer = session.query([{
    type: "text",
    get text() {
      nested = session.query("nested");
      return "outer";
    },
  }]);
  await assert.rejects(outer, /query is already in progress/);
  assert.ok(nested);
  assert.equal((await (await nested).result()).result, "Turn 1");
  assert.equal((await session.prompt("next")).text, "Turn 2");
});

test("a queued query aborts without interrupting the preceding turn's drain", async (t) => {
  const session = await KianaClient.connect(fakeKianaOptions("delayed_interrupt"));
  t.after(() => session[Symbol.asyncDispose]());
  const firstController = new AbortController();
  const first = await session.query("first", { signal: firstController.signal });
  firstController.abort();
  await assert.rejects(first.result(), KianaCancelledError);

  const queuedController = new AbortController();
  const queued = assert.rejects(session.query("skip", { signal: queuedController.signal }), KianaCancelledError);
  queuedController.abort();
  const settledBeforeIo = await Promise.race([
    queued.then(() => true),
    new Promise<boolean>((resolve) => setImmediate(resolve, false)),
  ]);
  assert.equal(settledBeforeIo, true);
  assert.equal(getEventListeners(queuedController.signal, "abort").length, 0);
  assert.equal((await session.prompt("send")).text, "Turn 2");
});

for (const method of ["cancel", "timeout"]) {
  test(`an abandoned query drains its late result after ${method}`, async (t) => {
    const session = await KianaClient.connect(fakeKianaOptions("delayed_interrupt"));
    t.after(() => session[Symbol.asyncDispose]());
    const controller = new AbortController();
    const first = await session.query("first", { signal: controller.signal });
    if (method === "cancel") {
      controller.abort();
      await assert.rejects(first.result(), KianaCancelledError);
    } else {
      await assert.rejects(first.result(10), KianaTimeoutError);
      assert.equal(getEventListeners(controller.signal, "abort").length, 0);
    }
    const second = await session.query("second", { queryId: "next" });
    const types: string[] = [];
    for await (const event of second) {
      types.push(event.type);
    }
    assert.deepEqual(types, ["result"]);
    const result = await second.result();
    assert.equal(result.result, "Turn 2");
    assert.equal(result.query_id, "next");
  });
}

test("a stalled abandoned query closes the subprocess before another turn can run", async (t) => {
  const session = await KianaClient.connect(
    fakeKianaOptions("stalled_interrupt", { gracefulShutdownTimeoutMs: 100 }),
  );
  t.after(() => session[Symbol.asyncDispose]());
  const first = await session.query("wait");
  await assert.rejects(first.result(10), KianaTimeoutError);
  await assert.rejects(session.query("must not run"), /did not finish the interrupted query/);
  await assert.rejects(session.close(), KianaTimeoutError);
});

test("initialize timeout cleans up when no startup header was received", async () => {
  await assert.rejects(
    KianaClient.connect(fakeKianaOptions("startup_timeout", { initialize: {}, startupTimeoutMs: 100 })),
    KianaTimeoutError,
  );
});

test("JSONL retains Unicode line separators and handles split UTF-8 and CRLF", async (t) => {
  const session = await KianaClient.connect(fakeKianaOptions("jsonl_unicode"));
  t.after(() => session[Symbol.asyncDispose]());
  const query = await session.query("split output");
  assert.equal((await query.result(1_000)).result, "left\u2028middle\u2029right");
});

test("JSONL rejects an unterminated line over the negotiated byte limit", async (t) => {
  const session = await KianaClient.connect(
    fakeKianaOptions("jsonl_oversized", { initialize: { max_line_bytes: 1024 } }),
  );
  t.after(() => session[Symbol.asyncDispose]());
  const query = await session.query("oversized output");
  await assert.rejects(query.result(1_000), {
    name: KianaProtocolError.name,
    message: /1024-byte limit/,
  });
  await assert.rejects(session.close(), KianaProtocolError);
});

for (const stubborn of [false, true]) {
  const mode = stubborn ? "inherited_pipes_stubborn" : "inherited_pipes";
  test(`close settles with ${mode}`, { timeout: 2_000 }, async (t) => {
    let descendantPid: number | undefined;
    const session = await KianaClient.connect(fakeKianaOptions(mode, {
      gracefulShutdownTimeoutMs: 400,
      terminationTimeoutMs: 100,
      onStderrLine: (line) => {
        const pid = /^descendant pid (\d+)$/.exec(line)?.[1];
        if (pid) descendantPid = Number(pid);
      },
    }));
    t.after(() => {
      if (descendantPid) process.kill(descendantPid);
    });
    if (stubborn) {
      await assert.rejects(session.close(), KianaProcessExitError);
    } else {
      await session.close();
    }
    assert.ok(descendantPid);
    assert.doesNotThrow(() => process.kill(descendantPid!, 0));
  });
}

test("oversized lines are bounded and following stderr lines still arrive", async () => {
  const lines: string[] = [];
  const answer = await KianaClient.prompt(
    fakeKianaOptions("stderr_long_line", { onStderrLine: (line) => lines.push(line) }),
    "log",
  );
  assert.deepEqual(lines, ["x".repeat(64 * 1024), "after", "tail"]);
  assert.match(answer.diagnostics.stderr, /^\[stderr truncated\]/);
});

test("collectTurn aggregates tool calls, permission events, bash output, and thinking", async () => {
  const session = await KianaClient.connect(fakeKianaOptions("turn_summary"));
  const turn = await session.runTurn("run suite");
  assert.equal(turn.text, "Done.");
  assert.equal(turn.thinking, "plan ");
  assert.equal(turn.bashOutput, "PASS\n");
  assert.equal(turn.toolCalls.length, 1);
  assert.equal(turn.toolCalls[0].toolName, "Bash");
  assert.equal(turn.toolCalls[0].completed, true);
  assert.equal(turn.toolCalls[0].durationMs, 25);
  assert.equal(turn.permissionEvents.length, 2);
  assert.equal(turn.permissionEvents[0].kind, "requested");
  assert.equal(turn.permissionEvents[1].decision, "allow-once");
  await session.close();
});

test("initialize handshake, structured result error classification, and timeout/cancel", async () => {
  const session = await KianaClient.connect(
    fakeKianaOptions("delta_stream", {
      initialize: {
        protocol_version: { min: "1.0", max: "1.0" },
        client_info: { name: "ts-test", version: "0.1.0" },
        event_profile: "compact",
      },
    }),
  );
  assert.equal(session.initializeResponse?.protocol_version, "1.0");
  assert.equal(session.initializeResponse?.event_profile, "compact");
  await session.close();

  await assert.rejects(
    () =>
      KianaClient.connect(
        fakeKianaOptions("delta_stream", {
          initialize: { protocol_version: { min: "9.0", max: "9.1" } },
        }),
      ),
    (err: unknown) => {
      assert.ok(err instanceof KianaUnsupportedProtocolError);
      assert.equal(err.ciExitCode, CiExitCode.UsageOrConfigError);
      return true;
    },
  );

  const budgetPrompt = await KianaClient.prompt(fakeKianaOptions("error_budget"), "go");
  assert.throws(
    () => assertResultOk(budgetPrompt.result),
    (err: unknown) => {
      assert.ok(err instanceof KianaBudgetError);
      assert.equal(err.ciExitCode, CiExitCode.BudgetOrTimeoutExceeded);
      return true;
    },
  );

  await assert.rejects(
    () => KianaClient.promptStructured(fakeKianaOptions("error_auth"), "go"),
    (err: unknown) => {
      assert.ok(err instanceof KianaAuthError);
      assert.equal(err.ciExitCode, CiExitCode.AuthError);
      return true;
    },
  );

  const slowSession = await KianaClient.connect(fakeKianaOptions("slow_turn"));
  const slowQuery = await slowSession.query("wait");
  await assert.rejects(() => slowQuery.result(30), KianaTimeoutError);
  await slowSession.close();

  const abortController = new AbortController();
  const abortSession = await KianaClient.connect(fakeKianaOptions("slow_turn"));
  const abortQuery = await abortSession.query("wait", { signal: abortController.signal });
  setTimeout(() => abortController.abort(), 20);
  await assert.rejects(() => abortQuery.result(), KianaCancelledError);
  await abortSession.close();
});

test("rejects unsupported CLI presets and incomplete session modes before launch", () => {
  for (const capabilities of [{ readWorkspace: false }, { execute: true }]) {
    assert.throws(() => validateOptions({ capabilities }), KianaConfigError);
    assert.throws(() => buildCliArgs({ capabilities }), KianaConfigError);
  }
  for (const session of [{ type: "resume" }, { type: "fork", session: "  " }, { type: "frok" }, { type: "continue", session: "a" }]) {
    const options = { session } as KianaOptions;
    assert.throws(() => validateOptions(options), KianaConfigError);
    assert.throws(() => buildCliArgs(options), KianaConfigError);
  }
});
