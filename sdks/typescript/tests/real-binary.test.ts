import assert from "node:assert/strict";
import { mkdtemp, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import path from "node:path";
import test from "node:test";

import { KianaClient } from "../dist/index.js";
import type { KianaOptions } from "../dist/index.js";

test("real kiana initializes, reports its session, and handles lifecycle controls", {
  skip: !process.env.KIANA_BIN && "set KIANA_BIN to the compiled Kiana executable",
  timeout: 30_000,
}, async () => {
  const cwd = await mkdtemp(path.join(tmpdir(), "kiana-sdk-ts-"));
  try {
    const tool = { name: "sdk_status", description: "Read host status", inputSchema: { type: "object" } };
    const options: KianaOptions = {
      executable: path.resolve(process.env.KIANA_BIN!),
      cwd,
      env: { HOME: cwd, KIANA_CODING_AGENT_DIR: path.join(cwd, "agent") },
      offline: true,
      noExtensions: true,
      noMcp: true,
      sessionDir: path.join(cwd, "sessions"),
      initialize: {
        max_line_bytes: 65536,
        host_tools: [tool],
      },
      toolHandlers: { sdk_status: () => ({ content: "ready" }) },
      startupTimeoutMs: 15_000,
    };
    const session = await KianaClient.connect(options);
    try {
      assert.equal(session.initializeResponse?.protocol_version, "1.0");
      assert.equal(session.initializeResponse?.max_line_bytes, 65536);
      assert.equal(session.initializeResponse?.capabilities.multimodal_input, true);
      assert.ok(session.sessionId);
      await session.interrupt();
    } finally {
      await session.close();
    }
    await assert.rejects(
      KianaClient.connect({ ...options, initialize: { host_tools: [tool, tool] } })
        .then((duplicate) => duplicate.close()),
      /sdk_status.*already registered/,
    );
  } finally {
    await rm(cwd, { recursive: true, force: true });
  }
});
