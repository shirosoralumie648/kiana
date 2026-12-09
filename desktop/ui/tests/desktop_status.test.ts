import assert from "node:assert/strict";
import { test } from "node:test";
import type { TestContext } from "node:test";
import { getHostLogs, getHostStatus, getSyncStatus, restartHost } from "../src/api/native.ts";
import type { SyncStatus } from "../src/api/syncStatus.ts";
import { verifyUpdatePackage } from "../src/api/updateVerification.ts";
import type { UpdatePackage, VerifiedUpdate } from "../src/api/updateVerification.ts";

function native(t: TestContext, invoke: (method: string, args: unknown) => Promise<unknown>) {
  const original = Object.getOwnPropertyDescriptor(globalThis, "__TAURI_INTERNALS__");
  Object.defineProperty(globalThis, "__TAURI_INTERNALS__", { value: { invoke }, configurable: true });
  t.after(() => {
    if (original) Object.defineProperty(globalThis, "__TAURI_INTERNALS__", original);
    else Reflect.deleteProperty(globalThis, "__TAURI_INTERNALS__");
  });
}

const sessionId = "20ba30a2-d595-481c-a728-f3c920da7d1e";
const projectedSync = {
  health: "degraded",
  local: {
    configSync: {
      sharingScope: "account_sync", offline: false, canPullAccount: false, canPublishAccount: false,
      account: { revision: "9007199254740993", updatedAtMs: 125, topLevelFields: 2 },
      device: { topLevelFields: 1 },
      lastMerge: {
        state: "conflict", currentRevision: 1, expectedRevision: 2, incomingRevision: 3,
        changedFieldCount: 4, rollbackAvailable: true,
      },
    },
    pairingApproval: "pending",
    temporarySessions: [{ sessionId, state: "active", remainingMs: 250, kickOut: "failed" }],
    ephemeral: true,
  },
  remote: null,
  offlineQueue: { state: "unavailable", pending: null },
  recentError: "invalid_device_settings",
} as const satisfies SyncStatus;

const candidate = {
  manifest: {
    version: "2.0.0", source: "https://updates.example.test/2.0.0", sha256: "digest", signature: "signature",
    target_triple: "x86_64-unknown-linux-gnu", component: "kiana-desktop-shell", key_id: "key-1",
  },
  artifact_hex: "0123abcd",
} as const satisfies UpdatePackage;
const verified = {
  state: "verified", version: "2.0.0", target_triple: "x86_64-unknown-linux-gnu",
  component: "kiana-desktop-shell", key_id: "key-1",
} as const satisfies VerifiedUpdate;

test("native diagnostics request host status, restart and a bounded log tail", async t => {
  const calls: unknown[] = [];
  native(t, async (method, args) => {
    calls.push([method, args]);
    if (method === "host_status") return { state: "failed", attempt: 2, secret: "private", failure: "Exited" };
    if (method === "host_restart") return { state: "ready", attempt: 1 };
    return { lines: ["host ready"], truncated: true, secret: "private" };
  });
  assert.deepEqual(await getHostStatus(), { state: "failed", attempt: 2, failure: "Exited" });
  assert.deepEqual(await restartHost(), { state: "ready", attempt: 1, failure: undefined });
  assert.deepEqual(await getHostLogs(), { lines: ["host ready"], truncated: true });
  assert.deepEqual(calls, [["host_status", {}], ["host_restart", {}], ["logs_tail", { limit: 100 }]]);
});

test("the native sync status projects only allowlisted fields", async t => {
  const local = projectedSync.local;
  const config = local.configSync;
  native(t, async (method, args) => {
    assert.equal(method, "get_sync_status");
    assert.deepEqual(args, {});
    return {
      ...projectedSync,
      local: {
        ...local,
        configSync: {
          ...config,
          account: { ...config.account, secret: "token-123", origin: "/home/private/account" },
          device: { ...config.device, credentials: "secret" },
          lastMerge: { ...config.lastMerge, fields: ["secret"] },
        },
        pairingCode: "secret",
        temporarySessions: [{ ...local.temporarySessions[0], credential: "token-123" }],
      },
      remote: { rawError: "/home/private/queue" },
      offlineQueue: { ...projectedSync.offlineQueue, payloads: ["token-123"] },
    };
  });
  assert.deepEqual(await getSyncStatus(), projectedSync);
});

test("missing sync or malformed recent errors produce safe unavailable states", async t => {
  native(t, async () => ({ health: "online", recentError: "/home/private/token-123" }));
  assert.deepEqual(await getSyncStatus(), {
    health: "unavailable", local: null, remote: null,
    offlineQueue: { state: "unavailable", pending: null }, recentError: null,
  });
});

test("signed package verification forwards the original package and accepts only a verified result", async t => {
  let result: unknown = { ...verified, manifest: candidate.manifest };
  native(t, async (method, args) => {
    assert.equal(method, "verify_update_package");
    assert.deepEqual(args, candidate);
    return result;
  });
  assert.deepEqual(await verifyUpdatePackage(candidate), verified);
  result = { state: "unverified" };
  await assert.rejects(verifyUpdatePackage(candidate), { message_key: "update_verification.failed" });
});

test("signed package verification exposes localized error codes without raw IPC diagnostics", async t => {
  let failure: unknown = { data: { update_error: "signature", path: "/home/private" }, message_args: ["private"] };
  native(t, async () => { throw failure; });
  await assert.rejects(verifyUpdatePackage(candidate), {
    state: "error", reason: "signature", message_key: "update_verification.signature", message_args: [],
  });
  failure = { code: "E_INVALID_PARAMS" };
  await assert.rejects(verifyUpdatePackage(candidate), {
    state: "error", reason: "E_INVALID_PARAMS", message_key: "update_verification.invalid_artifact", message_args: [],
  });
  failure = { data: { update_error: "/home/private" } };
  await assert.rejects(verifyUpdatePackage(candidate), {
    state: "error", reason: "update_verification_failed", message_key: "update_verification.failed", message_args: [],
  });
});
