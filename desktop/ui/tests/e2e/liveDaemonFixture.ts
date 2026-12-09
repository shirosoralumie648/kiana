import { spawn } from "node:child_process";
import { randomBytes } from "node:crypto";
import { once } from "node:events";
import { mkdir, mkdtemp, realpath, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { createInterface } from "node:readline";
import { fileURLToPath } from "node:url";
import { createServer } from "vite";

export const stagedHost = process.env.KIANA_U1S3_HOST_BINARY ?? "/data/cargo-target/debug/kiana-host";
const uiRoot = fileURLToPath(new URL("../../", import.meta.url));

export async function createLiveFixture() {
  const directory = await mkdtemp(join(await realpath(tmpdir()), "kiana-ui-live-"));
  const workspace = join(directory, "workspace");
  const project = join(directory, "browse-project");
  const agent = join(directory, "agent");
  const token = randomBytes(32).toString("hex");
  const fixtureFile = "hello.txt";
  const fileContent = "Original live test file.\n";

  async function seed() {
    await Promise.all([
      mkdir(workspace), mkdir(agent), mkdir(join(project, ".git", "objects"), { recursive: true }),
      mkdir(join(project, ".git", "refs", "heads"), { recursive: true }),
    ]);
    await Promise.all([
      writeFile(join(agent, "trust.json"), JSON.stringify({ [workspace]: true, [project]: true })),
      writeFile(join(workspace, fixtureFile), fileContent),
      writeFile(join(project, fixtureFile), fileContent),
      writeFile(join(project, ".git", "HEAD"), "ref: refs/heads/fixture\n"),
      writeFile(join(project, ".git", "config"), "[core]\n\trepositoryformatversion = 0\n\tbare = false\n"),
    ]);
  }

  async function start(port = "0") {
    const env = {
      PATH: process.env.PATH, SHELL: process.env.SHELL ?? "/bin/sh", TERM: "xterm-256color",
      HOME: directory, USERPROFILE: directory, XDG_CONFIG_HOME: directory, XDG_CACHE_HOME: directory,
      KIANA_HOST_TOKEN: token, KIANA_CODING_AGENT_DIR: agent,
    };
    const host = spawn(stagedHost, ["--protocol", "http", "--listen", `127.0.0.1:${port}`,
      "--token-env", "KIANA_HOST_TOKEN", "--print-ready-json", "--cwd", workspace, "--offline", "--no-extensions"],
    { env, stdio: ["ignore", "pipe", "pipe"] });
    let diagnostics = "";
    host.stderr.setEncoding("utf8").on("data", chunk => { diagnostics = (diagnostics + chunk).slice(-8192); });
    const lines = createInterface({ input: host.stdout });
    const exit = once(host, "exit").then(() => {});
    const stop = async (signal: NodeJS.Signals = "SIGTERM") => {
      if (host.exitCode !== null || host.signalCode !== null) return;
      host.kill(signal);
      const timeout = setTimeout(() => { host.kill("SIGKILL"); }, 5_000);
      try { await exit; } finally { clearTimeout(timeout); }
    };
    const readinessTimeout = AbortSignal.timeout(20_000);
    try {
      const line = await Promise.race([
        once(lines, "line", { signal: readinessTimeout }).then(([value]) => String(value)),
        exit.then(() => { throw new Error("Host stopped before readiness"); }),
      ]);
      const ready = JSON.parse(line) as { ok: boolean; protocol: string; base_url: string; ws_url: string };
      if (!ready.ok || ready.protocol !== "kiana-local-http-v1") throw new Error("Unexpected host readiness frame");
      return { endpoint: { base_url: ready.base_url, ws_url: ready.ws_url, token }, stop };
    } catch (error) {
      await stop().catch(() => {});
      throw new Error(`Could not start the staged host: ${diagnostics.replaceAll(token, "[redacted]")}`, { cause: error });
    } finally {
      lines.close();
    }
  }

  let origin: string;
  let stopVite: (() => Promise<void>) | undefined;
  let stopHost: (() => Promise<void>) | undefined;
  let host: Awaited<ReturnType<typeof start>>;
  try {
    await seed();
    host = await start();
    stopHost = host.stop;
    const vite = await createServer({
      root: uiRoot,
      mode: "development",
      cacheDir: join(directory, "vite-cache"),
      server: { host: "127.0.0.1", port: 0, strictPort: true, hmr: false },
      define: {
        "import.meta.env.VITE_KIANA_DAEMON_URL": JSON.stringify(host.endpoint.base_url),
        "import.meta.env.VITE_KIANA_HOST_TOKEN": JSON.stringify(token),
      },
      plugins: [{
        name: "kiana-live-client-test-page",
        configureServer(server) {
          server.middlewares.use("/__live_client", (_request, response) => {
            response.setHeader("Content-Type", "text/html");
            response.end("<!doctype html><title>Kiana live client</title>");
          });
        },
      }],
    });
    stopVite = () => vite.close();
    await vite.listen();
    const address = vite.httpServer?.address();
    if (!address || typeof address === "string") throw new Error("Could not determine the live test UI port");
    origin = `http://127.0.0.1:${address.port}`;
  } catch (error) {
    await Promise.all([stopVite?.(), stopHost?.()]);
    await rm(directory, { recursive: true, force: true });
    throw error;
  }

  return {
    origin, project, workspace, fixtureFile, fileContent, endpoint: host.endpoint,
    stopHost: () => host.stop("SIGKILL"),
    async restartHost() {
      host = await start(new URL(host.endpoint.base_url).port);
    },
    async dispose() {
      await Promise.all([stopVite?.(), host.stop()]);
      await rm(directory, { recursive: true, force: true });
    },
  };
}
