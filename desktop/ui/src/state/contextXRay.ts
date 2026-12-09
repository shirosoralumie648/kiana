/** Normalizes context reports and computes token metrics for the context inspector. */

import { CONTEXT_BUCKETS } from "../cockpit/model.ts";
import type { ContextBucket, ContextReport, PromptLayer, PromptLayerName } from "../cockpit/model.ts";
import { list, number, record, string } from "./liveProjection.ts";

type PromptCache = "CACHED_PREFIX" | "DYNAMIC_SUFFIX";
type PromptEntry = NonNullable<ContextReport["prompt"]>[number] & {
  cache?: PromptCache;
  sections?: readonly string[];
  rawPrompt?: string;
};
/** Context report memory entry with optional exclusion support. */
export type ContextMemory = NonNullable<ContextReport["memories"]>[number] & { excludable?: boolean };

const CACHE_MISS_CAUSES = [
  "normal_suffix_growth", "compaction_repay", "upstream_ttl_expired", "model_or_prefix_changed",
] as const;
type CacheMissCause = typeof CACHE_MISS_CAUSES[number];
const CACHE_MISS_ALIASES: Readonly<Record<CacheMissCause, readonly string[]>> = {
  normal_suffix_growth: ["normal_suffix_growth", "normal_append"],
  compaction_repay: ["compaction_repay"],
  upstream_ttl_expired: ["upstream_ttl_expired", "ttl_expired"],
  model_or_prefix_changed: ["model_or_prefix_changed", "prefix_or_model_change"],
};
interface CacheMissCount { cause: CacheMissCause; requests: number; tokens: number }

/** Context report with the additional fields shown in the inspector. */
export interface ContextXRayReport extends ContextReport {
  revision?: number;
  cacheHitRatio?: number;
  cacheLedger?: { latestReason?: CacheMissCause; counts: readonly CacheMissCount[] };
  prompt?: readonly PromptEntry[];
  outputLanguage?: { tokens: number };
  memories?: readonly ContextMemory[];
}

const PROMPT_LAYER_NAMES: readonly PromptLayerName[] = ["mode", "truth", "tools", "role", "project", "skills", "workspace"];

function nonnegative(value: unknown): number | undefined {
  const parsed = number(value);
  return parsed !== undefined && parsed >= 0 ? parsed : undefined;
}

function counter(value: unknown): number | undefined {
  const parsed = nonnegative(value);
  return Number.isInteger(parsed) ? parsed : undefined;
}

function resolveCacheMissCause(raw: unknown): CacheMissCause | undefined {
  if (typeof raw !== "string") return;
  return CACHE_MISS_CAUSES.find(cause => CACHE_MISS_ALIASES[cause].includes(raw));
}

function readCacheLedger(value: unknown): ContextXRayReport["cacheLedger"] {
  const ledger = record(value);
  const counts: CacheMissCount[] = [];
  for (const cause of CACHE_MISS_CAUSES) {
    const rawCount = CACHE_MISS_ALIASES[cause].map(key => ledger[key]).find(entry => entry !== undefined);
    const count = record(rawCount);
    const requests = counter(count.requests);
    const tokens = counter(count.tokens);
    if (requests === undefined || tokens === undefined) return;
    counts.push({ cause, requests, tokens });
  }
  return { latestReason: resolveCacheMissCause(ledger.latest_reason), counts };
}

function readPromptLayers(value: unknown): PromptEntry[] {
  const prompt = new Map<number, PromptEntry>();
  for (const entry of list(value)) {
    const layer = record(entry);
    const id = counter(layer.layer);
    const tokens = nonnegative(layer.tokens);
    const cache = layer.cache;
    if (id === undefined || id < 1 || id > 7 || tokens === undefined
      || (cache !== "CACHED_PREFIX" && cache !== "DYNAMIC_SUFFIX")) continue;
    const sections = list(layer.sections).filter((value): value is string => typeof value === "string");
    prompt.set(id, { id: id as PromptLayer, name: PROMPT_LAYER_NAMES[id - 1], tokens, cache, sections, rawPrompt: string(layer.raw_prompt) });
  }
  return [...prompt.values()].sort((a, b) => a.id - b.id);
}

/** Extracts a context report from a recognized event shape. */
export function contextReportFromEvent(event: unknown): ContextXRayReport | undefined {
  const wire = record(event);
  if (wire.type !== "cockpit.context_xray" || !Array.isArray(wire.buckets)) return;
  const buckets: NonNullable<ContextReport["buckets"]> = {};
  const memories = new Map<string, ContextMemory>();
  const files = new Map<string, NonNullable<ContextReport["files"]>[number]>();
  for (const entry of wire.buckets) {
    const bucket = record(entry);
    const kind = CONTEXT_BUCKETS.find(candidate => candidate === bucket.kind);
    if (!kind) continue;
    buckets[kind] = nonnegative(bucket.tokens);
    for (const entry of list(bucket.items)) {
      const item = record(entry);
      const id = string(item.id);
      const path = string(item.path);
      if (kind === "memory" && id && item.excludable === true) {
        const prior = memories.get(id);
        memories.set(id, { id, label: id, scope: string(item.scope) || prior?.scope, stale: item.stale === true || prior?.stale, excludable: true });
      }
      if (kind === "files" && path) files.set(path, { path, pinned: item.pinned === true, stale: item.stale === true });
    }
  }
  const ratio = nonnegative(wire.cache_hit_ratio);
  const outputLanguageTokens = counter(record(wire.output_language).tokens);
  return {
    revision: nonnegative(wire.context_revision), limitTokens: nonnegative(wire.window_limit),
    cacheHitRatio: ratio !== undefined && ratio <= 1 ? ratio : undefined,
    cacheLedger: readCacheLedger(wire.cache_ledger), prompt: readPromptLayers(wire.system_prompt_layers),
    outputLanguage: outputLanguageTokens === undefined ? undefined : { tokens: outputLanguageTokens },
    buckets, memories: [...memories.values()], files: [...files.values()],
  };
}

/** Reads a nonnegative token count for a context bucket, when available. */
export const bucketTokens = (report: ContextReport | undefined, bucket: ContextBucket) => nonnegative(report?.buckets?.[bucket]);
/** Sums the reported token counts across the context buckets. */
export const contextTotal = (report?: ContextReport) => CONTEXT_BUCKETS.reduce((sum, bucket) => sum + (bucketTokens(report, bucket) ?? 0), 0);
/** Returns the reported nonnegative token limit, defaulting to zero. */
export const contextLimit = (report?: ContextReport) => nonnegative(report?.limitTokens) ?? 0;

/** Calculates the fraction of reported context used by one bucket. */
export function contextBucketShare(report: ContextReport | undefined, bucket: ContextBucket): number {
  const total = contextTotal(report);
  return total ? (bucketTokens(report, bucket) ?? 0) / total * 100 : 0;
}
