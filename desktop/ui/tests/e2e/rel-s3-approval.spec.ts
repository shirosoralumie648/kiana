import { once } from "node:events";
import { stat, writeFile } from "node:fs/promises";
import { createServer } from "node:http";
import type { AddressInfo } from "node:net";
import { join } from "node:path";
import { expect, test } from "@playwright/test";
import { createRelS3Fixture } from "./rel-s3-fixture.ts";

test("REL-S3 production approval rejects a stale version and records denial without executing the command", async ({ page }, info) => {
  test.setTimeout(55_000);
  const providerId = "rel-s3-approval-provider";
  const modelId = "rel-s3-approval-model";
  const canary = "approval-write-canary.txt";
  const command = `printf approved > ${canary}`;
  const reason = "A review must not write this temporary canary.";
  const toolId = "rel-s3-approval-command";
  const completed = "The permission decision was processed.";
  const requests: { messages: { role: string; tool_call_id?: string; content?: unknown }[] }[] = [];
  const provider = createServer(async (request, response) => {
    if (request.method !== "POST" || request.url !== "/v1/chat/completions") {
      response.writeHead(404).end();
      return;
    }
    try {
      const chunks: Buffer[] = [];
      for await (const value of request) chunks.push(value);
      const count = requests.push(JSON.parse(Buffer.concat(chunks).toString("utf8")));
      const delta = count === 1 ? { role: "assistant", tool_calls: [{
        index: 0, id: toolId, type: "function",
        function: { name: "bash", arguments: JSON.stringify({ command }) },
      }] } : { role: "assistant", content: completed };
      const frames = [{ delta, finish_reason: null },
        { delta: {}, finish_reason: count === 1 ? "tool_calls" : "stop" }].map(choice => ({
        object: "chat.completion.chunk", id: "rel-s3-approval-test", created: 1, model: modelId,
        choices: [{ index: 0, ...choice }],
      }));
      response.writeHead(200, { "Content-Type": "text/event-stream" })
        .end(frames.map(frame => `data: ${JSON.stringify(frame)}\n\n`).join("") + "data: [DONE]\n\n");
    } catch {
      response.writeHead(400).end();
    }
  });
  provider.listen(0, "127.0.0.1");
  await once(provider, "listening");
  const baseUrl = `http://127.0.0.1:${(provider.address() as AddressInfo).port}/v1`;
  let fixture: Awaited<ReturnType<typeof createRelS3Fixture>> | undefined;
  try {
    fixture = await createRelS3Fixture({ seed: async ({ agent }) => {
      await writeFile(join(agent, "settings.json"), JSON.stringify({
        defaultProvider: providerId, defaultModel: modelId,
        permissions: { mode: "default", rules: [{ tool: "bash", decision: "ask" }] },
      }));
      await writeFile(join(agent, "models.json"), JSON.stringify({
        schemaVersion: 2, providers: { [providerId]: {
          baseUrl, api: "openai-completions", auth: { kind: "none" },
          models: { [modelId]: { mode: "define", contextWindow: 32768, maxOutputTokens: 1024 } },
        } },
      }));
    } });
    await fixture.openPage(page);
    await fixture.openSpace(page);
    const cockpit = page.getByRole("button", { name: "Agent Cockpit", exact: true });
    if (await page.locator('[data-cockpit="execution"]:visible').count() === 0) await cockpit.click();
    const detail = page.waitForResponse(response => {
      const request = response.request();
      return request.method() === "POST" && new URL(response.url()).pathname === "/rpc"
        && request.postDataJSON()?.method === "detail.read" && request.postDataJSON()?.params?.kind === "approval";
    }).catch(() => undefined);
    await page.getByRole("textbox", { name: "Message", exact: true }).fill("Ask to write the temporary approval canary.");
    await page.getByRole("button", { name: "Send message" }).click();
    const card = page.locator('[data-cockpit="approval"]:visible').filter({ hasText: "Decision version" });
    const deny = card.getByRole("button", { name: "Deny", exact: true });
    const toolResult = () => requests[1]?.messages.find(message => message.role === "tool" && message.tool_call_id === toolId);
    try {
      await expect(deny).toBeEnabled({ timeout: 18_000 });
    } catch (error) {
      await info.attach("pending approval diagnostic", {
        body: JSON.stringify({ providerRequests: requests.length, toolResult: toolResult() }, undefined, 2),
        contentType: "application/json",
      });
      const failureScreen = info.outputPath("approval-unavailable.png");
      await page.screenshot({ path: failureScreen, animations: "disabled", caret: "hide", timeout: 5_000 });
      await info.attach("approval unavailable in the real cockpit", { path: failureScreen, contentType: "image/png" });
      await expect(stat(join(fixture.workspace, canary))).rejects.toMatchObject({ code: "ENOENT" });
      throw error;
    }
    await expect(card.getByText(command, { exact: true })).toBeVisible();
    await expect(card.locator(".cockpit-marker")).toHaveText(/^(Low|Medium|High|Critical) risk$/);
    const response = await detail;
    expect(response, "approval coordinator returned the pending detail").toBeDefined();
    if (!response) throw new Error("Approval details were not read");
    const { id } = response.request().postDataJSON().params;
    const request = (await response.json()).result.view.data;
    expect(request).toMatchObject({ status: "Pending", decision_seq: expect.any(Number) });
    const mismatched = await fixture.request("/rpc", { method: "POST", body: JSON.stringify({
      v: 1, schema_version: 3, id: "rel-s3-mismatched-approval", method: "approval.decide", params: {
        approval_id: id, decision_seq: request.decision_seq + 1, decision: "deny",
        reason: "Different version must be rejected",
      },
    }) });
    expect(await mismatched.json()).toMatchObject({ error: { code: "E_CONFLICT" } });
    await expect(deny).toBeEnabled();
    const screen = info.outputPath("approval-before-denial.png");
    await page.screenshot({ path: screen, animations: "disabled", caret: "hide" });
    await info.attach("real approval before denial", { path: screen, contentType: "image/png" });
    await card.getByRole("textbox", { name: "Optional denial reason" }).fill(reason);
    const recorded = page.waitForResponse(response => {
      const request = response.request();
      return request.method() === "POST" && new URL(response.url()).pathname === "/rpc"
        && request.postDataJSON()?.method === "approval.decide";
    });
    await deny.click();
    const outcome = await recorded;
    expect(outcome.request().postDataJSON().params).toMatchObject({
      approval_id: id, decision_seq: request.decision_seq, decision: "deny", reason,
    });
    expect(await outcome.json()).toMatchObject({ result: { approval_id: id } });
    await expect(card.getByText("Decision recorded.", { exact: true })).toBeVisible();
    await expect(page.getByRole("log", { name: "Conversation history" }).getByText(completed, { exact: true })).toBeVisible();
    expect(JSON.stringify(toolResult())).toMatch(/denied|rejected/i);
    await expect(stat(join(fixture.workspace, canary))).rejects.toMatchObject({ code: "ENOENT" });
  } finally {
    try {
      await fixture?.dispose();
    } finally {
      const closed = once(provider, "close");
      provider.close();
      provider.closeAllConnections();
      await closed;
    }
  }
});
