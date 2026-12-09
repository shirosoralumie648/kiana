import { spawn } from "node:child_process";
import { randomBytes } from "node:crypto";
import { once } from "node:events";
import { mkdir, mkdtemp, realpath, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { createInterface } from "node:readline";
import { expect } from "@playwright/test";
import type { Page } from "@playwright/test";

export const relS3HostBinary = process.env.KIANA_REL_S3_HOST_BIN ?? "/data/cargo-target/debug/kiana-host";

type FixturePaths = { directory: string; workspace: string; agent: string };
type FixtureOptions = {
  seed?: (paths: FixturePaths) => Promise<void>;
  offline?: boolean;
  hostEnv?: NodeJS.ProcessEnv;
  sessionLog?: boolean;
};
type Endpoint = { base_url: string; ws_url: string; token: string };
export type RelS3RpcEnvelope<T> = {
  result?: T;
  error?: { code: string; message: string; data?: unknown };
};

export async function createRelS3Fixture(options: FixtureOptions = {}) {
  const directory = await mkdtemp(join(await realpath(tmpdir()), "kiana-rel-s3-browser-"));
  const workspace = join(directory, "workspace");
  const agent = join(directory, "agent");
  const token = randomBytes(32).toString("hex");
  let requestId = 0;

  async function start(port = "0") {
    const args = ["--protocol", "http", "--listen", `127.0.0.1:${port}`, "--token-env",
      "KIANA_HOST_TOKEN", "--print-ready-json", "--cwd", workspace, "--no-extensions"];
    if (options.offline !== false) args.push("--offline");
    if (options.sessionLog) args.push("--log", join(directory, "host.log"));
    const child = spawn(relS3HostBinary, args, {
      cwd: workspace,
      env: {
        PATH: process.env.PATH,
        SHELL: process.env.SHELL ?? "/bin/sh",
        TERM: "xterm-256color",
        COLORTERM: "truecolor",
        HOME: directory,
        XDG_CONFIG_HOME: join(directory, "config"),
        XDG_CACHE_HOME: join(directory, "cache"),
        KIANA_CONTINUITY_DIR: join(directory, "continuity"),
        KIANA_HOST_TOKEN: token,
        KIANA_CODING_AGENT_DIR: agent,
        NO_PROXY: "localhost,127.0.0.1",
        ...options.hostEnv,
      },
      stdio: ["ignore", "pipe", "pipe"],
    });
    let diagnostics = "";
    child.stderr.setEncoding("utf8").on("data", chunk => { diagnostics = (diagnostics + chunk).slice(-4096); });
    const lines = createInterface({ input: child.stdout });
    const exited = once(child, "exit");
    async function stop(signal: NodeJS.Signals = "SIGTERM") {
      if (child.exitCode !== null || child.signalCode !== null || !child.pid) return;
      child.kill(signal);
      const timeout = setTimeout(() => child.kill("SIGKILL"), 5_000);
      try {
        const [, actualSignal] = await exited;
        if (signal === "SIGKILL") expect(actualSignal).toBe("SIGKILL");
      } finally {
        clearTimeout(timeout);
      }
    }
    try {
      const line = await Promise.race([
        once(lines, "line", { signal: AbortSignal.timeout(15_000) }).then(([line]) => String(line)),
        exited.then(() => { throw new Error("Host exited before readiness"); }),
      ]);
      const ready = JSON.parse(line) as Endpoint & { ok: boolean; pid: number; protocol: string };
      expect(ready).toMatchObject({ ok: true, pid: child.pid, protocol: "kiana-local-http-v1" });
      expect(ready.base_url).toMatch(/^http:\/\/127\.0\.0\.1:\d+$/);
      if (port !== "0") expect(new URL(ready.base_url).port).toBe(port);
      return { endpoint: { base_url: ready.base_url, ws_url: ready.ws_url, token }, stop };
    } catch (error) {
      await stop().catch(() => {});
      throw new Error(`Host readiness failed for ${relS3HostBinary}. ${diagnostics.replaceAll(token, "[redacted]")}`, { cause: error });
    } finally {
      lines.close();
    }
  }

  let host: Awaited<ReturnType<typeof start>>;
  try {
    await Promise.all([mkdir(workspace), mkdir(agent)]);
    await writeFile(join(agent, "trust.json"), JSON.stringify({ [workspace]: true }));
    await options.seed?.({ directory, workspace, agent });
    host = await start();
  } catch (error) {
    await rm(directory, { recursive: true, force: true });
    throw error;
  }

  async function request(path: string, init: RequestInit = {}) {
    if (!path.startsWith("/") || path.startsWith("//")) throw new Error("Expected a daemon route");
    const { base_url, token } = host.endpoint;
    const headers = new Headers(init.headers);
    if (!headers.has("Authorization")) headers.set("Authorization", `Bearer ${token}`);
    if (init.body && !headers.has("Content-Type")) headers.set("Content-Type", "application/json");
    return fetch(base_url + path, {
      ...init, headers, redirect: "error", signal: init.signal ?? AbortSignal.timeout(10_000),
    });
  }

  return {
    directory, workspace, agent,
    get endpoint() { return host.endpoint; },
    request,
    async rpc<T = unknown>(method: string, params: Record<string, unknown> = {}) {
      const response = await request("/rpc", {
        method: "POST", body: JSON.stringify({ v: 1, schema_version: 3, id: `rel-s3-${++requestId}`, method, params }),
      });
      return await response.json() as RelS3RpcEnvelope<T>;
    },
    async openPage(page: Page, { selectedPath = workspace } = {}) {
      // Vite preview serves the compiled app. Only shell endpoint discovery and
      // the OS chooser are bridged here. The app sends every daemon call itself.
      await page.addInitScript(({ endpoint, selectedPath }) => {
        Object.defineProperty(window, "__TAURI_INTERNALS__", { value: {
          async invoke(method: string) {
            if (method === "get_daemon_endpoint") return endpoint;
            if (method === "pick_folder") return selectedPath;
            throw new Error(`Unexpected native command: ${method}`);
          },
        } });
      }, { endpoint: host.endpoint, selectedPath });
      await page.goto("/");
      await expect(page.getByRole("heading", { name: "Welcome to Kiana" })).toBeVisible();
    },
    async openSpace(page: Page, expectedPath = workspace) {
      await expect(page.locator(".cockpit-connection-notice")).toHaveCount(0, { timeout: 15_000 });
      const open = page.getByRole("button", { name: /^open (local )?folder$/i }).first();
      await expect(open).toBeEnabled({ timeout: 15_000 });
      const opened = page.waitForResponse(response => response.request().method() === "POST"
        && response.url() === `${host.endpoint.base_url}/api/v1/spaces/open`);
      await open.click();
      const response = await opened;
      expect(response.status()).toBe(200);
      const space = await response.json() as { space_id: string; root_path: string; trusted: boolean };
      expect(space).toMatchObject({ root_path: expectedPath, trusted: true, space_id: expect.any(String) });
      await expect(page.getByRole("tab", { name: "Code" })).toBeVisible();
      return space;
    },
    stopHost: () => host.stop("SIGKILL"),
    async restartHost() {
      host = await start(new URL(host.endpoint.base_url).port);
    },
    async dispose() {
      try { await host.stop(); } finally { await rm(directory, { recursive: true, force: true }); }
    },
  };
}
