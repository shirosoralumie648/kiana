/** Builds authenticated requests to local daemon workspace routes. */

import { DaemonError, wireError } from "../../api/kianaWire.ts";
import type { DaemonEndpoint } from "../../api/kianaWire.ts";

type RequestOptions = {
  method?: "GET" | "POST";
  body?: unknown;
  signal?: AbortSignal;
};

/** Typed JSON request function for a daemon workspace route. */
export type IdeTransport = <T>(route: string, options?: RequestOptions) => Promise<T>;

const spacesPath = "/api/v1/spaces/";

/** Builds a space-scoped route with encoded query parameters. */
export function ideSpaceRoute(
  spaceId: string,
  endpoint: string,
  query: Record<string, string | number | boolean | undefined> = {},
): string {
  const params = new URLSearchParams();
  for (const [key, value] of Object.entries(query)) {
    if (value !== undefined) params.set(key, String(value));
  }
  const suffix = params.size ? `?${params}` : "";
  return `${spacesPath}${encodeURIComponent(spaceId)}/${endpoint}${suffix}`;
}

async function discoverEndpoint(): Promise<DaemonEndpoint | undefined> {
  const runtime = (globalThis as {
    __TAURI_INTERNALS__?: { invoke(command: string, args: object): Promise<DaemonEndpoint> };
  }).__TAURI_INTERNALS__;
  if (typeof runtime?.invoke === "function") return runtime.invoke("get_daemon_endpoint", {});
  const base_url = import.meta.env?.VITE_KIANA_DAEMON_URL;
  const token = import.meta.env?.VITE_KIANA_HOST_TOKEN;
  if (base_url && token) return { base_url, token };
}

function localOrigin(endpoint: DaemonEndpoint): string {
  let url: URL;
  try {
    url = new URL(endpoint.base_url);
  } catch {
    throw new DaemonError("E_INVALID_DAEMON_ENDPOINT", 0);
  }
  if (!["http:", "https:"].includes(url.protocol) || url.username || url.password || url.search || url.hash
    || url.pathname !== "/" || !/^(localhost|127(?:\.\d{1,3}){3}|\[::1\])$/i.test(url.hostname)
    || typeof endpoint.token !== "string" || !/^[!-~]+$/.test(endpoint.token)) {
    throw new DaemonError("E_INVALID_DAEMON_ENDPOINT", 0);
  }
  return url.origin;
}

/** Creates a transport with local endpoint validation and request timeouts. */
export function createIdeTransport(resolve = discoverEndpoint): IdeTransport {
  return async <T>(route: string, { method = "GET", body, signal }: RequestOptions = {}): Promise<T> => {
    const endpoint = await resolve();
    if (!endpoint) throw new DaemonError("E_DAEMON_UNCONFIGURED", 0);
    const origin = localOrigin(endpoint);
    const url = new URL(route, origin);
    if (!route.startsWith(spacesPath) || url.origin !== origin || !url.pathname.startsWith(spacesPath) || url.hash) {
      throw new DaemonError("E_INVALID_IDE_ROUTE", 0);
    }
    const headers = new Headers({ Authorization: `Bearer ${endpoint.token}` });
    if (body !== undefined) headers.set("Content-Type", "application/json");
    const timeout = AbortSignal.timeout(10_000);
    const response = await fetch(url.href, {
      method, headers, body: body === undefined ? undefined : JSON.stringify(body),
      cache: "no-store", credentials: "omit", redirect: "error",
      signal: signal ? AbortSignal.any([signal, timeout]) : timeout,
    });
    let result: unknown;
    if (response.headers.get("Content-Type")?.includes("application/json")) {
      try {
        result = await response.json();
      } catch {
        throw new DaemonError("E_INVALID_DAEMON_REPLY", response.status);
      }
    }
    if (!response.ok) throw wireError(result, response.status);
    if (result === undefined) throw new DaemonError("E_INVALID_DAEMON_REPLY", response.status);
    return result as T;
  };
}

/** Default transport using desktop or browser-preview endpoint discovery. */
export const requestIde = createIdeTransport();
