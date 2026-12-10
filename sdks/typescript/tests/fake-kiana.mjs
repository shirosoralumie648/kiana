#!/usr/bin/env node
import { spawn } from "node:child_process";
import readline from "node:readline";

const args = process.argv.slice(2);
const mode = args[args.length - 1];

function send(obj) {
  process.stdout.write(`${JSON.stringify(obj)}\n`);
}

function okResult(text, extra = {}) {
  return {
    type: "result",
    subtype: "success",
    is_error: false,
    result: text,
    session_id: "ts-fixture-session",
    num_turns: 1,
    total_cost_usd: 0.001,
    usage: {
      input: 10,
      output: 20,
      cacheRead: 0,
      cacheWrite: 0,
      totalTokens: 30,
      cost: 0.001,
    },
    stop_reason: "stop",
    permission_denials: [],
    structured_output: null,
    duration_ms: 15,
    ...extra,
  };
}

if (mode === "startup_auth_crash") {
  process.stderr.write("Error: No models available. Use /login to log into a provider.\n");
  process.exit(3);
}

if (mode === "startup_exit_crash") {
  process.stderr.write("fatal startup failure\n");
  process.exit(42);
}

if (mode === "startup_permission_crash") {
  process.stderr.write("sandbox policy blocked startup\n");
  process.exit(4);
}

if (mode === "startup_budget_crash") {
  process.stderr.write("budget limit exceeded\n");
  process.exit(5);
}

if (mode === "inherited_pipes_stubborn") {
  process.on("SIGTERM", () => {});
}

const pmIdx = args.indexOf("--permission-mode");
const permissionMode = pmIdx >= 0 ? args[pmIdx + 1] : null;
const schemaIdx = args.indexOf("--json-schema");
const cliSchema = schemaIdx >= 0 ? args[schemaIdx + 1] : null;

if (mode !== "startup_timeout") {
  send({ type: "session", id: "ts-fixture-session", pid: process.pid, permission_mode: permissionMode });
}

const rl = readline.createInterface({ input: process.stdin, crlfDelay: Infinity });
const lines = [];
const waiters = [];

rl.on("line", (line) => {
  if (waiters.length > 0) {
    waiters.shift()(line);
  } else {
    lines.push(line);
  }
});

function nextLine() {
  if (lines.length > 0) {
    return Promise.resolve(lines.shift());
  }
  return new Promise((resolve) => waiters.push(resolve));
}

async function handleCommonControl(msg) {
  if (msg.type !== "control_request") {
    return false;
  }
  const reqId = msg.request_id ?? msg.requestId;
  const subtype = msg.request?.subtype;
  if (subtype === "initialize") {
    if (mode === "startup_timeout") {
      return true;
    }
    const min = msg.request?.protocol_version?.min ?? "1.0";
    const max = msg.request?.protocol_version?.max ?? "1.0";
    if (min !== "1.0" || max !== "1.0") {
      send({
        type: "control_response",
        response: {
          subtype: "error",
          request_id: reqId,
          error: `Unsupported protocol version [${min}, ${max}]`,
          error_info: {
            code: "unsupported_version",
            message: `Unsupported protocol version [${min}, ${max}]`,
            retryable: false,
          },
        },
      });
    } else {
      send({
        type: "control_response",
        response: {
          subtype: "success",
          request_id: reqId,
          response: {
            protocol_version: "1.0",
            supported_versions: { min: "1.0", max: "1.0" },
            capabilities: { multimodal_input: true, structured_output: true, work_events: true },
            max_line_bytes: msg.request?.max_line_bytes ?? 1048576,
            event_profile: msg.request?.event_profile,
          },
        },
      });
    }
    return true;
  }
  if (subtype === "interrupt") {
    send({ type: "control_response", response: { subtype: "success", request_id: reqId } });
    return true;
  }
  if (subtype === "end_session") {
    if (mode === "inherited_pipes" || mode === "inherited_pipes_stubborn") {
      const descendant = spawn(process.execPath, ["-e", "setTimeout(() => {}, 5000)"], {
        stdio: ["ignore", "inherit", "inherit"],
      });
      descendant.unref();
      process.stderr.write(`descendant pid ${descendant.pid}\n`);
    }
    send({ type: "control_response", response: { subtype: "success", request_id: reqId } });
    if (mode === "inherited_pipes_stubborn") {
      return true;
    }
    process.exit(lastFailed ? 1 : 0);
  }
  return false;
}

let lastFailed = false;
let turnCount = 0;
let delayedInterruptAck;

while (true) {
  const raw = await nextLine();
  const msg = JSON.parse(raw);
  if (await handleCommonControl(msg)) {
    continue;
  }
  if (msg.type !== "user") {
    continue;
  }
  turnCount += 1;
  if (delayedInterruptAck) {
    await handleCommonControl(delayedInterruptAck);
    delayedInterruptAck = undefined;
  }

  if (mode === "jsonl_unicode") {
    const result = JSON.stringify(okResult("left\u2028middle\u2029right"));
    const data = Buffer.from(`${result.replace(",", ",\r")}\r\n`);
    const split = data.indexOf(Buffer.from("\u2028")) + 1;
    process.stdout.write(data.subarray(0, split));
    await new Promise((resolve) => setTimeout(resolve, 20));
    process.stdout.write(data.subarray(split));
  } else if (mode === "jsonl_oversized") {
    // Overflow the negotiated byte limit before writing a line delimiter.
    process.stdout.write('{"type":"text_delta","delta":"' + "é".repeat(600));
  } else if (mode === "delta_stream") {
    process.stderr.write("warning: project not trusted\n");
    send({ type: "text_delta", delta: "Hello, " });
    send({
      type: "message_update",
      assistantMessageEvent: { type: "thinking_delta", contentIndex: 0, delta: "reasoning..." },
    });
    send({
      type: "message_update",
      assistantMessageEvent: { type: "text_delta", contentIndex: 1, delta: "TypeScript!" },
    });
    send(okResult("", { query_id: msg.query_id ?? null }));
  } else if (mode === "structured") {
    const schemaPresent = Boolean(cliSchema || msg.json_schema);
    send(
      okResult("structured ok", {
        structured_output: { ok: schemaPresent, count: 2 },
      }),
    );
  } else if (mode === "permission_and_tool") {
    send({
      type: "control_request",
      request_id: "perm-1",
      request: {
        subtype: "can_use_tool",
        tool_name: "Write",
        input: { path: "app.ts" },
        tool_use_id: "tu-perm-1",
      },
    });
    const permResp = JSON.parse(await nextLine());
    send({
      type: "control_request",
      request_id: "tool-1",
      request: {
        subtype: "call_host_tool",
        tool_name: "get_version",
        input: { env: "prod" },
        tool_use_id: "tu-tool-1",
      },
    });
    const toolResp = JSON.parse(await nextLine());
    send(
      okResult("callbacks ok", {
        structured_output: {
          permissionBehavior: permResp.response?.response?.behavior ?? null,
          permissionToolUseID: permResp.response?.response?.toolUseID ?? null,
          toolContent: toolResp.response?.response?.content ?? null,
        },
      }),
    );
  } else if (mode === "permission_cancel") {
    send({
      type: "control_request",
      request_id: "cancel-perm",
      request: {
        subtype: "can_use_tool",
        tool_name: "Bash",
        input: { command: "rm -rf /tmp/x" },
        tool_use_id: "tu-cancel",
      },
    });
    const interruptMsg = JSON.parse(await nextLine());
    send({ type: "control_cancel_request", request_id: "cancel-perm" });
    send({
      type: "control_response",
      response: { subtype: "success", request_id: interruptMsg.request_id },
    });
    send(okResult("cancelled cleanly"));
  } else if (mode === "turn_summary") {
    send({ type: "thinking_delta", delta: "plan " });
    send({
      type: "permission_requested",
      toolName: "Bash",
      action: "execute",
      summary: "npm test",
      target: "npm test",
      reason: "policy",
      approvalId: "a1",
    });
    send({
      type: "permission_decided",
      toolName: "Bash",
      decision: "allow-once",
      target: "npm test",
      approvalId: "a1",
    });
    send({
      type: "tool_execution_start",
      toolCallId: "tc-1",
      toolName: "Bash",
      args: { command: "npm test" },
    });
    send({
      type: "bash_execution_update",
      id: "tc-1",
      delta: "PASS\n",
    });
    send({
      type: "tool_execution_end",
      toolCallId: "tc-1",
      toolName: "Bash",
      result: { exitCode: 0 },
      isError: false,
      durationMs: 25,
    });
    send({ type: "text_delta", delta: "Done." });
    send(okResult(""));
  } else if (mode === "multimodal_echo") {
    send(
      okResult("echo", {
        structured_output: {
          permissionMode,
          blocks: msg.message.content,
        },
      }),
    );
  } else if (mode === "error_budget") {
    lastFailed = true;
    send({
      ...okResult("budget reached"),
      subtype: "error_budget",
      is_error: true,
      stop_reason: "turnCapped",
      budget: { kind: "turn", limit: 1, used: 1 },
      exit_code: 5,
    });
  } else if (mode === "error_auth") {
    lastFailed = true;
    send({
      ...okResult("invalid api key"),
      subtype: "error_during_execution",
      is_error: true,
      error_code: "authentication_failed",
      error_category: "auth_error",
      exit_code: 3,
    });
  } else if (mode === "stderr_long_line") {
    const stderr = `${"x".repeat(128 * 1024)}\r\nafter\r\ntail`;
    await new Promise((resolve) => process.stderr.write(stderr, resolve));
    send(okResult("logged"));
  } else if ((mode === "delayed_interrupt" || mode === "stalled_interrupt") && turnCount === 1) {
    send({ type: "text_delta", delta: "started" });
    const interrupt = JSON.parse(await nextLine());
    if (interrupt.request?.subtype !== "interrupt") {
      throw new Error("Expected an interrupt before the next user frame");
    }
    if (mode === "delayed_interrupt") {
      await new Promise((resolve) => setTimeout(resolve, 70));
      send({ type: "text_delta", delta: "stale delta" });
      send(okResult("abandoned result"));
      delayedInterruptAck = interrupt;
    } else {
      await handleCommonControl(interrupt);
    }
  } else if (mode === "delayed_interrupt" || mode === "stalled_interrupt" || mode === "count_turns") {
    send(okResult(`Turn ${turnCount}`, { query_id: msg.query_id ?? null }));
  } else if (mode === "slow_turn") {
    const intr = JSON.parse(await nextLine());
    if (intr.type === "control_request" && intr.request?.subtype === "interrupt") {
      send({ type: "control_response", response: { subtype: "success", request_id: intr.request_id } });
      send({
        ...okResult("aborted"),
        subtype: "error_during_execution",
        is_error: true,
        stop_reason: "aborted",
        exit_code: 130,
      });
    }
  } else {
    send(okResult(`echo:${JSON.stringify(msg.message.content)}`));
  }
}
