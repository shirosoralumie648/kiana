import { execFile } from "node:child_process";
import { once } from "node:events";
import { mkdir, readFile, stat, writeFile } from "node:fs/promises";
import { createServer } from "node:http";
import { join } from "node:path";
import { promisify } from "node:util";
import { expect, test } from "@playwright/test";
import type { Locator, Page, Response, TestInfo } from "@playwright/test";
import { createRelS3Fixture } from "./rel-s3-fixture.ts";

type Fixture = Awaited<ReturnType<typeof createRelS3Fixture>>;
const gitRead = promisify(execFile);
const providerId = "rel-s3-local";
const agentModel = "rel-s3-agent";
const discoveredModel = "rel-s3-discovered";
const assistantReply = "REL-S3 loopback evidence received.";
const obsoleteMemory = "rel-s3-obsolete";
const isRecall = (payload: GatewayRequest) => JSON.stringify(payload.messages[0])?.includes("You select which stored memories") === true;

interface GatewayRequest {
  model: string;
  messages: unknown[];
  tools?: { function: { name: string } }[];
}

async function loopbackProvider(reject?: (payload: GatewayRequest) => boolean) {
  const modelsRequests: string[] = [];
  const completions: GatewayRequest[] = [];
  const server = createServer(async (request, response) => {
    if (request.method === "GET" && request.url === "/v1/models") {
      modelsRequests.push(request.url);
      response.writeHead(200, { "content-type": "application/json", etag: '"rel-s3-catalog"' });
      response.end(JSON.stringify({ object: "list", data: [
        { id: discoveredModel, display_name: "REL-S3 discovered model", context_window: 32768 },
      ] }));
      return;
    }
    if (request.method !== "POST" || request.url !== "/v1/chat/completions") {
      response.writeHead(404).end();
      return;
    }
    try {
      const chunks: Buffer[] = [];
      for await (const chunk of request) chunks.push(Buffer.from(chunk));
      const payload = JSON.parse(Buffer.concat(chunks).toString("utf8")) as GatewayRequest;
      completions.push(payload);
      if (reject?.(payload)) {
        response.writeHead(400, { "content-type": "application/json" });
        response.end(JSON.stringify({ error: { message: "Synthetic downstream review failure" } }));
        return;
      }
      const probesTool = payload.tools?.some(tool => tool.function.name === "kiana_preflight");
      const delta = probesTool ? { role: "assistant", tool_calls: [{
        index: 0, id: "rel-s3-preflight-call", type: "function",
        function: { name: "kiana_preflight", arguments: "{}" },
      }] } : { role: "assistant", content: isRecall(payload) ? JSON.stringify([obsoleteMemory]) : assistantReply };
      const frames = [ { delta, finish_reason: null },
        { delta: {}, finish_reason: probesTool ? "tool_calls" : "stop" } ];
      const body = frames.map(choice => "data: " + JSON.stringify({
        id: "rel-s3-reply", object: "chat.completion.chunk", created: 1, model: payload.model,
        choices: [{ index: 0, ...choice }],
      }) + "\n\n").join("") + "data: [DONE]\n\n";
      response.writeHead(200, { "content-type": "text/event-stream", "content-length": Buffer.byteLength(body) });
      response.end(body);
    } catch {
      response.writeHead(400).end();
    }
  });
  server.listen(0, "127.0.0.1");
  await once(server, "listening");
  const address = server.address();
  if (!address || typeof address === "string") throw new Error("Loopback provider did not bind");
  return {
    baseUrl: `http://127.0.0.1:${address.port}/v1`, modelsRequests, completions,
    async dispose() {
      const closed = once(server, "close");
      server.close();
      server.closeAllConnections();
      await closed;
    },
  };
}

async function seedModel(agent: string, baseUrl: string, settings: Record<string, unknown> = {}) {
  await writeFile(join(agent, "settings.json"), JSON.stringify({
    defaultProvider: providerId, defaultModel: agentModel, ...settings,
  }));
  await writeFile(join(agent, "models.json"), JSON.stringify({
    schemaVersion: 2, providers: { [providerId]: {
      baseUrl, api: "openai-completions", auth: { kind: "none" },
      models: {
        [agentModel]: { mode: "define", contextWindow: 32768, maxOutputTokens: 1024 },
        "rel-s3-patched": { mode: "define", contextWindow: 32768, maxOutputTokens: 1024 },
      },
    } },
  }));
}

async function hostJson<T>(fixture: Fixture, path: string, method = "GET", data?: unknown, status = 200): Promise<T> {
  const response = await fixture.request(path, { method, ...(data === undefined ? {} : {
    headers: { "content-type": "application/json" }, body: JSON.stringify(data),
  }) });
  const body = await response.json();
  expect(response.status, `${method} ${path}: ${JSON.stringify(body)}`).toBe(status);
  return body as T;
}

function nextResponse(page: Page, method: string, suffix: string) {
  return page.waitForResponse(response =>
    response.request().method() === method && new URL(response.url()).pathname.endsWith(suffix));
}

async function responseBody(response: Response, status = 200) {
  const body = await response.json();
  expect(response.status(), JSON.stringify(body)).toBe(status);
  return body;
}

async function evidence(page: Page, info: TestInfo, name: string) {
  const path = info.outputPath(`${name}.png`);
  await page.screenshot({ path, animations: "disabled" });
  await info.attach(name, { path, contentType: "image/png" });
}

test.describe("REL-S3 Journey 4 · Git review, acceptance, context", () => {
  test("accept and revert distinct real Git hunks, undo, and block a secret commit", async ({ page }, info) => {
    const file = "review.txt";
    const original = Array.from({ length: 34 }, (_, number) => `original line ${number + 1}\n`).join("");
    const accepted = original.replace("original line 3\n", "accepted first hunk\n");
    const changed = accepted.replace("original line 30\n", "rejected second hunk\n");
    const fixture = await createRelS3Fixture({ seed: async ({ workspace }) => {
      const gitDir = join(workspace, ".git");
      await mkdir(join(gitDir, "objects"), { recursive: true });
      await mkdir(join(gitDir, "refs", "heads"), { recursive: true });
      await writeFile(join(gitDir, "HEAD"), "ref: refs/heads/review\n");
      await writeFile(join(gitDir, "config"),
        "[core]\n repositoryformatversion = 0\n bare = false\n[user]\n name = REL-S3 Fixture\n email = rel-s3@example.invalid\n");
      await writeFile(join(workspace, file), original);
    } });
    const git = async (...args: string[]) => (await gitRead("git", ["--no-optional-locks", "--no-pager", ...args], { cwd: fixture.workspace })).stdout;
    try {
      const spaces = await hostJson<{ space_id: string }[]>(fixture, "/api/v1/spaces");
      const base = `/api/v1/spaces/${spaces[0].space_id}/git`;
      const baseline = await hostJson<{ sha: string }>(fixture, `${base}/commit`, "POST",
        { message: "Add review fixture", files: [file], run_secret_shield: true });
      expect(await git("show", `HEAD:${file}`)).toBe(original);
      await writeFile(join(fixture.workspace, file), changed);
      const key = "ghp_" + "0123456789ABCDEFGHIJKLMNOPQRST";
      await writeFile(join(fixture.workspace, "credential.env"), `# Synthetic test value\nSERVICE_TOKEN=${key}\n`);

      await fixture.openPage(page);
      await fixture.openSpace(page);
      await page.getByRole("tab", { name: "Diff", exact: true }).click();
      const changes = page.getByRole("region", { name: "Local Changes", exact: true }).filter({ visible: true });
      const review = changes.locator("article").filter({ has: page.getByText(file, { exact: true }) });
      await expect(review.getByRole("button", { name: "Accept", exact: true })).toHaveCount(2);
      const accept = nextResponse(page, "POST", "/git/hunk");
      await review.getByRole("button", { name: "Accept", exact: true }).first().click();
      const acceptedResponse = await accept;
      expect(acceptedResponse.request().postDataJSON()).toMatchObject({ path: file, action: "accept" });
      expect(await responseBody(acceptedResponse)).toEqual({ ok: true, undo_id: expect.any(String) });
      expect(await git("show", `:${file}`)).toBe(accepted);
      expect(await readFile(join(fixture.workspace, file), "utf8")).toBe(changed);

      await expect(review.getByRole("button", { name: "Revert", exact: true })).toHaveCount(1);
      const revert = nextResponse(page, "POST", "/git/hunk");
      await review.getByRole("button", { name: "Revert", exact: true }).click();
      const revertedResponse = await revert;
      const reverted = await responseBody(revertedResponse);
      expect(revertedResponse.request().postDataJSON()).toMatchObject({ path: file, action: "revert" });
      expect(reverted).toEqual({ ok: true, undo_id: expect.any(String) });
      expect(await readFile(join(fixture.workspace, file), "utf8")).toBe(accepted);

      const undo = nextResponse(page, "POST", "/git/undo");
      const toast = changes.locator("[data-kit=toast]").filter({ hasText: "Hunk reverted." });
      await toast.getByRole("button", { name: "Undo", exact: true }).click();
      const undoneResponse = await undo;
      expect(undoneResponse.request().postDataJSON()).toEqual({ undo_id: reverted.undo_id });
      expect(await responseBody(undoneResponse)).toEqual({ ok: true });
      expect(await readFile(join(fixture.workspace, file), "utf8")).toBe(changed);
      expect(await git("show", `:${file}`)).toBe(accepted);

      await changes.getByRole("button", { name: "Commit…" }).click();
      const commit = page.getByRole("dialog", { name: "Local Commit" });
      await commit.getByRole("textbox", { name: "Commit message" }).fill("Attempt to add synthetic credential");
      await commit.getByRole("checkbox", { name: /review\.txt/ }).uncheck();
      await expect(commit.getByRole("checkbox", { name: /credential\.env/ })).toBeChecked();
      const blocked = nextResponse(page, "POST", "/git/commit");
      await commit.getByRole("button", { name: "Commit selected files" }).click();
      const blockedResponse = await blocked;
      expect(blockedResponse.request().postDataJSON()).toMatchObject({ files: ["credential.env"], run_secret_shield: true });
      expect(await responseBody(blockedResponse, 422)).toEqual({
        code: "E_SECRET_DETECTED", locations: [{ path: "credential.env", line: 2 }],
      });
      await expect(commit.getByRole("alert")).toContainText("Secret Shield");
      await expect(commit.getByRole("list", { name: "Secret Shield locations" })).toContainText("credential.env:2");
      expect((await git("rev-parse", "HEAD")).trim()).toBe(baseline.sha);
      await evidence(page, info, "journey-4-secret-shield");
    } finally { await fixture.dispose(); }
  });

  test("a real submitted Work stays unverified and unaccepted in all four layers", async ({ page }, info) => {
    const fixture = await createRelS3Fixture({ hostEnv: { KIANA_CONTINUITY_WORK: "1" }, sessionLog: true });
    try {
      const path = "/api/v1/workflows/acceptance";
      await hostJson(fixture, path, "PUT", { definition: {
        schema_version: 1, id: "acceptance", entry: "inspect",
        nodes: [{ id: "inspect", type: "human_gate", prompt: "Inspect the review fixture.", end: "passed" }],
      } });
      const objective = "Review the release candidate";
      const started = await hostJson<{ run: { work_uid: string } }>(fixture, `${path}/run`, "POST", { work: {
        objective,
        goal: { revision: 1, clauses: { objective: { id: "objective", text: objective, introducedAt: 1 } },
          mustNot: {}, tombstones: {}, retiredIds: [], usedConfirmations: ["rel-s3-confirmed"] },
        acceptance: [{ id: "AC-1", statement: "When reviewed, the release candidate shall have independent evidence." }],
        max_budget_usd: 1, frozen_interfaces: {}, packages: [],
      } });
      const uid = started.run.work_uid;
      const snapshot = () => fixture.rpc<{ work_views: { work_uid: string; lifecycle: string; header_revision: number }[] }>("foreground.snapshot");
      await fixture.openPage(page);
      await fixture.openSpace(page);
      const initialSnapshot = await snapshot();
      const initial = initialSnapshot.result?.work_views.find(work => work.work_uid === uid);
      expect(initial, JSON.stringify({ uid, initialSnapshot })).toMatchObject({ work_uid: uid, lifecycle: "Open", header_revision: expect.any(Number) });
      const projectedSubmission = page.waitForResponse(async response => {
        if (new URL(response.url()).pathname !== "/rpc" || response.request().method() !== "POST"
          || response.request().postDataJSON().method !== "foreground.snapshot") return false;
        const body = await response.json() as { result?: { work_views: { work_uid: string; lifecycle: string }[] } };
        return body.result?.work_views.some(work => work.work_uid === uid && work.lifecycle === "Submitted") === true;
      });
      const submitted = await fixture.rpc("work.command", {
        work_uid: uid, command: "acceptance.submit", expected_revision: initial!.header_revision,
        payload: {}, idempotency_key: "rel-s3-submit-once",
      });
      expect(submitted).toMatchObject({ result: { state: "committed" } });
      const current = (await snapshot()).result?.work_views.find(work => work.work_uid === uid);
      expect(current?.lifecycle).toBe("Submitted");

      await projectedSubmission;
      await page.getByRole("button", { name: "Works & Fleet", exact: true }).click();
      await page.getByRole("combobox", { name: "Focused Work" }).selectOption(uid);
      await page.getByRole("tab", { name: "Review", exact: true }).click();
      const panel = page.getByRole("tabpanel", { name: "Review" }).locator('[data-cockpit="acceptance"]');
      await expect(panel.getByRole("heading", { name: "Acceptance layers" })).toBeVisible();
      const labels = panel.locator(".cockpit-acceptance-strip dt");
      await expect(labels).toHaveText([/^Build(?:\s*Unreported · Run)?$/, /^Unit Test(?:\s*Unreported · Receipt)?$/,
        "Independent Verify", "Acceptance"]);
      await expect(panel.locator('[data-layer="verification"]')).toHaveAttribute("data-state", "unverified");
      await expect(panel.locator('[data-layer="acceptance"]')).toHaveAttribute("data-state", "open");
      await expect(panel.getByText("Accepted", { exact: true })).toHaveCount(0);
      await evidence(page, info, "journey-4-submitted-unverified");
    } finally { await fixture.dispose(); }
  });

  test("seven-layer Context X-Ray pins a file and excludes one memory on the next request", async ({ page }, info) => {
    const upstream = await loopbackProvider();
    let fixture: Fixture | undefined;
    const document = "pin-this.txt";
    const memory = obsoleteMemory;
    try {
      fixture = await createRelS3Fixture({ seed: async ({ agent, directory, workspace }) => {
        const memoryDir = join(directory, ".kiana", "memory");
        await seedModel(agent, upstream.baseUrl, { memory: { enabled: true, userRoot: memoryDir, scopes: { user: true } } });
        await mkdir(join(memoryDir, "topics"), { recursive: true });
        await writeFile(join(memoryDir, "MEMORY.md"),
          `<!-- kiana-memory-format: 1 -->\n<!-- revision: 1 -->\n- [reference] [Obsolete fixture](topics/${memory}.md) — Legacy workflow note\n`);
        await writeFile(join(memoryDir, "topics", `${memory}.md`),
          `---\nid: "${memory}"\nname: "Obsolete fixture"\ndescription: "Legacy workflow note"\ntype: reference\nrevision: 1\n---\nObsolete synthetic fixture body.\n`);
        await writeFile(join(workspace, document), "Unique REL-S3 pin fixture bytes.\n");
      } });
      const contextEvents: Record<string, unknown>[] = [];
      page.on("websocket", socket => {
        if (new URL(socket.url()).pathname !== "/events") return;
        socket.on("framereceived", frame => {
          if (typeof frame.payload !== "string") return;
          const event = JSON.parse(frame.payload) as Record<string, unknown>;
          if (event.type === "cockpit.context_xray") contextEvents.push(event);
        });
      });
      await fixture.openPage(page);
      await fixture.openSpace(page);
      const message = page.getByRole("textbox", { name: "Message" });
      const send = async (text: string) => {
        await message.fill(text);
        const prompt = page.waitForResponse(response => new URL(response.url()).pathname === "/rpc"
          && response.request().method() === "POST" && response.request().postDataJSON().method === "session.prompt");
        await page.getByRole("button", { name: "Send message" }).click();
        expect(await responseBody(await prompt)).toMatchObject({ result: { turn_id: expect.any(String) } });
      };
      await send("Catalog my context before any controls.");
      await expect(page.getByText(assistantReply, { exact: true })).toHaveCount(1);
      const chatCompletions = () => upstream.completions.filter(call => !isRecall(call));
      expect(chatCompletions()).toHaveLength(1);
      const first = JSON.stringify(chatCompletions()[0].messages);
      expect(first).toContain(`topics/${memory}.md`);
      expect(first).toContain("Obsolete synthetic fixture body.");
      expect(first).not.toContain("kiana-pinned-file");

      await page.locator(".wb-strip-right").getByRole("button", { name: "Context X-Ray", exact: true }).click();
      const panel = page.locator('[data-cockpit="context"]:visible');
      await panel.getByText("System prompt layers", { exact: true }).click();
      await expect(panel.locator(".cockpit-prompt-layers > li")).toHaveCount(7);
      await expect(panel.locator('[data-prompt-cache="CACHED_PREFIX"]')).toHaveCount(3);
      await expect(panel.locator('[data-prompt-cache="DYNAMIC_SUFFIX"]')).toHaveCount(4);
      await expect(panel.locator("[data-context-share]")).toHaveCount(5);
      await panel.locator("summary").filter({ hasText: /^Memory$/ }).click();
      const memoryRow = panel.locator(`[data-memory-id="${memory}"]`);
      const exclude = nextResponse(page, "POST", "/context/exclude-memory");
      await memoryRow.getByRole("button", { name: "Exclude memory" }).click();
      expect(await responseBody(await exclude)).toEqual({ ok: true, memory_id: memory, excluded: true });
      await expect(memoryRow).toHaveAttribute("data-excluded", "true");

      await panel.locator("summary").filter({ hasText: /^Files$/ }).click();
      await panel.getByRole("textbox", { name: "Workspace-relative file path" }).fill(document);
      const pin = nextResponse(page, "POST", "/context/pin");
      await panel.getByRole("button", { name: "Pin file", exact: true }).click();
      expect(await responseBody(await pin)).toEqual({ ok: true, path: document, pinned: true });
      await expect(panel.locator(`[data-context-file="${document}"]`)).toHaveAttribute("data-pinned", "true");
      await send("Catalog my context after the pin and exclusion.");
      await expect(page.getByText(assistantReply, { exact: true })).toHaveCount(2);
      expect(chatCompletions()).toHaveLength(2);
      const second = JSON.stringify(chatCompletions()[1].messages);
      expect(second).not.toContain(`topics/${memory}.md`);
      expect(second).not.toContain("Obsolete synthetic fixture body.");
      expect(second).toContain("kiana-pinned-file");
      expect(second).toContain("Unique REL-S3 pin fixture bytes.");
      await expect.poll(() => contextEvents.at(-1)).toMatchObject({
        buckets: expect.arrayContaining([
          expect.objectContaining({ kind: "files", items: expect.arrayContaining([expect.objectContaining({ path: document, pinned: true })]) }),
        ]),
      });
      const buckets = contextEvents.at(-1)?.buckets as { kind: string; items: { id?: string }[] }[];
      expect(buckets.find(bucket => bucket.kind === "memory")?.items.some(item => item.id === memory)).toBe(false);
      await evidence(page, info, "journey-4-context-x-ray");
    } finally {
      await fixture?.dispose();
      await upstream.dispose();
    }
  });
});

interface WorkflowRunEvidence {
  readonly run: { graph_revision: number; run_id: string; status: string; node_id: string; message?: string };
}

async function patchReviewer(page: Page, workflow: Locator, path: string, gate: string, run: WorkflowRunEvidence["run"]) {
  await workflow.getByRole("button", { name: "Pause downstream", exact: true }).click();
  const disclosure = (text: RegExp) => workflow.locator("details").filter({
    has: page.locator("summary").filter({ hasText: text }),
  });
  const insert = disclosure(/^Insert a live step$/);
  await insert.locator("summary").click();
  await insert.getByRole("combobox", { name: "Insert after" }).selectOption(gate);
  await insert.getByRole("textbox", { name: "New step ID" }).fill("extra-review");
  await insert.getByRole("textbox", { name: "Instructions" }).fill("Review the exact REL-S3 output.");
  const insertion = nextResponse(page, "POST", `${path}/patch_live`);
  await insert.getByRole("button", { name: "Apply live patch", exact: true }).click();
  expect(await responseBody(await insertion)).toMatchObject({
    run: { run_id: run.run_id, graph_revision: run.graph_revision + 1 },
    run_definition: { nodes: expect.arrayContaining([expect.objectContaining({ id: "extra-review", type: "agent", role: "reviewer" })]) },
  });
  await expect(workflow.locator('[data-node-id="extra-review"]')).toBeVisible();

  const downstream = disclosure(/^Edit a downstream step$/);
  await downstream.locator("summary").click();
  await downstream.getByRole("combobox", { name: "Step", exact: true }).selectOption("verify");
  await downstream.getByRole("textbox", { name: "Model", exact: true }).fill(`${providerId}/rel-s3-patched`);
  const edit = nextResponse(page, "POST", `${path}/patch_live`);
  await downstream.getByRole("button", { name: "Apply live patch", exact: true }).click();
  expect(await responseBody(await edit)).toMatchObject({
    run: { run_id: run.run_id, graph_revision: run.graph_revision + 2 },
    run_definition: { nodes: expect.arrayContaining([expect.objectContaining({ id: "verify", model: `${providerId}/rel-s3-patched` })]) },
  });
  await expect(workflow.getByText(`Graph revision ${run.graph_revision + 2}`, { exact: true })).toBeVisible();
}

async function enterWorkflow(fixture: Fixture, page: Page) {
  await fixture.openPage(page);
  await fixture.openSpace(page);
  await page.locator(".wb-strip-right").getByRole("button", { name: "Plan & DAG", exact: true }).click();
  const workflow = page.locator('[data-cockpit="workflow"]:visible');
  await workflow.getByRole("button", { name: "Run workflow", exact: true }).click();
  return workflow;
}

async function replayFrom(page: Page, path: string, node: Locator, nodeId: string, runId: string) {
  const replay = nextResponse(page, "POST", `${path}/replay_node`);
  await node.getByRole("button", { name: "Replay from this step" }).click();
  const response = await replay;
  expect(response.request().postDataJSON()).toEqual({ node_id: nodeId });
  expect(await responseBody(response)).toMatchObject({ run: { run_id: runId } });
}

test.describe("REL-S3 Journey 5 · models, Fleet and live workflow", () => {
  test("discovers a live /v1/models catalog and preflights a discovered model with tool calling", async ({ page }, info) => {
    const upstream = await loopbackProvider();
    let fixture: Fixture | undefined;
    try {
      // Suppress background refresh of the bundled catalog. Explicit discovery is still online.
      fixture = await createRelS3Fixture({ offline: false, seed: async ({ agent }) => {
        await writeFile(join(agent, "settings.json"), JSON.stringify({ offline: true }));
      } });
      await fixture.openPage(page);
      await page.getByRole("button", { name: "Configure models", exact: true }).click();
      const models = page.getByRole("dialog", { name: "Models & Providers" });
      await models.getByRole("button", { name: "Add provider", exact: true }).click();
      const provider = models.getByRole("group", { name: "Add provider", exact: true });
      await provider.getByRole("textbox", { name: "Provider ID" }).fill(providerId);
      await provider.getByRole("textbox", { name: "Display name" }).fill("REL-S3 loopback gateway");
      await provider.getByRole("textbox", { name: "API base URL" }).fill(upstream.baseUrl);
      await provider.getByLabel("API key", { exact: true }).fill("rel-s3-local-fixture-key");
      const create = nextResponse(page, "POST", `/api/v1/providers/${providerId}`);
      await models.getByRole("button", { name: "Save", exact: true }).click();
      expect(await responseBody(await create)).toMatchObject({
        providers: expect.arrayContaining([expect.objectContaining({ id: providerId, baseUrl: upstream.baseUrl })]),
      });
      const discoveryCount = upstream.modelsRequests.length;
      const discovery = nextResponse(page, "POST", `/api/v1/providers/${providerId}/discover`);
      await models.getByRole("button", { name: "Refresh /v1/models", exact: true }).click();
      expect(await responseBody(await discovery)).toMatchObject({ offline: false });
      await expect(models.getByText("Remote models refreshed.", { exact: true })).toBeVisible();
      expect(upstream.modelsRequests.slice(discoveryCount)).toEqual(["/v1/models"]);
      await models.getByRole("combobox", { name: "Model", exact: true }).selectOption(discoveredModel);
      await expect(models.getByText("Discovered", { exact: true })).toBeVisible();
      await models.getByRole("combobox", { name: "Requested thinking" }).selectOption("max");
      await models.getByRole("checkbox", { name: "Test tool calling" }).check();
      const preflight = nextResponse(page, "POST", "/api/v1/models/preflight");
      await models.getByRole("button", { name: "Run preflight", exact: true }).click();
      const preflightResponse = await preflight;
      expect(preflightResponse.request().postDataJSON()).toMatchObject({
        provider: providerId, model: discoveredModel, requested_thinking: "max", check_tools: true,
      });
      const probe = await responseBody(preflightResponse);
      expect(probe, JSON.stringify({ probe, receivedModelRequests: upstream.completions.length })).toMatchObject({
        ok: true, requested_thinking: "max", effective_thinking: "off", clamped: true, latency_ms: expect.any(Number),
      });
      expect(upstream.completions).toEqual([expect.objectContaining({
        model: discoveredModel,
        tools: expect.arrayContaining([expect.objectContaining({ function: expect.objectContaining({ name: "kiana_preflight" }) })]),
      })]);
      await expect(models.getByRole("status")).toContainText(/Preflight passed.*max → off/s);
      await evidence(page, info, "journey-5-model-preflight");
    } finally {
      await fixture?.dispose();
      await upstream.dispose();
    }
  });

  test("observes a real Fleet agent and rejects an over-privileged charter", async ({ page }, info) => {
    const upstream = await loopbackProvider();
    let fixture: Fixture | undefined;
    try {
      fixture = await createRelS3Fixture({ hostEnv: { KIANA_CONTINUITY_WORK: "1" }, seed: async ({ agent }) => {
        await seedModel(agent, upstream.baseUrl);
      } });
      await fixture.openPage(page);
      await fixture.openSpace(page);
      await page.getByRole("button", { name: "Works & Fleet", exact: true }).click();
      const fleet = page.locator('[data-cockpit="fleet"]:visible');
      await expect(fleet.getByText("No agents in this fleet.", { exact: true })).toBeVisible();
      const charter = {
        charter_id: "rel-s3-reviewer", issued_by: "master-pm", base_template: "reviewer",
        domain_expertise: "Review evidence", mission: "Inspect the synthetic receipt",
        project_standards: [], watch_outs: [], frozen_interfaces: [],
        deliverable_and_checks: { artifacts: [], required_checks: [] }, overrides: {},
      };
      const path = `/api/v1/charters/${charter.charter_id}`;
      const authorized = await hostJson(fixture, path, "PUT", charter);
      expect(authorized).toMatchObject({ estimated_tokens: expect.any(Number), token_limit: 400 });
      const spawned = await hostJson<{ agent_id: string }>(fixture, "/api/v1/fleet/spawn", "POST", {
        role: "reviewer", task: "Read the synthetic receipt and finish.", charter_id: charter.charter_id,
        overrides: { thinking: "high" },
      });
      const row = fleet.locator(`[data-agent-id="${spawned.agent_id}"]`);
      await expect(row.getByText("reviewer", { exact: true })).toBeVisible();
      await expect(row.getByText("Completed", { exact: true })).toBeVisible();
      await expect(row.getByText(/^high → /)).toBeVisible();
      await expect.poll(() => upstream.completions.some(call => call.model === agentModel)).toBe(true);
      await evidence(page, info, "journey-5-fleet");

      await page.locator(".wb-strip-right").getByRole("button", { name: "Context X-Ray", exact: true }).click();
      const editor = page.locator('[data-cockpit="role-charter"]:visible');
      await expect(editor.getByRole("heading", { name: "Role charter" })).toBeVisible();
      await expect(editor.getByRole("status")).toContainText(/Estimated tokens \d+ \/ 400/);
      await editor.getByText("Authority overrides (JSON)", { exact: true }).filter({ visible: true }).click();
      const overrides = editor.getByRole("textbox", { name: "Authority overrides (JSON)" });
      for (const proposal of [{ write_scope: ["src/**"] }, { tools: ["write"] }]) {
        await overrides.fill(JSON.stringify(proposal));
        const rejection = nextResponse(page, "PUT", path);
        await editor.getByRole("button", { name: "Save", exact: true }).click();
        const rejected = await rejection;
        expect(rejected.request().postDataJSON()).toMatchObject({ overrides: proposal });
        expect([400, 403]).toContain(rejected.status());
        expect(await rejected.json()).toMatchObject({
          code: rejected.status() === 403 ? "E_FLEET_PERMISSION" : "E_INVALID_PARAMS", message: expect.any(String),
        });
        await expect(editor.getByRole("alert")).toContainText(/authorized permissions|daemon rejected/i);
        expect(await hostJson(fixture, path)).toEqual(authorized);
      }
      await evidence(page, info, "journey-5-charter-rejected");
    } finally {
      await fixture?.dispose();
      await upstream.dispose();
    }
  });

  test("hot-inserts a reviewer and replays a failed node without rerunning upstream work", async ({ page }, info) => {
    let rejectVerifier = true;
    const upstream = await loopbackProvider(call => rejectVerifier && call.model === "rel-s3-patched");
    let fixture: Fixture | undefined;
    try {
      const id = "review-recovery";
      const path = `/api/v1/workflows/${id}`;
      fixture = await createRelS3Fixture({ hostEnv: { KIANA_CONTINUITY_WORK: "1" }, seed: async ({ agent }) => {
        await seedModel(agent, upstream.baseUrl);
      } });
      await hostJson(fixture, path, "PUT", { yaml: `schema_version: 1
id: ${id}
entry: inspect
nodes:
  - id: inspect
    type: human_gate
    prompt: Confirm the release evidence.
    next: verify
  - id: verify
    type: agent
    role: reviewer
    prompt: Verify the release evidence.
    end: passed
` });
      const workflow = await enterWorkflow(fixture, page);
      const node = (nodeId: string) => workflow.locator(`[data-node-id="${nodeId}"]`);
      await expect(node("inspect")).toHaveAttribute("data-node-state", "awaiting_human");
      const { run } = await hostJson<WorkflowRunEvidence>(fixture, path);
      await patchReviewer(page, workflow, path, "inspect", run);
      await evidence(page, info, "journey-5-workflow-patched");
      await workflow.getByRole("button", { name: "Approve gate", exact: true }).click();
      await workflow.getByRole("button", { name: "Resume", exact: true }).click();
      await expect(node("verify")).toHaveAttribute("data-node-state", "failed");
      await expect(node("inspect")).toHaveAttribute("data-node-state", "passed");
      await expect(node("extra-review")).toHaveAttribute("data-node-state", "passed");
      expect(upstream.completions.filter(call => call.model === agentModel)).toHaveLength(1);
      expect(upstream.completions.filter(call => call.model === "rel-s3-patched")).toHaveLength(1);

      rejectVerifier = false;
      await replayFrom(page, path, node("verify"), "verify", run.run_id);
      await expect(node("verify")).toHaveAttribute("data-node-state", "passed");
      await expect(node("inspect")).toHaveAttribute("data-node-state", "passed");
      await expect(node("extra-review")).toHaveAttribute("data-node-state", "passed");
      await expect(workflow.getByText("Finished", { exact: true })).toBeVisible();
      expect(upstream.completions.filter(call => call.model === agentModel)).toHaveLength(1);
      expect(upstream.completions.filter(call => call.model === "rel-s3-patched")).toHaveLength(2);
      await evidence(page, info, "journey-5-workflow-replayed");
    } finally {
      await fixture?.dispose();
      await upstream.dispose();
    }
  });

  test("executes the complete agent → fleet → command → gate → loop DAG", async ({ page }, info) => {
    const upstream = await loopbackProvider();
    let fixture: Fixture | undefined;
    try {
      const workflowId = "release-evidence";
      const path = `/api/v1/workflows/${workflowId}`;
      const countArgs = ["touch", "upstream-count.txt"];
      const checkArgs = ["test", "-f", "reviewed.ok"];
      fixture = await createRelS3Fixture({ hostEnv: { KIANA_CONTINUITY_WORK: "1" }, seed: async ({ agent }) => {
        // The workflow deliberately runs two workspace-local commands. Use the
        // product's workspace sandbox policy, with default permissions elsewhere.
        await seedModel(agent, upstream.baseUrl, { permissions: { mode: "workspace" } });
      } });
      const yaml = `schema_version: 1
id: ${workflowId}
entry: scout
nodes:
  - id: scout
    type: agent
    role: scout
    prompt: Record REL-S3 scout.
    next: fan
  - id: fan
    type: fleet
    fan_out:
      - role: reviewer
        prompt: Record REL-S3 fleet.
    next: count
  - id: count
    type: command
    argv: ${JSON.stringify(countArgs)}
    next: review
  - id: review
    type: human_gate
    prompt: Review the upstream evidence.
    next: verify
  - id: verify
    type: agent
    role: reviewer
    prompt: Verify the synthetic evidence.
    next: retry
  - id: retry
    type: loop
    max_iterations: 1
    body:
      - id: check
        type: command
        argv: ${JSON.stringify(checkArgs)}
    until: state.exit_code == 0
    on_exhausted: failed
    end: passed
`;
      await hostJson(fixture, path, "PUT", { yaml });
      const workflow = await enterWorkflow(fixture, page);
      const node = (id: string) => workflow.locator(`[data-node-id="${id}"]`);
      const workflowState = async () => (await hostJson<WorkflowRunEvidence>(fixture!, path)).run;
      try {
        await expect.poll(workflowState).toMatchObject({ status: "awaiting_human", node_id: "review" });
      } catch (error) {
        await info.attach("journey-5-full-dag-host-state", {
          body: JSON.stringify(await workflowState(), null, 2), contentType: "application/json",
        });
        await evidence(page, info, "journey-5-full-dag-blocked");
        throw error;
      }
      await expect(node("review")).toHaveAttribute("data-node-state", "awaiting_human");
      const marker = join(fixture.workspace, "upstream-count.txt");
      const beforeReplay = (await stat(marker, { bigint: true })).mtimeNs;
      const run = await workflowState();
      await patchReviewer(page, workflow, path, "review", run);
      await evidence(page, info, "journey-5-full-dag-patched");
      await workflow.getByRole("button", { name: "Approve gate", exact: true }).click();
      await workflow.getByRole("button", { name: "Resume", exact: true }).click();
      await expect(node("retry")).toHaveAttribute("data-node-state", "failed");
      expect(upstream.completions.filter(call => call.model === "rel-s3-patched")).toHaveLength(1);
      const completionsBeforeReplay = upstream.completions.length;
      await writeFile(join(fixture.workspace, "reviewed.ok"), "Human reviewed the test fixture.\n");
      await replayFrom(page, path, node("retry"), "retry", run.run_id);
      await expect(node("retry")).toHaveAttribute("data-node-state", "passed");
      await expect(workflow.getByText("Finished", { exact: true })).toBeVisible();
      expect((await stat(marker, { bigint: true })).mtimeNs).toBe(beforeReplay);
      expect(upstream.completions).toHaveLength(completionsBeforeReplay);
      await evidence(page, info, "journey-5-full-dag-replayed");
    } finally {
      await fixture?.dispose();
      await upstream.dispose();
    }
  });
});
