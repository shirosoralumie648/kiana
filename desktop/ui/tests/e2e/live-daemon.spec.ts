import { existsSync } from "node:fs";
import { readFile } from "node:fs/promises";
import { join } from "node:path";
import { expect, test } from "@playwright/test";
import type { Page } from "@playwright/test";
import type { KianaDaemonClient } from "../../src/api/kianaClient.ts";
import { createLiveFixture, stagedHost } from "./liveDaemonFixture.ts";

type Client = KianaDaemonClient;
const clientModule = "/src/api/kianaClient.ts";
const marker = "kiana-live-terminal-marker";

function terminalLines(output: string): string[] {
  return output.replace(/\x1b\[[0-?]*[ -/]*[@-~]/g, "").split(/\r?\n/).map(line => line.trim());
}

async function openFolder(page: Page, path: string) {
  await page.getByRole("button", { name: /^open (local )?folder$/i }).first().click();
  const dialog = page.getByRole("dialog");
  await dialog.getByRole("textbox", { name: "Folder path" }).fill(path);
  await dialog.getByRole("button", { name: /^open folder$/i }).click();
  await expect(page.getByRole("tab", { name: "Code" })).toBeVisible();
}

test.describe("staged local HTTP daemon", () => {
  test.skip(!existsSync(stagedHost), "The staged kiana-host executable is required");
  let fixture: Awaited<ReturnType<typeof createLiveFixture>>;
  test.beforeEach(async () => { fixture = await createLiveFixture(); });
  test.afterEach(async () => { await fixture?.dispose(); });

  test("browser client opens Space, handles a stale ETag, streams changes and speaks PTY frames", async ({ page }) => {
    await page.goto(`${fixture.origin}/__live_client`);
    const sessionSubscription = page.waitForResponse(response => new URL(response.url()).searchParams.get("stream") === "1"
      && response.request().method() === "POST" && response.request().postDataJSON().method === "sessions.subscribe");
    const result = await page.evaluate(async ({ clientModule, project, fixtureFile, marker }) => {
      const { KianaDaemonClient } = await import(clientModule) as typeof import("../../src/api/kianaClient.ts");
      const client = new KianaDaemonClient();
      type Hooks = Parameters<Client["start"]>[0];
      type Event = Parameters<Hooks["onEvent"]>[0];
      function deferred<T>() {
        let resolve!: (value: T) => void;
        let reject!: (reason: unknown) => void;
        const promise = new Promise<T>((accept, deny) => { resolve = accept; reject = deny; });
        return { promise, resolve, reject };
      }
      const online = deferred<void>();
      const change = deferred<Event>();
      const stop = client.start({
        onStatus: status => { if (status === "online") online.resolve(); },
        onSnapshot() {},
        onSessionEvent() {},
        onEvent: event => { if (event.type === "workspace.fs_changed") change.resolve(event); },
      });
      try {
        await online.promise;
        const healthy = await client.health();
        const spaces = await client.listSpaces();
        const space = await client.openSpace(project);
        const id = space.space_id;
        const tree = await client.tree(id, { depth: 2 });
        const original = await client.readFile(id, fixtureFile);
        const saved = await client.writeFile(id, {
          path: fixtureFile, content: "Updated over live HTTP.\n", expected_etag: original.etag,
        });
        const conflict = await client.writeFile(id, {
          path: fixtureFile, content: "Stale overwrite\n", expected_etag: original.etag,
        }).then(() => "unexpected success", error => (error as { code: string }).code);
        const changed = await change.promise;
        await client.fileOp(id, { op: "mkdir", path: "generated" });
        await client.fileOp(id, { op: "create", path: "generated/output.txt" });
        await client.fileOp(id, { op: "rename", path: "generated/output.txt", to_path: "generated/renamed.txt" });
        const renamed = await client.readFile(id, "generated/renamed.txt");
        await client.fileOp(id, { op: "delete", path: "generated" });
        const status = await client.gitStatus(id);
        const diff = await client.gitDiff(id, { scope: "worktree", group: "logical" });
        const snapshot = await client.snapshot();
        const anchors = [
          { kind: "file_range", path: fixtureFile, start_line: 1, end_line: 1 },
          { kind: "decision", decision_id: "fixture-decision" },
        ];
        const steer = await client.rpc("steer", { session_id: snapshot.session_id, text: "Review line one", anchors });
        const approvalError = await client.rpc("approval.decide", {
          approval_id: "missing-approval", decision_seq: 1, decision: "deny", reason: "Try the safe option",
        }).then(() => "unexpected success", error => (error as { code: string }).code);
        const terminal = await client.createTerminal(id, { kind: "shell", cols: 80, rows: 24 });
        const socket = await client.terminalSocket(id, terminal.terminal_id);
        const terminalResult = deferred<{ output: string; control: unknown }>();
        let output = "";
        const decoder = new TextDecoder();
        socket.addEventListener("message", event => {
          if (typeof event.data === "string") {
            terminalResult.resolve({ output: output + decoder.decode(), control: JSON.parse(event.data) });
          } else {
            output += decoder.decode(event.data as ArrayBuffer, { stream: true });
          }
        });
        socket.addEventListener("error", () => terminalResult.reject(new Error("PTY WebSocket failed")));
        const input = () => {
          socket.send(JSON.stringify({ type: "resize", cols: 99, rows: 33 }));
          socket.send(JSON.stringify({ type: "input", data: `printf '%s\\n' ${marker}; stty size; exit 7\n` }));
        };
        if (socket.readyState === WebSocket.OPEN) input();
        else socket.addEventListener("open", input, { once: true });
        const pty = await terminalResult.promise;
        socket.close();
        return { healthy, spaces, space, tree, original, saved, conflict, changed, renamed, status, diff,
          steer, anchors, approvalError, pty };
      } finally { stop(); }
    }, { clientModule, project: fixture.project, fixtureFile: fixture.fixtureFile, marker });

    expect((await sessionSubscription).headers()["content-type"]).toContain("text/event-stream");
    expect(result.healthy).toBe(true);
    expect(result.spaces).toEqual([expect.objectContaining({ root_path: fixture.workspace, trusted: true })]);
    expect(result.space).toMatchObject({ root_path: fixture.project, git_branch: "fixture", trusted: true });
    expect(JSON.stringify(result.tree)).toContain(fixture.fixtureFile);
    expect(result.original).toMatchObject({ content: fixture.fileContent, etag: expect.stringMatching(/^sha256:/) });
    expect(result.saved.etag).not.toBe(result.original.etag);
    expect(result.conflict).toBe("E_ETAG_CONFLICT");
    expect(result.changed).toMatchObject({ type: "workspace.fs_changed", space_id: result.space.space_id });
    expect(result.changed.seq).toBeGreaterThan(0);
    expect(result.renamed.content).toBe("");
    expect(result.status.changelists.flatMap(group => group.files)).toContainEqual(expect.objectContaining({ path: fixture.fixtureFile }));
    expect(result.diff.groups.flatMap(group => group.files)).toContainEqual(expect.objectContaining({
      path: fixture.fixtureFile,
      hunks: expect.arrayContaining([expect.objectContaining({})]),
    }));
    expect(result.steer).toMatchObject({ accepted: true, queued: true, anchors: result.anchors });
    expect(result.approvalError).toBe("E_NOT_FOUND");
    expect(terminalLines(result.pty.output)).toContain(marker);
    expect(result.pty.output).toContain("33 99");
    expect(result.pty.control).toEqual({ type: "exit", code: 7 });
  });

  test("native endpoint discovery calls Tauri and reaches the real daemon", async ({ page }) => {
    await page.addInitScript(endpoint => {
      const methods: string[] = [];
      Object.defineProperty(window, "__kianaNativeMethods", { value: methods });
      Object.defineProperty(window, "__TAURI_INTERNALS__", { value: {
        async invoke(method: string) {
          methods.push(method);
          if (method === "get_daemon_endpoint") return endpoint;
          throw new Error(`Unexpected native invocation: ${method}`);
        },
      } });
    }, fixture.endpoint);
    await page.goto(`${fixture.origin}/__live_client`);
    const result = await page.evaluate(async clientModule => {
      const { KianaDaemonClient } = await import(clientModule) as typeof import("../../src/api/kianaClient.ts");
      const client = new KianaDaemonClient();
      const health = await client.health();
      const spaces = await client.listSpaces();
      const methods = (window as Window & { __kianaNativeMethods?: string[] }).__kianaNativeMethods;
      return { health, spaces, methods };
    }, clientModule);
    expect(result.health).toBe(true);
    expect(result.methods).toContain("get_daemon_endpoint");
    expect(result.spaces).toContainEqual(expect.objectContaining({ root_path: fixture.workspace }));
  });

  test("opening the startup Space presents direct chat and preserves a prompt rejected on stale focus", async ({ page }) => {
    test.setTimeout(60_000);
    await page.goto(fixture.origin);
    await expect(page.getByRole("heading", { name: "Welcome to Kiana" })).toBeVisible();
    await page.getByRole("button", { name: "Configure models" }).click();
    const setup = page.getByRole("dialog", { name: "Models & Providers" });
    await expect(setup.getByPlaceholder("http://127.0.0.1:11434/v1")).toBeVisible();
    await setup.getByRole("button", { name: "Add provider", exact: true }).click();
    await expect(setup.getByRole("textbox", { name: "API base URL" })).toHaveValue("");
    await expect(setup.getByLabel("API key", { exact: true })).toHaveAttribute("type", "password");
    await setup.getByRole("button", { name: "Dismiss" }).click();
    await openFolder(page, fixture.workspace);
    const mode = page.getByRole("combobox", { name: "Operating mode" });
    await expect(mode).toHaveValue("agent");
    await mode.selectOption({ label: "Work Mode" });
    await expect(mode).toHaveValue("work");
    await mode.selectOption({ label: "Agent Mode" });
    await expect(page.getByText(/^Requested → effective effort:/)).toBeVisible();
    const message = page.getByRole("textbox", { name: "Message" });
    const prompt = "Explain what is in this folder.";
    await message.fill(prompt);
    // Epoch zero is the valid Work-free path. Exercise stale CAS using the real
    // daemon response and leave the new end-to-end Agent Mode journey unmodified.
    await page.route(`${fixture.endpoint.base_url}/rpc`, async route => {
      const frame = route.request().postDataJSON();
      if (frame?.method !== "session.prompt") return route.continue();
      expect(frame.params.expected_focus_epoch).toBe(0);
      frame.params.expected_focus_epoch = 99;
      await route.continue({ postData: JSON.stringify(frame) });
    });
    const pending = page.waitForResponse(response => {
      if (!response.url().endsWith("/rpc") || response.request().method() !== "POST") return false;
      return response.request().postDataJSON().method === "session.prompt";
    });
    await page.getByRole("button", { name: "Send message" }).click();
    const response = await pending;
    expect(await response.json()).toMatchObject({
      error: { code: "E_CONFLICT", data: { reason: "focus_epoch_mismatch" } },
    });
    await expect(message).toHaveValue(prompt);
    await expect(page.getByRole("alert")).toContainText("This daemon requires a Work focus");
    await expect(page.getByText("Choose or create Work")).toHaveCount(0);
  });

  test("Workbench renders real diff and PTY tabs and keeps an editor draft through host restart", async ({ page }) => {
    test.setTimeout(90_000);
    const failures: string[] = [];
    const feed: Array<{ type: string; seq: number }> = [];
    let output = "";
    page.on("pageerror", error => failures.push(error.message));
    page.on("websocket", socket => {
      const pathname = new URL(socket.url()).pathname;
      if (pathname === "/events") {
        socket.on("framereceived", frame => { feed.push(JSON.parse(frame.payload.toString())); });
      } else if (pathname.includes("/terminals/")) {
        socket.on("framereceived", frame => { output += frame.payload.toString(); });
      }
    });
    await page.goto(fixture.origin);
    const openResponse = page.waitForResponse(response => response.request().method() === "POST"
      && response.url() === `${fixture.endpoint.base_url}/api/v1/spaces/open`);
    await openFolder(page, fixture.project);
    const { space_id: id } = await (await openResponse).json() as { space_id: string };

    await page.getByRole("tab", { name: "Diff" }).click();
    const changes = page.getByRole("region", { name: "Local Changes", exact: true }).filter({ visible: true });
    const diffView = changes.getByRole("combobox", { name: "Diff view" });
    await expect(changes.locator(".session-diff-preview")).toBeVisible();
    await expect(changes.locator(".session-diff-preview").getByText(fixture.fileContent.trim(), { exact: true })).toBeVisible();
    await diffView.selectOption("split");

    await page.getByRole("button", { name: "Terminal", exact: true }).click();
    const newTerminal = page.getByRole("button", { name: "New terminal" });
    await newTerminal.click();
    await expect(page.getByRole("tab", { name: "Terminal 1", exact: true })).toBeVisible();
    await page.locator(".session-terminal canvas:visible").click();
    await page.keyboard.type(`echo ${marker}; exit 7`);
    await page.keyboard.press("Enter");
    await expect.poll(() => terminalLines(output)).toContain(marker);
    await expect.poll(() => output).toContain('"code":7');
    await newTerminal.click();
    await expect(page.getByRole("tab", { name: "Terminal 2", exact: true })).toBeVisible();
    await expect(page.getByRole("tab", { name: "Terminal 1", exact: true })).toBeVisible();
    await page.locator(".session-terminal canvas:visible").click();
    await page.keyboard.type("exit");
    await page.keyboard.press("Enter");
    await expect.poll(() => output).toContain('"code":0');

    const madeDirectory = await fetch(`${fixture.endpoint.base_url}/api/v1/spaces/${encodeURIComponent(id)}/file-ops`, {
      method: "POST",
      headers: { Authorization: `Bearer ${fixture.endpoint.token}`, "Content-Type": "application/json" },
      body: JSON.stringify({ op: "mkdir", path: "event-sequence" }),
    });
    expect(madeDirectory.ok).toBe(true);
    const changeSequence = () => feed.find(frame => frame.type === "workspace.fs_changed")?.seq ?? 0;
    await expect.poll(changeSequence).toBeGreaterThan(0);
    const pulse = page.locator('[data-cockpit="mission"]');
    await expect.poll(async () => Number(await pulse.locator("[data-sequence]").getAttribute("data-sequence")))
      .toBeGreaterThanOrEqual(changeSequence());

    await page.getByRole("tab", { name: "Code" }).click();
    await page.setViewportSize({ width: 1280, height: 720 });
    await page.locator(".live-file-tree").getByRole("button", { name: fixture.fixtureFile, exact: true }).click();
    const editor = page.getByRole("region", { name: "Code editor" }).locator(".monaco-editor").first();
    await expect(editor).toBeVisible({ timeout: 20_000 });
    await editor.locator(".view-line").first().click();
    await page.keyboard.press("Control+Home");
    const draft = "Preserved draft: ";
    await page.keyboard.type(draft);
    await expect(page.getByText("Unsaved changes", { exact: true })).toBeVisible();
    const renderedDraft = editor.locator(".view-lines");
    await expect(renderedDraft).toContainText(/Preserved\s+draft:/);
    const save = page.getByRole("button", { name: "Save file" });
    await expect(save).toBeEnabled();

    await fixture.stopHost();
    await expect(pulse.locator(".cockpit-connection-notice")).toBeVisible();
    await expect(page.locator('.cockpit-state[data-state="offline"]')).toHaveCount(1);
    await expect(save).toBeDisabled();
    await expect(renderedDraft).toContainText(/Preserved\s+draft:/);
    await page.getByRole("tab", { name: "Diff" }).click();
    await expect(diffView).toHaveValue("split");
    await expect(changes.getByRole("button", { name: "Refresh" })).toBeDisabled();

    const earlierConnections = feed.filter(frame => frame.type === "server.connected").length;
    const resnapshot = page.waitForResponse(response => response.ok() && response.url().endsWith("/rpc")
      && response.request().method() === "POST" && response.request().postDataJSON().method === "foreground.snapshot");
    await fixture.restartHost();
    await resnapshot;
    await expect(pulse.locator(".cockpit-connection-notice")).toHaveCount(0, { timeout: 15_000 });
    await expect.poll(() => feed.filter(frame => frame.type === "server.connected").length).toBeGreaterThan(earlierConnections);
    await expect(diffView).toHaveValue("split");
    await expect(changes.getByRole("button", { name: "Refresh" })).toBeEnabled();
    await page.getByRole("tab", { name: "Code" }).click();
    await expect(save).toBeEnabled();
    await save.click();
    await expect.poll(() => readFile(join(fixture.project, fixture.fixtureFile), "utf8")).toBe(draft + fixture.fileContent);
    expect(failures).toEqual([]);
  });
});
