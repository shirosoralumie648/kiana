import { mkdir, readFile, writeFile } from "node:fs/promises";
import { join } from "node:path";
import { expect, test } from "@playwright/test";
import type { Page, TestInfo } from "@playwright/test";
import { createRelS3Fixture } from "./rel-s3-fixture.ts";

type FeedFrame = { type: string; seq: number; path?: string };
const file = "review.txt";
const original = "Review this real Git hunk.\n";

async function screenshot(page: Page, testInfo: TestInfo, name: string) {
  const path = testInfo.outputPath(`${name}.png`);
  await page.screenshot({ path, animations: "disabled" });
  await testInfo.attach(name, { path, contentType: "image/png" });
}

test("UI-08 keeps Monaco and Diff comments read-only after SIGKILL, then restores writes", async ({ page }, testInfo) => {
  test.setTimeout(60_000);
  const fixture = await createRelS3Fixture({ seed: async ({ workspace }) => {
    await Promise.all([
      mkdir(join(workspace, ".git", "objects"), { recursive: true }),
      mkdir(join(workspace, ".git", "refs", "heads"), { recursive: true }),
    ]);
    await Promise.all([
      writeFile(join(workspace, ".git", "HEAD"), "ref: refs/heads/fixture\n"),
      writeFile(join(workspace, ".git", "config"), "[core]\n\trepositoryformatversion = 0\n\tbare = false\n"),
      writeFile(join(workspace, file), original),
    ]);
  } });
  const pageErrors: string[] = [];
  page.on("pageerror", error => pageErrors.push(error.message));
  try {
    await fixture.openPage(page);
    await fixture.openSpace(page);
    const diffTab = page.getByRole("tab", { name: "Diff", exact: true });
    const codeTab = page.getByRole("tab", { name: "Code", exact: true });
    const changes = page.getByRole("region", { name: "Local Changes", exact: true }).filter({ visible: true });
    const comment = "Keep this comment on the original hunk after the crash.";
    await diffTab.click();
    await expect(changes.locator(".session-diff-preview").getByText(original.trim(), { exact: true })).toBeVisible();
    await changes.getByRole("button", { name: "Comment on line…" }).click();
    await changes.getByRole("textbox", { name: "Comment", exact: true }).fill(comment);
    await changes.getByRole("button", { name: "Add comment", exact: true }).click();
    const reviewNote = changes.getByText(comment, { exact: true });
    const sendNote = changes.getByRole("button", { name: "Send 1 comment to Agent" });
    await expect(reviewNote).toBeVisible();
    await expect(sendNote).toBeEnabled();

    await codeTab.click();
    await page.locator(".live-file-tree").getByRole("button", { name: file, exact: true }).click();
    const editor = page.getByRole("region", { name: "Code editor" }).locator(".monaco-editor").first();
    await expect(editor).toBeVisible({ timeout: 20_000 });
    await editor.locator(".view-line").first().click();
    await page.keyboard.press("Control+Home");
    const prefix = "Unsaved browser draft. ";
    await page.keyboard.type(prefix);
    const line = editor.locator(".view-line").first();
    const fullText = (prefix + original.trim()).replaceAll(" ", "\u00a0");
    await expect(line).toHaveText(fullText);
    await expect(page.getByText("Unsaved changes", { exact: true })).toBeVisible();
    const save = page.getByRole("button", { name: "Save file" });
    await expect(save).toBeEnabled();

    await fixture.stopHost();
    const banner = page.locator(".cockpit-connection-notice");
    await expect(banner).toHaveText(/Disconnected.*Read-only.*Reconnecting/);
    await expect(codeTab).toBeVisible();
    await expect(editor).toBeVisible();
    await expect(save).toBeDisabled();
    await editor.locator(".view-line").first().click();
    await page.keyboard.type("MUST NOT EDIT OFFLINE");
    await expect(line).toHaveText(fullText);
    expect(await readFile(join(fixture.workspace, file), "utf8")).toBe(original);
    await screenshot(page, testInfo, "ui-08-offline-draft");

    await diffTab.click();
    await expect(reviewNote).toBeVisible();
    await expect(sendNote).toBeDisabled();
    await expect(changes.getByRole("button", { name: "Refresh", exact: true })).toBeDisabled();
    await screenshot(page, testInfo, "ui-08-offline-comment");

    await fixture.restartHost();
    await expect(banner).toHaveCount(0, { timeout: 20_000 });
    await expect(reviewNote).toBeVisible();
    await expect(sendNote).toBeEnabled();
    await codeTab.click();
    await expect(line).toHaveText(fullText);
    await expect(save).toBeEnabled();
    await save.click();
    await expect.poll(() => readFile(join(fixture.workspace, file), "utf8")).toBe(prefix + original);
    expect(pageErrors).toEqual([]);
    await screenshot(page, testInfo, "ui-08-restored-writes");
  } catch (error) {
    await screenshot(page, testInfo, "ui-08-retention-failure").catch(() => {});
    throw error;
  } finally {
    await fixture.dispose();
  }
});

test("UI-08 reuses last_seq and replays a missed real event across SIGKILL", async ({ page }, testInfo) => {
  test.setTimeout(45_000);
  const fixture = await createRelS3Fixture();
  const received: FeedFrame[] = [];
  const dropped: FeedFrame[] = [];
  const cursors: (number | null)[] = [];
  const missedPath = "missed-before-crash";
  let interruptNextEvent = true;
  try {
    await page.routeWebSocket(url => url.pathname === "/events", socket => {
      const url = new URL(socket.url());
      const from = url.searchParams.get("from_seq");
      cursors.push(from === null ? null : Number(from));
      const hostSocket = socket.connectToServer();
      hostSocket.onMessage(message => {
        const frame = JSON.parse(message.toString()) as FeedFrame;
        if (interruptNextEvent && frame.path === missedPath) {
          dropped.push(frame);
          return;
        }
        received.push(frame);
        socket.send(message);
      });
    });
    await fixture.openPage(page);
    const { space_id: id } = await fixture.openSpace(page);
    const mkdir = (path: string) => fixture.request(`/api/v1/spaces/${encodeURIComponent(id)}/file-ops`, {
      method: "POST", body: JSON.stringify({ op: "mkdir", path }),
    });
    const cursorPath = "last-delivered-before-crash";
    expect((await mkdir(cursorPath)).ok).toBe(true);
    await expect.poll(() => received.find(frame => frame.path === cursorPath)?.seq ?? 0).toBeGreaterThan(0);
    const watermark = received.find(frame => frame.path === cursorPath)!.seq;
    const pulse = page.locator('[data-cockpit="mission"]');
    await expect(pulse.locator("[data-sequence]")).toHaveAttribute("data-sequence", String(watermark));
    expect((await mkdir(missedPath)).ok).toBe(true);
    await expect.poll(() => dropped.length).toBe(1);
    expect(dropped[0]).toMatchObject({ type: "workspace.fs_changed", path: missedPath, seq: watermark + 1 });
    await expect(pulse.locator("[data-sequence]")).toHaveAttribute("data-sequence", String(watermark));
    const previous = cursors.length;

    await fixture.stopHost();
    const banner = pulse.locator(".cockpit-connection-notice");
    await expect(banner).toBeVisible();
    interruptNextEvent = false;
    await fixture.restartHost();
    await expect(banner).toHaveCount(0, { timeout: 20_000 });
    await expect.poll(() => cursors.length).toBeGreaterThan(previous);
    const recovered = received.filter(frame => frame.path === missedPath);
    await testInfo.attach("ui-08-replay-watermarks", {
      body: JSON.stringify({ lastDelivered: watermark, missed: dropped[0].seq, reconnectFrom: cursors.slice(previous),
        reconnectedWatermark: received.filter(frame => frame.type === "server.connected").at(-1)?.seq,
        recovered: recovered.map(frame => frame.seq) }, null, 2),
      contentType: "application/json",
    });
    await screenshot(page, testInfo, "ui-08-after-restart-watermark");
    expect.soft(cursors.slice(previous), "renderer must request the last applied sequence").toContain(watermark);
    await expect.poll(() => received.filter(frame => frame.path === missedPath), { timeout: 3_000 }).toEqual([dropped[0]]);
  } finally {
    await fixture.dispose();
  }
});
