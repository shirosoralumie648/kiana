import { render } from "solid-js/web";
import { afterEach, expect, it, vi } from "vitest";
import { ContextXRayPanel, contextReportFromEvent } from "../../src/cockpit/ContextXRayPanel.tsx";
import en from "../../src/i18n/en.json" with { type: "json" };
import zh from "../../src/i18n/zh-CN.json" with { type: "json" };
import { createTranslator } from "../../src/i18n/index.ts";
import type { MessageKey } from "../../src/i18n/index.ts";

const layerNames = ["mode", "truth", "tools", "role", "project", "skills", "workspace"] as const;
const sectionNames = [
  ["mode_contract"], ["truth_and_cockpit"], ["tools", "rules", "docs"],
  ["role_template", "role_charter", "workflow_node", "addendum", "output_language"],
  ["project_context"], ["skills"], ["cwd", "memory"],
];
const rawPrompts = [
  "  Act as the coding agent.\nKeep the command `git diff` intact.\n\n",
  "Report only evidence you observed.\n",
  "Use tools for repository changes.\n  Read local rules first.\n",
  "Apply the site maintainer charter.\n<output_language>\nFollow the language of the latest user message.\n</output_language>\n",
  "The project is a desktop workbench.\n",
  "Read the skill instructions before acting.\n",
  "\tWorking directory: /workspace/live\nUse literal <files> & <memory> tags.\n",
];
const promptLayers = sectionNames.map((sections, index) => ({
  layer: index + 1,
  cache: index < 3 ? "CACHED_PREFIX" : "DYNAMIC_SUFFIX",
  tokens: (index + 1) * 10,
  sections,
  raw_prompt: rawPrompts[index]!,
}));
const causes = {
  normal_suffix_growth: { requests: 1, tokens: 100 },
  compaction_repay: { requests: 2, tokens: 2_003 },
  upstream_ttl_expired: { requests: 3, tokens: 3_007 },
  model_or_prefix_changed: { requests: 4, tokens: 4_011 },
} as const;
const latestReason = "upstream_ttl_expired";
const contextEvent = {
  type: "cockpit.context_xray",
  context_revision: 2,
  cache_hit_ratio: 0,
  buckets: [{ kind: "rules", tokens: 10, items: [] }],
  system_prompt_layers: promptLayers,
  output_language: { tokens: 37 },
  cache_ledger: { ...causes, latest_reason: latestReason },
};

let dispose: (() => void) | undefined;
afterEach(() => {
  dispose?.();
  dispose = undefined;
  document.body.replaceChildren();
});

function mount(wireReport: unknown, locale: "en" | "zh-CN") {
  const host = document.createElement("div");
  document.body.append(host);
  dispose = render(() => <ContextXRayPanel locale={locale} wireReport={wireReport} />, host);
  return host;
}

function select<T extends HTMLElement = HTMLElement>(root: ParentNode, selector: string): T {
  const node = root.querySelector<T>(selector);
  if (!node) throw new Error(`Missing ${selector}`);
  return node;
}

function expand(details: HTMLDetailsElement) {
  expect(details.open).toBe(false);
  select(details, ":scope > summary").click();
  expect(details.open).toBe(true);
}

it("keeps catalog keys and interpolation placeholders in sync across desktop locales", () => {
  const keys = Object.keys(en).sort() as MessageKey[];
  expect(Object.keys(zh).sort()).toEqual(keys);
  const placeholders = (message: string) => [...message.matchAll(/\{([A-Za-z_]\w*)\}/g)].map(match => match[1]).sort().join(",");
  expect(keys.filter(key => placeholders(zh[key]) !== placeholders(en[key]))).toEqual([]);
});

it("projects ledger counters and exact prompt text from the daemon event", () => {
  const projected = contextReportFromEvent(contextEvent);
  expect(projected?.cacheHitRatio).toBe(0);
  expect(projected?.cacheLedger).toEqual({
    latestReason,
    counts: Object.entries(causes).map(([cause, count]) => ({ cause, ...count })),
  });
  expect(projected?.outputLanguage).toEqual({ tokens: 37 });
  expect(projected?.prompt?.map(layer => layer.rawPrompt)).toEqual(rawPrompts);
});

it.each(["en", "zh-CN"] as const)("renders seven localized prompt layers and preserves raw English in %s", locale => {
  const { t } = createTranslator(locale);
  const other = createTranslator(locale === "en" ? "zh-CN" : "en").t;
  const host = mount(contextEvent, locale);
  const layers = [...host.querySelectorAll<HTMLLIElement>(".cockpit-prompt-layers > li")];
  expect(layers.map(layer => layer.value)).toEqual([1, 2, 3, 4, 5, 6, 7]);
  expand(select<HTMLDetailsElement>(host, "details:has(> .cockpit-prompt-layers)"));
  for (const [index, layer] of layers.entries()) {
    const nameKey = `cockpit.prompt.${layerNames[index]!}` as const;
    const descriptionKey = `cockpit.prompt_description.${layerNames[index]!}` as const;
    const cacheKey = index < 3 ? "cockpit.cached_prefix" : "cockpit.dynamic_suffix";
    const badge = select(layer, "[data-prompt-cache]");
    expect(select(layer, "strong").textContent).toBe(t(nameKey));
    expect(layer.textContent).toContain(t(descriptionKey));
    expect(t(nameKey)).not.toBe(other(nameKey));
    expect(t(descriptionKey)).not.toBe(other(descriptionKey));
    expect(badge.textContent).toBe(t(cacheKey));
    expect(badge.textContent).not.toBe(other(cacheKey));
    expect(badge.dataset.promptCache).toBe(promptLayers[index]!.cache);
    const details = select<HTMLDetailsElement>(layer, "[data-prompt-expansion]");
    expect(select(details, ":scope > summary").textContent).toBe(t("cockpit.prompt_raw"));
    expand(details);
    const raw = select(details, "[data-prompt-raw]");
    expect(raw.textContent).toBe(rawPrompts[index]);
    expect(raw.childElementCount).toBe(0);
  }
});

it.each(["en", "zh-CN"] as const)("renders the output language and all four cache miss causes in %s", locale => {
  const { t } = createTranslator(locale);
  const other = createTranslator(locale === "en" ? "zh-CN" : "en").t;
  const number = new Intl.NumberFormat(locale);
  const host = mount(contextEvent, locale);
  const output = select(host, '.cockpit-prompt-layers > li[value="4"] [data-prompt-output-language]');
  expect(output.textContent).toContain(t("cockpit.output_language"));
  expect(output.textContent).toContain(t("cockpit.output_language_description"));
  expect(output.textContent).toContain(t("cockpit.prompt_estimated_tokens", { value: 37 }));
  expect(t("cockpit.output_language")).not.toBe(other("cockpit.output_language"));
  expect(t("cockpit.output_language_description")).not.toBe(other("cockpit.output_language_description"));

  const ledger = select<HTMLDetailsElement>(host, "details:has(> ul > [data-cache-miss-cause])");
  expect(select(ledger, ":scope > summary").textContent).toBe(t("cockpit.cache_miss"));
  expand(ledger);
  expect(ledger.querySelectorAll("[data-cache-miss-cause]")).toHaveLength(4);
  for (const cause of Object.keys(causes) as (keyof typeof causes)[]) {
    const row = select(ledger, `[data-cache-miss-cause="${cause}"]`);
    const key = `cockpit.cache_miss.${cause}` as const;
    const counts = { requests: number.format(causes[cause].requests), tokens: number.format(causes[cause].tokens) };
    expect(row.textContent).toContain(t(key));
    expect(row.textContent).toContain(t("cockpit.cache_miss_counts", counts));
    expect(row.textContent).not.toContain(other(key));
    expect(row.textContent).not.toContain(other("cockpit.cache_miss_counts", counts));
  }
  const latest = select(ledger, "[data-cache-miss-latest]");
  expect(latest.textContent).toBe(t("cockpit.cache_miss_latest", { cause: t(`cockpit.cache_miss.${latestReason}`) }));
});

it("accepts legacy Context X-Ray events with prompt metadata and no ledger or raw expansions", () => {
  const legacy = {
    type: "cockpit.context_xray", buckets: contextEvent.buckets,
    system_prompt_layers: [{ layer: 1, tokens: 10, cache: "CACHED_PREFIX", sections: ["mode_contract"] }],
  };
  expect(contextReportFromEvent(legacy)?.prompt).toMatchObject([
    { id: 1, name: "mode", tokens: 10, cache: "CACHED_PREFIX", sections: ["mode_contract"] },
  ]);
  const host = mount(legacy, "zh-CN");
  expect(select(host, ".cockpit-prompt-layers > li strong").textContent).toBe(zh["cockpit.prompt.mode"]);
  expect(host.querySelector("[data-prompt-expansion]")).toBeNull();
  expect(host.querySelector("[data-cache-miss-cause]")).toBeNull();
  expect(host.querySelector("[data-prompt-output-language]")).toBeNull();
});

it("accepts alias cache_ledger keys and invokes /compact and /handoff commands", async () => {
  const aliased = {
    type: "cockpit.context_xray",
    context_revision: 3,
    cache_hit_ratio: 0.4,
    buckets: [{ kind: "rules", tokens: 10, items: [] }],
    cache_ledger: {
      latest_reason: "prefix_or_model_change",
      normal_append: { requests: 1, tokens: 12 },
      compaction_repay: { requests: 2, tokens: 34 },
      ttl_expired: { requests: 3, tokens: 56 },
      prefix_or_model_change: { requests: 4, tokens: 78 },
    },
  };
  const projected = contextReportFromEvent(aliased);
  expect(projected?.cacheLedger).toEqual({
    latestReason: "model_or_prefix_changed",
    counts: [
      { cause: "normal_suffix_growth", requests: 1, tokens: 12 },
      { cause: "compaction_repay", requests: 2, tokens: 34 },
      { cause: "upstream_ttl_expired", requests: 3, tokens: 56 },
      { cause: "model_or_prefix_changed", requests: 4, tokens: 78 },
    ],
  });
  const onCommand = vi.fn(async () => undefined);
  const host = document.createElement("div");
  document.body.append(host);
  dispose = render(() => <ContextXRayPanel locale="en" wireReport={aliased} onCommand={onCommand} />, host);
  const buttons = [...host.querySelectorAll("button")];
  const compact = buttons.find(b => b.getAttribute("title") === "/compact");
  const handoff = buttons.find(b => b.getAttribute("title") === "/handoff");
  expect(compact?.textContent?.trim()).toBe(en["cockpit.compact"]);
  expect(handoff?.textContent?.trim()).toBe(en["cockpit.handoff"]);
  compact!.click();
  await vi.waitFor(() => expect(onCommand).toHaveBeenCalledWith("/compact"));
  await vi.waitFor(() => expect((handoff as HTMLButtonElement).disabled).toBe(false));
  handoff!.click();
  await vi.waitFor(() => expect(onCommand).toHaveBeenCalledWith("/handoff"));
});
