import { execFileSync } from "node:child_process";
import { mkdir, readFile, writeFile } from "node:fs/promises";
import { createServer } from "node:http";
import type { ServerResponse } from "node:http";
import { join } from "node:path";
import { expect, test } from "@playwright/test";
import type { Locator, Page, TestInfo } from "@playwright/test";
import { createRelS3Fixture } from "./rel-s3-fixture.ts";

const providerId = "rel-s3-loopback";
const modelId = "rel-s3-golden";
const readMarker = "REL-S3: only the on-disk README contains this sentence.";
const readNames = Array.from({ length: 10 }, (_, i) => `evidence-${i + 1}.txt`);
const writeNames = ["output-one.txt", "output-two.txt", "output-three.txt"];

type UpstreamMessage = { role: string; content?: unknown; tool_call_id?: string };
type UpstreamRequest = { model: string; messages: UpstreamMessage[]; tools?: { function: { name: string } }[] };
type ToolCall = { id: string; type: "function"; function: { name: string; arguments: string } };
type Fixture = Awaited<ReturnType<typeof createRelS3Fixture>>;

function tool(name: string, id: string, args: object): ToolCall {
  return { id, type: "function", function: { name, arguments: JSON.stringify(args) } };
}

function complete(response: ServerResponse, answer: string | readonly ToolCall[]) {
  const chunk = (delta: object, finish_reason: string | null) => ({
    id: "rel-s3-completion", object: "chat.completion.chunk", created: 1, model: modelId,
    choices: [{ index: 0, delta, finish_reason }],
  });
  const messages = typeof answer === "string"
    ? [chunk({ role: "assistant", content: answer }, null), chunk({}, "stop")]
    : [chunk({ role: "assistant", tool_calls: answer.map((call, index) => ({ index, ...call })) }, null), chunk({}, "tool_calls")];
  response.writeHead(200, { "Content-Type": "text/event-stream", "Cache-Control": "no-store" });
  response.end(`${messages.map(message => `data: ${JSON.stringify(message)}\n\n`).join("")}data: [DONE]\n\n`);
}

// The product's model boundary is a deterministic loopback OpenAI-compatible provider.
// The browser, daemon, tool execution, event feed, and LSP are never replaced.
async function localProvider(reply: (request: UpstreamRequest, response: ServerResponse, index: number) => void) {
  const calls: UpstreamRequest[] = [];
  let discoveries = 0;
  const server = createServer(async (request, response) => {
    try {
      if (request.method === "GET" && request.url === "/v1/models") {
        discoveries++;
        response.writeHead(200, { "Content-Type": "application/json" });
        response.end(JSON.stringify({ object: "list", data: [{ id: modelId, object: "model", owned_by: providerId }] }));
        return;
      }
      if (request.method !== "POST" || request.url !== "/v1/chat/completions") {
        response.writeHead(404).end();
        return;
      }
      const buffers: Buffer[] = [];
      for await (const chunk of request) buffers.push(Buffer.from(chunk));
      const body = JSON.parse(Buffer.concat(buffers).toString("utf8")) as UpstreamRequest;
      const index = calls.push(body) - 1;
      reply(body, response, index);
    } catch (error) {
      if (!response.headersSent) response.writeHead(500);
      response.end(String(error));
    }
  });
  await new Promise<void>((resolve, reject) => {
    server.once("error", reject);
    server.listen(0, "127.0.0.1", resolve);
  });
  const address = server.address();
  if (!address || typeof address === "string") throw new Error("Loopback provider has no TCP address");
  return {
    calls, baseUrl: `http://127.0.0.1:${address.port}/v1`,
    get discoveries() { return discoveries; },
    async close() {
      const closed = new Promise<void>((resolve, reject) => server.close(error => error ? reject(error) : resolve()));
      server.closeAllConnections();
      await closed;
    },
  };
}

async function seedModel(agent: string, baseUrl: string, settings: object = {}) {
  await Promise.all([
    writeFile(join(agent, "settings.json"), JSON.stringify({
      defaultProvider: providerId, defaultModel: modelId, ...settings,
    })),
    writeFile(join(agent, "models.json"), JSON.stringify({
      schemaVersion: 2, providers: { [providerId]: {
        baseUrl, auth: { kind: "none" }, api: "openai-completions", discoverModels: true,
        models: { [modelId]: { mode: "define", contextWindow: 32768, maxOutputTokens: 1024 } },
      } },
    })),
  ]);
}

function rpcResponse(page: Page, method: string) {
  return page.waitForResponse(response => new URL(response.url()).pathname === "/rpc"
    && response.request().method() === "POST" && response.request().postDataJSON()?.method === method);
}

function toolResult(request: UpstreamRequest, id: string) {
  return request.messages.find(message => message.role === "tool" && message.tool_call_id === id);
}

async function submitPrompt(page: Page, prompt: string) {
  await page.getByRole("textbox", { name: "Message", exact: true }).fill(prompt);
  const pending = rpcResponse(page, "session.prompt");
  await page.getByRole("button", { name: "Send message" }).click();
  const response = await pending;
  expect(response.ok()).toBe(true);
  expect(await response.json()).toMatchObject({ result: { turn_id: expect.any(String) } });
  return response.request().postDataJSON().params;
}

async function capture(page: Page, info: TestInfo, name: string) {
  const path = info.outputPath(`${name}.png`);
  await page.screenshot({ path, animations: "disabled", caret: "hide", timeout: 8_000 });
  await info.attach(name, { path, contentType: "image/png" });
}

async function retainFailure(page: Page, info: TestInfo) {
  if (!page.isClosed()) await capture(page, info, "last-visible-state").catch(() => {});
}

function fileTab(page: Page, name: string): Locator {
  return page.getByRole("tab", { name: new RegExp(`^${name.replaceAll(".", "\\.")}`) });
}

function openFile(page: Page, name: string) {
  return page.locator(".live-file-tree").getByRole("button", { name, exact: true }).click();
}

async function launchSearch(page: Page, category: "Files" | "Symbols", term: string) {
  await page.keyboard.press("Shift");
  await page.keyboard.press("Shift");
  const dialog = page.getByRole("dialog", { name: "Search Everywhere" });
  await expect(dialog).toBeVisible();
  await dialog.getByRole("button", { name: category, exact: true }).click();
  await dialog.getByRole("combobox", { name: "Search Everywhere" }).fill(term);
  return dialog;
}

async function fileWire(fixture: Fixture, spaceId: string, name: string, params?: { content: string; expected_etag: string }) {
  const url = `/api/v1/spaces/${spaceId}/file`;
  return params ? fixture.request(url, {
    method: "PUT", headers: { "Content-Type": "application/json" }, body: JSON.stringify({ path: name, ...params }),
  }) : fixture.request(`${url}?path=${encodeURIComponent(name)}`);
}

test("REL-S3 Journey 1 opens a Space and completes Work-free Agent Mode chat", async ({ page }, info) => {
  test.setTimeout(65_000);
  const provider = await localProvider((request, response, index) => {
    if (index === 0) complete(response, [tool("read", "read-readme", { path: "README.md" })]);
    else {
      const observed = JSON.stringify(toolResult(request, "read-readme"));
      complete(response, observed?.includes(readMarker) ? readMarker : "READ TOOL DID NOT RETURN THE FIXTURE FILE");
    }
  });
  let fixture: Fixture | undefined;
  try {
    fixture = await createRelS3Fixture({ offline: false, seed: async ({ workspace, agent }) => {
      // Explicit localhost discovery remains enabled while startup catalog refresh stays offline.
      await seedModel(agent, provider.baseUrl, { offline: true });
      await writeFile(join(workspace, "README.md"), `${readMarker}\n`);
    } });
    await fixture.openPage(page);
    await expect(page.getByRole("heading", { name: "Welcome to Kiana" })).toBeVisible();
    await page.getByRole("button", { name: "Configure models" }).click();
    const models = page.getByRole("dialog", { name: "Models & Providers" });
    await expect(models).toBeVisible();
    await expect(models.getByRole("combobox", { name: "Provider", exact: true })).toHaveValue(providerId);
    await expect(models.getByRole("textbox", { name: "API base URL" })).toHaveValue(provider.baseUrl);
    await expect(models.getByRole("combobox", { name: "Model", exact: true })).toHaveValue(modelId);
    const initialDiscoveries = provider.discoveries;
    await models.getByRole("button", { name: "Refresh /v1/models", exact: true }).click();
    await expect(models.getByText("Remote models refreshed.", { exact: true })).toBeVisible({ timeout: 12_000 });
    expect(provider.discoveries).toBeGreaterThan(initialDiscoveries);
    await capture(page, info, "journey-1-inline-model-setup");
    await models.getByRole("button", { name: "Dismiss", exact: true }).click();
    const started = performance.now();
    await fixture.openSpace(page);
    await expect(page.getByRole("combobox", { name: "Operating mode" })).toHaveValue("agent");
    const snapshot = await fixture.rpc("foreground.snapshot", {});
    expect(snapshot).toMatchObject({ result: { focus: { resolution: "none" }, work_views: [] } });
    const prompt = "Read README.md using the workspace read tool and give me its first sentence.";
    const sent = await submitPrompt(page, prompt);
    expect(sent).toMatchObject({ text: prompt, expected_focus_epoch: 0 });
    const history = page.getByRole("log", { name: "Conversation history" });
    await expect(history.getByText(prompt, { exact: true })).toBeVisible();
    const answer = history.locator('article[data-role="assistant"] .live-chat-markdown').getByText(readMarker, { exact: true });
    await expect(answer).toBeVisible({ timeout: 30_000 });
    const elapsedMs = Math.round(performance.now() - started);
    expect(elapsedMs).toBeLessThan(30_000);
    expect(provider.calls[0]).toMatchObject({ model: modelId });
    expect(JSON.stringify(toolResult(provider.calls[1], "read-readme"))).toContain(readMarker);
    await expect(page.getByRole("textbox", { name: "Message", exact: true })).toHaveValue("");
    await info.attach("journey-1-chat-evidence", {
      body: JSON.stringify({ elapsedMs, provider: providerId, model: modelId, epoch: sent.expected_focus_epoch, reply: readMarker }),
      contentType: "application/json",
    });
    await capture(page, info, "journey-1-work-free-chat");
  } catch (error) {
    await retainFailure(page, info);
    throw error;
  } finally {
    await Promise.all([fixture?.dispose(), provider.close()]);
  }
});

test("REL-S3 Journey 1 chat uses the selected folder when it differs from the host startup folder", async ({ page }, info) => {
  test.setTimeout(40_000);
  const alternateMarker = "REL-S3 READ FROM THE NEWLY SELECTED FOLDER";
  const startupMarker = "REL-S3 READ FROM THE HOST STARTUP FOLDER";
  const provider = await localProvider((request, response, index) => {
    if (index === 0) complete(response, [tool("read", "read-relative-folder", { path: "marker.txt" })]);
    else {
      const read = JSON.stringify(toolResult(request, "read-relative-folder")) ?? "";
      if (read.includes(alternateMarker)) complete(response, alternateMarker);
      else if (read.includes(startupMarker)) complete(response, startupMarker);
      else complete(response, "The read tool did not return either folder marker.");
    }
  });
  let fixture: Fixture | undefined;
  try {
    fixture = await createRelS3Fixture({ seed: async ({ workspace, directory, agent }) => {
      const alternate = join(directory, "alternate-project");
      await mkdir(alternate);
      await Promise.all([
        seedModel(agent, provider.baseUrl),
        writeFile(join(agent, "trust.json"), JSON.stringify({ [workspace]: true, [alternate]: true })),
        writeFile(join(workspace, "marker.txt"), `${startupMarker}\n`),
        writeFile(join(alternate, "marker.txt"), `${alternateMarker}\n`),
      ]);
    } });
    const alternate = join(fixture.directory, "alternate-project");
    await fixture.openPage(page, { selectedPath: alternate });
    await fixture.openSpace(page, alternate);
    await openFile(page, "marker.txt");
    const editor = page.locator(".monaco-editor:visible .view-lines");
    await expect(editor).toContainText(alternateMarker);
    await expect(editor).not.toContainText(startupMarker);
    await expect(page.getByRole("combobox", { name: "Operating mode" })).toHaveValue("agent");

    const sentPrompt = "Use the read tool to read marker.txt and return its exact contents.";
    const attempts: unknown[] = [];
    page.on("request", request => {
      if (new URL(request.url()).pathname === "/rpc" && request.method() === "POST"
        && request.postDataJSON()?.method === "session.prompt") attempts.push(request.postDataJSON().params);
    });
    await page.getByRole("textbox", { name: "Message", exact: true }).fill(sentPrompt);
    await page.getByRole("button", { name: "Send message", exact: true }).click();
    const chat = page.getByRole("region", { name: "Chat", exact: true });
    const result = chat.locator('article[data-role="assistant"] .live-chat-markdown');
    const error = chat.getByRole("alert");
    await expect(result.or(error).first()).toBeVisible({ timeout: 20_000 });
    await info.attach("journey-1-selected-folder-chat-evidence", {
      body: JSON.stringify({
        browserPromptRequests: attempts.length, providerRequests: provider.calls.length,
        chatAlert: await error.textContent({ timeout: 300 }).catch(() => undefined),
      }),
      contentType: "application/json",
    });
    // A selected folder must determine the actual model tool's workspace as well as the file tree.
    await expect(result.getByText(alternateMarker, { exact: true })).toBeVisible({ timeout: 1_500 });
    await expect(result.getByText(startupMarker, { exact: true })).toHaveCount(0);
    expect(attempts).toHaveLength(1);
    expect(provider.calls).toHaveLength(2);
    expect(JSON.stringify(toolResult(provider.calls[1], "read-relative-folder"))).toContain(alternateMarker);
  } catch (error) {
    await retainFailure(page, info);
    throw error;
  } finally {
    await Promise.all([fixture?.dispose(), provider.close()]);
  }
});

test("REL-S3 Journey 2 projects a real execution fold and sends decision-anchored steering", async ({ page }, info) => {
  test.setTimeout(85_000);
  const steering = "Use an adapter and preserve the public interface.";
  let held: ServerResponse | undefined;
  const provider = await localProvider((_request, response, index) => {
    if (index === 0) complete(response, readNames.map((path, i) => tool("read", `read-${i}`, { path })));
    else if (index === 1) held = response;
    else if (index === 2) complete(response, writeNames.map((path, i) => tool("write", `write-${i}`, { path, content: `${path}\n` })));
    else complete(response, "The requested three files are written and ready for verification.");
  });
  let fixture: Fixture | undefined;
  try {
    fixture = await createRelS3Fixture({ seed: async ({ workspace, agent }) => {
      await seedModel(agent, provider.baseUrl, { steeringMode: "all", permissions: { mode: "default", rules: [
        { tool: "read", decision: "allow" }, { tool: "write", decision: "allow" },
      ] } });
      await Promise.all(readNames.map((path, i) => writeFile(join(workspace, path), `read-input-${i + 1}\n`)));
    } });
    const decisions: { decision_id: string; summary: string; evidence_refs: unknown[] }[] = [];
    page.on("websocket", socket => {
      if (new URL(socket.url()).pathname !== "/events") return;
      socket.on("framereceived", frame => {
        const event = JSON.parse(frame.payload.toString());
        if (event.type === "cockpit.decision") decisions.push(event);
      });
    });
    await fixture.openPage(page);
    await fixture.openSpace(page);
    const cockpit = page.getByRole("button", { name: "Agent Cockpit", exact: true });
    const execution = page.locator('[data-cockpit="execution"]:visible');
    if (await execution.count() === 0) await cockpit.click();
    const sent = await submitPrompt(page, "Review the ten evidence files and write three outputs based on those results.");
    await expect.poll(() => provider.calls.length, { timeout: 16_000 }).toBe(2);
    for (const [i, path] of readNames.entries()) {
      expect(JSON.stringify(toolResult(provider.calls[1], `read-${i}`)), path).toContain(`read-input-${i + 1}`);
    }
    const pulse = page.getByRole("region", { name: "Mission pulse" });
    await expect(pulse.locator("[data-status]")).toHaveAttribute("data-status", "executing");
    const fold = execution.locator("details.cockpit-exploration").filter({ hasText: /10 reads/ });
    await expect(fold).toHaveCount(1);
    await expect(fold.locator("summary")).toBeVisible();
    await expect(fold.locator("ol")).toBeHidden();
    const summaryLines = await fold.locator("summary").evaluate(element => {
      const rect = element.getBoundingClientRect();
      const lineHeight = Number.parseFloat(getComputedStyle(element).lineHeight);
      return Math.ceil(rect.height / lineHeight);
    });
    expect(summaryLines).toBeLessThanOrEqual(3);
    await fold.locator("summary").click();
    await expect(fold.locator("ol > li")).toHaveCount(10);
    await fold.locator("summary").click();

    // Use the real editor's file-range steer during the live run to obtain a DecisionCard from the daemon.
    await openFile(page, readNames[0]);
    const editor = page.locator(".monaco-editor:visible");
    await expect(editor).toHaveCount(1);
    await editor.locator(".view-lines").click();
    await page.keyboard.press("Control+Home");
    await page.keyboard.press("Shift+End");
    await page.getByRole("button", { name: "Review note", exact: true }).click();
    await page.locator(".editor-cooperation textarea").fill("Consider the first on-disk input before editing.");
    const fileSteer = rpcResponse(page, "steer");
    await page.locator(".editor-cooperation").getByRole("button", { name: "Send to Kiana" }).click();
    const anchor = { kind: "file_range", path: readNames[0], start_line: 1, end_line: 1 };
    expect(await (await fileSteer).json()).toMatchObject({ result: { accepted: true, queued: true, anchors: [anchor] } });
    const card = page.locator('.cockpit-decision:visible').filter({ hasText: "User steering instruction queued" }).first();
    await expect(card).toBeVisible();
    await expect.poll(() => decisions.length).toBeGreaterThan(0);
    const id = decisions[0].decision_id;
    await card.getByRole("button", { name: "Steer", exact: true }).click();
    await card.getByRole("textbox", { name: "Steering note" }).fill(steering);
    const pendingSteer = rpcResponse(page, "steer");
    await card.getByRole("button", { name: "Send note", exact: true }).click();
    const steeringReply = await pendingSteer;
    expect(steeringReply.request().postDataJSON().params).toEqual({
      session_id: sent.session_id, text: steering, anchors: [{ kind: "decision", decision_id: id }],
    });
    expect(await steeringReply.json()).toMatchObject({ result: { accepted: true, queued: true, anchors: [{ kind: "decision", decision_id: id }] } });
    await expect(card.getByText(steering, { exact: true })).toBeVisible();
    const returnedAt = performance.now();
    await page.getByRole("tab", { name: "Diff", exact: true }).click();
    await page.getByRole("tab", { name: "Code", exact: true }).click();
    await expect(fold.locator("summary")).toBeVisible();
    await expect(card).toBeVisible();
    const cockpitReturnMs = Math.round(performance.now() - returnedAt);
    expect(cockpitReturnMs).toBeLessThan(10_000);
    await capture(page, info, "journey-2-live-pulse-execution-decision");

    // The pulse must report current phase progress and the decision must show its evidence.
    await expect.soft(pulse).toContainText(/Step \d+\/\d+/, { timeout: 2_000 });
    await expect.soft(card.getByRole("list", { name: "Evidence references" })).toBeVisible({ timeout: 2_000 });

    expect(held, "The second real provider request remains open during steering").toBeDefined();
    complete(held!, [tool("read", "read-steer-boundary", { path: readNames[0] })]);
    await expect.poll(() => provider.calls.length, { timeout: 18_000 }).toBeGreaterThanOrEqual(4);
    const nextPrompt = provider.calls[2].messages.filter(message => message.role === "user");
    expect(JSON.stringify(nextPrompt)).toContain(steering);
    expect(JSON.stringify(nextPrompt)).toContain(id);
    for (const path of writeNames) {
      await expect.poll(() => readFile(join(fixture!.workspace, path), "utf8").catch(() => undefined)).toBe(`${path}\n`);
    }
    await expect(execution.getByRole("heading", { name: "Edit workspace" })).toBeVisible();
    await info.attach("journey-2-steering-evidence", {
      body: JSON.stringify({ cockpitReturnMs, summaryLines, completedReads: readNames.length, changedFiles: writeNames, decisionId: id,
        nextProviderRequestContainsNoteAndDecisionAnchor: true }), contentType: "application/json",
    });

    if (info.errors.length) await retainFailure(page, info);
  } catch (error) {
    await retainFailure(page, info);
    throw error;
  } finally {
    await Promise.all([fixture?.dispose(), provider.close()]);
  }
});

test("REL-S3 Journey 3 opens Monaco splits, uses shared Rust LSP and protects a stale ETag", async ({ page }, info) => {
  test.setTimeout(105_000);
  const original = "mod libcode;\nfn main() {\n    libcode::rel_s3_destination();\n    let _: u32 = \"rel-s3-diagnostic\";\n}\n";
  const destination = "pub fn rel_s3_destination() {}\n";
  const draft = "// rel-s3-local-draft";
  const external = `// other live writer\n${original}`;
  const analyzer = process.env.KIANA_REL_S3_RUST_ANALYZER
    ?? execFileSync("rustup", ["which", "rust-analyzer"], { encoding: "utf8" }).trim();
  const fixture = await createRelS3Fixture({ seed: async ({ workspace, agent, directory }) => {
    const launcher = join(directory, "rust-analyzer-launcher.sh");
    await Promise.all([
      writeFile(join(workspace, "main.rs"), original),
      writeFile(join(workspace, "libcode.rs"), destination),
      writeFile(join(workspace, "rust-project.json"), JSON.stringify({ crates: [{
        root_module: "main.rs", edition: "2021", deps: [], cfg: [], env: {}, is_workspace_member: true,
      }] })),
      writeFile(launcher, "printf '%s\\n' \"$$\" >> \"$KIANA_REL_S3_LSP_STARTS\"\nexec \"$KIANA_REL_S3_RUST_ANALYZER\"\n"),
      writeFile(join(agent, "settings.json"), JSON.stringify({ tools: { lsp: { servers: { "rust-analyzer": {
        command: "/bin/sh", args: [launcher], fileExtensions: ["rs"], rootMarkers: ["rust-project.json"],
        env: { KIANA_REL_S3_LSP_STARTS: join(directory, "rust-analyzer-pids"), KIANA_REL_S3_RUST_ANALYZER: analyzer },
      } } } } })),
    ]);
  } });
  try {
    await fixture.openPage(page);
    const space = await fixture.openSpace(page);
    await openFile(page, "main.rs");
    const monaco = page.locator(".monaco-editor:visible");
    await expect(monaco).toHaveCount(1);
    await page.getByRole("button", { name: "Split right", exact: true }).click();
    await expect(monaco).toHaveCount(2);
    await expect(fileTab(page, "main.rs")).toHaveCount(2);
    await capture(page, info, "journey-3-monaco-split");

    await test.step("Shift×2 file search over the live workspace", async () => {
      const dialog = await launchSearch(page, "Files", "libcode.rs");
      await dialog.getByRole("option", { name: /libcode\.rs/ }).click();
      await expect(fileTab(page, "libcode.rs")).toBeVisible();
      await expect(monaco).toHaveCount(2);
    });

    await test.step("F12 jumps to the real Rust definition and Search Everywhere finds the workspace symbol", async () => {
      const group = page.locator('.editor-group[data-focused="true"]');
      await group.getByRole("tab", { name: "main.rs" }).click();
      const source = group.locator(".monaco-editor:visible");
      await source.locator(".view-lines").click();
      await page.keyboard.press("Control+Home");
      await page.keyboard.press("ArrowDown");
      await page.keyboard.press("ArrowDown");
      for (let i = 0; i < 16; i++) await page.keyboard.press("ArrowRight");
      await expect.poll(async () => {
        await page.keyboard.press("F12");
        return group.getByRole("tab", { name: "libcode.rs" }).getAttribute("aria-selected");
      }, { timeout: 22_000, intervals: [400, 800, 1200] }).toBe("true");
      const symbols = await launchSearch(page, "Symbols", "rel_s3_destination");
      await expect(symbols.getByRole("option", { name: /rel_s3_destination/ })).toBeVisible({ timeout: 15_000 });
      await capture(page, info, "journey-3-real-rust-symbol-search");
      await page.keyboard.press("Escape");
      const launches = (await readFile(join(fixture.directory, "rust-analyzer-pids"), "utf8")).trim().split("\n");
      expect(launches).toHaveLength(1);
      expect(Number(launches[0])).toBeGreaterThan(0);
      await info.attach("journey-3-language-server-launches", { body: JSON.stringify(launches), contentType: "application/json" });
    }).catch(async error => {
      await page.keyboard.press("Escape");
      expect.soft(error, "Real Rust definition, workspace symbol search and single language-server process").toBeUndefined();
    });

    await test.step("Alt+7 opens Structure on the active Rust file", async () => {
      await openFile(page, "libcode.rs");
      await page.keyboard.press("Alt+7");
      const structure = page.getByRole("region", { name: "Structure", exact: true }).filter({ visible: true });
      await expect.soft(structure.last().getByRole("button", { name: "rel_s3_destination", exact: true })).toBeVisible({ timeout: 5_000 });
      await page.locator("nav").getByRole("button", { name: "Project files", exact: true }).click();
    });

    await test.step("External write wins the stale CAS without discarding the Monaco draft", async () => {
      await openFile(page, "main.rs");
      const activeGroup = page.locator('.editor-group[data-focused="true"]');
      const editor = activeGroup.locator(".monaco-editor:visible");
      await editor.locator(".view-lines").click();
      await page.keyboard.press("Control+Home");
      await page.keyboard.insertText(`${draft}\n`);
      await expect(activeGroup.getByRole("button", { name: "Save file" })).toBeEnabled();
      const base = await (await fileWire(fixture, space.space_id, "main.rs")).json();
      expect(base).toMatchObject({ content: original, etag: expect.stringMatching(/^sha256:/) });
      const changed = await fileWire(fixture, space.space_id, "main.rs", { content: external, expected_etag: base.etag });
      expect(changed.status).toBe(200);
      const stale = await fileWire(fixture, space.space_id, "main.rs", { content: "must not overwrite", expected_etag: base.etag });
      expect(stale.status).toBe(409);
      expect(await stale.json()).toMatchObject({ code: "E_ETAG_CONFLICT" });
      await expect(activeGroup.getByText("The file changed on disk. Your draft is preserved.")).toBeVisible();
      await expect(editor.locator(".view-lines")).toContainText(draft);
      await expect(activeGroup.getByRole("button", { name: "Save file" })).toBeDisabled();
      expect(await readFile(join(fixture.workspace, "main.rs"), "utf8")).toBe(external);
      await capture(page, info, "journey-3-etag-conflict");
      await activeGroup.getByRole("button", { name: "Keep draft", exact: true }).click();
      await activeGroup.getByRole("button", { name: "Save file", exact: true }).click();
      await expect.poll(() => readFile(join(fixture.workspace, "main.rs"), "utf8")).toBe(`${draft}\n${original}`);
    });

    await test.step("Alt+6 opens Problems and displays the real type error", async () => {
      await page.keyboard.press("Alt+6");
      const problems = page.getByRole("region", { name: "Problems & Verification" }).filter({ visible: true });
      await expect(problems.last()).toBeVisible();
      await expect.soft(problems.last().getByRole("button", { name: /expected.*u32.*found|mismatched types/i })).toBeVisible({ timeout: 4_000 });
      await capture(page, info, "journey-3-problems");
    });
    if (info.errors.length) await retainFailure(page, info);
  } catch (error) {
    await retainFailure(page, info);
    throw error;
  } finally {
    await fixture.dispose();
  }
});
