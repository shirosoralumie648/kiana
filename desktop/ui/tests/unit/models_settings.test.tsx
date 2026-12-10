import { render } from "solid-js/web";
import { afterEach, expect, it, vi } from "vitest";
import { KianaDaemonClient } from "../../src/api/kianaClient.ts";
import type { ManagedModel, ModelsCatalog, ProviderPatch } from "../../src/api/models.ts";
import { ModelsSettings } from "../../src/ide/settings/ModelsSettings.tsx";
import { createTranslator } from "../../src/i18n/index.ts";

const gateway = "local-gateway";
const endpoint = "http://127.0.0.1:33443/v1";
const providerRoute = `/api/v1/providers/${gateway}`;
const model: ManagedModel = {
  provider: gateway, id: "loopback-model", displayName: "Loopback model", source: "discovered",
  modelType: "chat", configured: false, contextWindow: 65_536, maxOutputTokens: 4_096,
  thinking: { budgets: { high: 512 }, effectiveBudgets: { high: 512 } },
  costPerMillion: { input: 1, output: 2 }, extraBody: { stream_options: { include_usage: true } },
};

let dispose: (() => void) | undefined;

afterEach(() => {
  dispose?.();
  document.body.replaceChildren();
  vi.unstubAllGlobals();
});

function button(label: string, root: ParentNode = document): HTMLButtonElement {
  const element = Array.from(root.querySelectorAll("button")).find(item => item.textContent?.trim() === label);
  if (!element) throw new Error(`Missing button ${label}`);
  return element;
}

function control<T extends HTMLInputElement | HTMLSelectElement | HTMLTextAreaElement>(label: string, root: ParentNode = document): T {
  const element = Array.from(root.querySelectorAll("label"))
    .find(item => Array.from(item.childNodes).some(node => node.nodeType === Node.TEXT_NODE && node.textContent?.trim() === label))
    ?.querySelector<T>("input,select,textarea");
  if (!element) throw new Error(`Missing control ${label}`);
  return element;
}

function fill(element: HTMLInputElement | HTMLSelectElement | HTMLTextAreaElement, value: string) {
  element.value = value;
  element.dispatchEvent(new Event(element instanceof HTMLSelectElement ? "change" : "input", { bubbles: true }));
}

it("creates a provider, discovers a model, edits an incremental patch, and shows measured thinking", async () => {
  let catalog: ModelsCatalog = { providers: [], models: [], diagnostics: [] };
  const calls: { path: string; method: string; body?: unknown }[] = [];
  const secret = "gateway-secret-fixture";
  vi.stubGlobal("fetch", async (url: string, init: RequestInit) => {
    const path = new URL(url).pathname;
    const method = init.method!;
    const patch = init.body ? JSON.parse(String(init.body)) as ProviderPatch : undefined;
    calls.push({ path, method, body: patch });
    expect(new Headers(init.headers).get("authorization")).toBe("Bearer local-test-token");
    if (path === "/api/v1/models") return Response.json(catalog);
    if (method === "POST" && path === providerRoute) {
      catalog = { ...catalog, providers: [{ id: gateway, label: patch?.label, baseUrl: patch?.baseUrl,
        api: patch?.api, configured: true, hasCredential: !!patch?.apiKey, discoverModels: true }] };
      return Response.json(catalog);
    }
    if (path === `${providerRoute}/discover`) {
      catalog = { ...catalog, models: [model] };
      return Response.json({ fetched_at: 0, etag: null, offline: false, warnings: [] });
    }
    if (method === "PUT" && path === providerRoute) {
      const change = patch?.models?.[model.id];
      catalog = { ...catalog, models: change === null ? [model] : [{ ...model, source: "override", configured: true,
        thinking: change?.thinking, costPerMillion: { ...model.costPerMillion, ...change?.costPerMillion },
        extraBody: change?.extraBody }] };
      return Response.json(catalog);
    }
    if (path === "/api/v1/models/preflight") return Response.json({ ok: true, latency_ms: 18, requested_thinking: "max",
      effective_thinking: "high", clamped: true, budget_tokens: 900, warnings: ["Gateway limited effort"], error: null });
    if (method === "DELETE" && path === providerRoute) {
      catalog = { providers: [], models: [], diagnostics: [] };
      return Response.json(catalog);
    }
    return Response.json({ error: { code: "E_NOT_FOUND" } }, { status: 404 });
  });

  const client = new KianaDaemonClient({ endpoint: { base_url: "http://127.0.0.1:31888", token: "local-test-token" } });
  const { t } = createTranslator("en");
  dispose = render(() => <ModelsSettings t={(key, params) => t(key as Parameters<typeof t>[0], params)}
    client={client} connected />, document.body);
  await vi.waitFor(() => expect(control("Provider ID")).toBeDefined());
  fill(control("Provider ID"), gateway);
  fill(control("Display name"), "Local gateway");
  fill(control("API base URL"), endpoint);
  fill(control("API key"), secret);
  button("Save").click();
  await vi.waitFor(() => expect(control<HTMLInputElement>("New API key").value).toBe(""));
  expect(document.body.textContent).not.toContain(secret);
  expect(calls).toContainEqual({ path: providerRoute, method: "POST", body: {
    label: "Local gateway", api: "openai-completions", baseUrl: endpoint, apiKey: secret, discoverModels: true,
  } });

  button("Refresh /v1/models").click();
  await vi.waitFor(() => expect(document.body.textContent).toContain("Discovered"));
  expect(control<HTMLSelectElement>("Model").value).toBe(model.id);
  const editors = document.querySelectorAll("form");
  const modelEditor = editors[1];
  fill(control("high", modelEditor), "900");
  fill(control("Input", modelEditor), "3.5");
  fill(control("Additional request fields (JSON)", modelEditor), "[]");
  button("Save", modelEditor).click();
  expect(modelEditor.querySelector('[role="alert"]')?.textContent).toContain("valid JSON object");
  fill(control("Additional request fields (JSON)", modelEditor), '{"stream_options":{"include_usage":false}}');
  button("Save", modelEditor).click();
  await vi.waitFor(() => expect(document.body.textContent).toContain("Override"));
  expect(calls).toContainEqual({ path: providerRoute, method: "PUT", body: {
    models: { [model.id]: { mode: "override", thinking: { budgets: { high: 900 } },
      costPerMillion: { input: 3.5 }, extraBody: { stream_options: { include_usage: false } } } },
  } });

  fill(control<HTMLSelectElement>("Requested thinking"), "max");
  control<HTMLInputElement>("Test tool calling").click();
  button("Run preflight").click();
  await vi.waitFor(() => expect(document.querySelector('[role="status"]')?.textContent).toContain("max → high · 900 budget tokens"));
  expect(document.querySelector('[role="status"]')?.textContent).toContain("Gateway limited effort");
  expect(calls).toContainEqual({ path: "/api/v1/models/preflight", method: "POST",
    body: { provider: gateway, model: model.id, requested_thinking: "max", check_tools: true } });

  button("Remove model configuration").click();
  button("Confirm removal").click();
  await vi.waitFor(() => expect(document.body.textContent).toContain("Discovered"));
  expect(calls).toContainEqual({ path: providerRoute, method: "PUT", body: { models: { [model.id]: null } } });
  button("Remove provider configuration").click();
  button("Confirm removal").click();
  await vi.waitFor(() => expect(control("Provider ID")).toBeDefined());
  expect(calls).toContainEqual({ path: providerRoute, method: "DELETE", body: undefined });
});

it("detects local providers, selects active chat model and thinking level, and displays real DaemonError messages", async () => {
  const localModel: ManagedModel = {
    provider: "ollama", id: "qwen3:8b", displayName: "Qwen3 8B", source: "discovered",
    modelType: "chat", configured: false, contextWindow: 32_768, maxOutputTokens: 4_096,
  };
  let catalog: ModelsCatalog = { providers: [], models: [], diagnostics: [] };
  let active = {
    provider: null as string | null,
    model_id: null as string | null,
    thinking_level: "off",
    effective_thinking: "off",
    clamped: false,
    budget_tokens: null as number | null,
    configured: false,
    available: false,
    supported_thinking_levels: [] as string[],
  };
  let failNextSet = false;
  const calls: { path: string; method: string; body?: unknown }[] = [];
  vi.stubGlobal("fetch", async (url: string, init: RequestInit) => {
    const path = new URL(url).pathname;
    const method = init.method!;
    const body = init.body ? JSON.parse(String(init.body)) : undefined;
    calls.push({ path, method, body });
    if (path === "/api/v1/models") return Response.json(catalog);
    if (path === "/api/v1/models/active" && method === "GET") return Response.json(active);
    if (path === "/api/v1/models/detect-local" && method === "POST") {
      catalog = {
        providers: [{
          id: "ollama", label: "Ollama", baseUrl: "http://127.0.0.1:11434/v1",
          api: "openai-completions", configured: true, hasCredential: false, discoverModels: true,
        }],
        models: [localModel],
        diagnostics: [],
      };
      return Response.json({
        detected: [{ provider: "ollama", label: "Ollama", baseUrl: "http://127.0.0.1:11434/v1", models: ["qwen3:8b"] }],
        catalog,
      });
    }
    if (path === "/api/v1/models/active" && method === "PUT") {
      if (failNextSet) {
        return Response.json({
          code: "E_MODEL_AUTH",
          message: "No API key or credential is configured for provider 'ollama'.",
        }, { status: 400 });
      }
      active = {
        provider: body.provider,
        model_id: body.model_id,
        thinking_level: body.thinking_level ?? "off",
        effective_thinking: body.thinking_level ?? "off",
        clamped: false,
        budget_tokens: 4096,
        configured: true,
        available: true,
        supported_thinking_levels: ["off", "low", "medium", "high"],
      };
      return Response.json(active);
    }
    return Response.json({ code: "E_NOT_FOUND", message: "Not found" }, { status: 404 });
  });

  const onActiveModelApplied = vi.fn();
  const client = new KianaDaemonClient({ endpoint: { base_url: "http://127.0.0.1:31888", token: "local-test-token" } });
  const { t } = createTranslator("en");
  dispose = render(() => <ModelsSettings t={(key, params) => t(key as Parameters<typeof t>[0], params)}
    client={client} connected onActiveModelApplied={onActiveModelApplied} />, document.body);

  await vi.waitFor(() => expect(button("Detect Local (Ollama / LM Studio)")).toBeDefined());
  expect(document.body.textContent).toContain("No active chat model selected yet.");

  button("Detect Local (Ollama / LM Studio)").click();
  await vi.waitFor(() => expect(document.body.textContent).toContain("Detected local provider(s): Ollama."));
  expect(control<HTMLSelectElement>("Active chat model").value).toBe(JSON.stringify(["ollama", "qwen3:8b"]));

  fill(control<HTMLSelectElement>("Default thinking level"), "high");
  button("Use for Chat").click();
  await vi.waitFor(() => expect(onActiveModelApplied).toHaveBeenCalledOnce());
  expect(calls).toContainEqual({
    path: "/api/v1/models/active",
    method: "PUT",
    body: { provider: "ollama", model_id: "qwen3:8b", thinking_level: "high" },
  });
  expect(document.body.textContent).toContain("Active: ollama/qwen3:8b (thinking: high)");

  failNextSet = true;
  button("Use for Chat").click();
  await vi.waitFor(() => expect(document.querySelector('[role="alert"]')?.textContent)
    .toContain("No API key or credential is configured for provider 'ollama'."));
});
