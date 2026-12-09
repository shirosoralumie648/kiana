/** Converts editable model numeric fields to and from daemon catalog patches. */

import { budgetLevels, rateFields } from "../../api/models.ts";
import type { ManagedModel, ModelPatch } from "../../api/models.ts";

const numericFields = ["contextWindow", "maxOutputTokens", ...budgetLevels, ...rateFields] as const;
type NumericField = typeof numericFields[number];

/** Creates editable numeric field strings from an optional catalog model. */
export function modelDraft(model?: ManagedModel): Record<NumericField, string> {
  const value = (number?: number | null) => number == null ? "" : String(number);
  const budgets = model?.thinking?.budgets;
  const rates = model?.costPerMillion;
  return {
    contextWindow: value(model?.contextWindow),
    maxOutputTokens: value(model?.maxOutputTokens),
    minimal: value(budgets?.minimal),
    low: value(budgets?.low),
    medium: value(budgets?.medium),
    high: value(budgets?.high),
    xhigh: value(budgets?.xhigh),
    max: value(budgets?.max),
    input: value(rates?.input),
    output: value(rates?.output),
    cacheRead: value(rates?.cacheRead),
    cacheWrite: value(rates?.cacheWrite),
  };
}

function changedNumbers<K extends NumericField>(
  fields: readonly K[],
  before: Record<NumericField, string>,
  after: Record<NumericField, string>,
): Partial<Record<K, number>> {
  const patch: Partial<Record<K, number>> = {};
  for (const field of fields) {
    const next = after[field];
    if (next.trim() && Number(next) !== (before[field].trim() ? Number(before[field]) : undefined)) {
      patch[field] = Number(next);
    }
  }
  return patch;
}

/** Validates drafted model settings and builds a daemon patch. */
export function buildModelPatch(
  model: ManagedModel | undefined,
  updates: Record<NumericField, string>,
  rawExtraBody: string,
  displayName: string,
): ModelPatch {
  const before = modelDraft(model);
  const limits = changedNumbers(["contextWindow", "maxOutputTokens"], before, updates);
  const budgets = changedNumbers(budgetLevels, before, updates);
  const costs = changedNumbers(rateFields, before, updates);
  const body: unknown = rawExtraBody.trim() ? JSON.parse(rawExtraBody) : {};
  if (!body || typeof body !== "object" || Array.isArray(body)) throw new TypeError("Expected a JSON object");

  return {
    mode: !model || model.source === "define" ? "define" : "override",
    ...limits,
    ...(displayName && displayName !== model?.displayName ? { displayName } : {}),
    ...(Object.keys(budgets).length ? { thinking: { budgets } } : {}),
    ...(Object.keys(costs).length ? { costPerMillion: costs } : {}),
    ...(JSON.stringify(body) === JSON.stringify(model?.extraBody ?? {}) ? {} : {
      extraBody: body as Record<string, unknown>,
    }),
  };
}

export type { NumericField };
