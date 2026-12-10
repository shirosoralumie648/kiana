/** Frontend boundary for native desktop host commands. */

import { DaemonError, record } from "./kianaWire.ts";
import { readSyncStatus } from "./syncStatus.ts";

type NativeCommand = "get_daemon_endpoint" | "pick_folder" | "host_status" | "host_restart"
  | "logs_tail" | "get_sync_status" | "verify_update_package" | "save_diagnostics_bundle";

interface NativeRuntime {
  invoke(command: NativeCommand, args: Readonly<Record<string, unknown>>): Promise<unknown>;
}

function nativeRuntime(): NativeRuntime | undefined {
  const runtime = (globalThis as { __TAURI_INTERNALS__?: NativeRuntime }).__TAURI_INTERNALS__;
  return typeof runtime?.invoke === "function" ? runtime : undefined;
}

/** Reports whether the Tauri command bridge is available. */
export function isNativeDesktop(): boolean {
  return Boolean(nativeRuntime());
}

/** Invokes an allowed native command with its argument payload. */
export function invokeNative(command: NativeCommand, args: Readonly<Record<string, unknown>> = {}): Promise<unknown> {
  const runtime = nativeRuntime();
  if (!runtime) return Promise.reject(new DaemonError("E_DESKTOP_NATIVE_UNAVAILABLE", 0));
  return runtime.invoke(command, args);
}

const hostStates = ["starting", "ready", "degraded", "restarting", "failed", "stopped"] as const;
type HostState = typeof hostStates[number];

/** Daemon and desktop host status exposed to the workbench. */
export interface HostStatus {
  readonly state: HostState;
  readonly attempt?: number;
  readonly failure?: string;
}

function readHostStatus(value: unknown): HostStatus {
  const fields = record(value);
  const state = hostStates.find(item => item === fields?.state);
  if (!state) throw new DaemonError("E_INVALID_HOST_STATUS", 0);
  const attempt = fields?.attempt;
  return {
    state,
    attempt: typeof attempt === "number" && Number.isSafeInteger(attempt) && attempt >= 0 ? attempt : undefined,
    failure: typeof fields?.failure === "string" ? fields.failure : undefined,
  };
}

/** Fetches host diagnostics from the native runtime. */
export async function getHostStatus() {
  return readHostStatus(await invokeNative("host_status"));
}

/** Requests a native restart of the local daemon. */
export async function restartHost() {
  return readHostStatus(await invokeNative("host_restart"));
}

/** Fetches the bounded native host log output. */
export async function getHostLogs() {
  const fields = record(await invokeNative("logs_tail", { limit: 100 }));
  if (!Array.isArray(fields?.lines) || !fields.lines.every(line => typeof line === "string")) {
    throw new DaemonError("E_INVALID_HOST_LOGS", 0);
  }
  return { lines: fields.lines as readonly string[], truncated: fields.truncated === true };
}

/** Fetches and parses the host synchronization status. */
export async function getSyncStatus() {
  return readSyncStatus(await invokeNative("get_sync_status"));
}

/** Saves the exported diagnostic archive to a native destination and returns its path. */
export async function saveDiagnosticsBundle(archive: Blob): Promise<string> {
  const bytes = Array.from(new Uint8Array(await archive.arrayBuffer()));
  const path = await invokeNative("save_diagnostics_bundle", { archive: bytes });
  if (typeof path !== "string" || !path.trim()) throw new DaemonError("E_INVALID_DIAGNOSTIC_DESTINATION", 0);
  return path;
}
