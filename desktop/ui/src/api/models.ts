/** Daemon wire contracts for managed models, providers, and active model settings. */

/** Thinking levels with configurable token budgets. */
export const budgetLevels = ["minimal", "low", "medium", "high", "xhigh", "max"] as const;
/** Supported thinking levels, including off. */
export const thinkingLevels = ["off", ...budgetLevels] as const;
/** Supported token pricing fields. */
export const rateFields = ["input", "output", "cacheRead", "cacheWrite"] as const;

/** Requested reasoning setting for a selected model. */
export type ThinkingLevel = typeof thinkingLevels[number];
/** Thinking level eligible for a token budget. */
export type BudgetLevel = typeof budgetLevels[number];
/** One pricing field in a model's rates. */
export type RateField = typeof rateFields[number];
/** Configured token budgets by thinking level. */
export type ThinkingBudgets = Partial<Record<BudgetLevel, number>>;
/** Configured model prices by token rate field. */
export type ModelRates = Partial<Record<RateField, number>>;
/** Origin of an entry in the managed catalog. */
export type ModelSource = "seed" | "discovered" | "override" | "define";

/** Provider configuration and availability metadata exposed to desktop. */
export interface ModelProvider {
  readonly id: string;
  readonly label?: string | null;
  readonly baseUrl?: string | null;
  readonly api?: string | null;
  readonly configured: boolean;
  readonly hasCredential: boolean;
  readonly discoverModels: boolean;
}

/** Model capability, pricing, and provenance data. */
export interface ManagedModel {
  readonly provider: string;
  readonly id: string;
  readonly displayName?: string | null;
  readonly api?: string | null;
  readonly modelType?: string;
  readonly source: ModelSource;
  readonly configured: boolean;
  readonly contextWindow?: number | null;
  readonly maxOutputTokens?: number | null;
  readonly thinking?: {
    readonly budgets?: ThinkingBudgets | null;
    readonly effectiveBudgets?: ThinkingBudgets | null;
  } | null;
  readonly costPerMillion?: ModelRates | null;
  readonly extraBody?: Readonly<Record<string, unknown>> | null;
}

/** Current models, providers, and catalog metadata. */
export interface ModelsCatalog {
  readonly providers: readonly ModelProvider[];
  readonly models: readonly ManagedModel[];
  readonly diagnostics: readonly {
    readonly provider_id?: string | null;
    readonly model_id?: string | null;
    readonly location?: string | null;
    readonly message: string;
  }[];
}

/** Fields accepted when defining or updating a managed model. */
export interface ModelPatch {
  readonly mode: "override" | "define";
  readonly displayName?: string;
  readonly contextWindow?: number;
  readonly maxOutputTokens?: number;
  readonly thinking?: { readonly budgets: ThinkingBudgets };
  readonly costPerMillion?: ModelRates;
  readonly extraBody?: Readonly<Record<string, unknown>>;
}

/** Fields accepted when creating or updating a provider. */
export interface ProviderPatch {
  readonly label?: string;
  readonly api?: string;
  readonly baseUrl?: string;
  readonly apiKey?: string | null;
  readonly auth?: { readonly kind: "none" } | { readonly kind: "env"; readonly var: string } | null;
  readonly discoverModels?: boolean;
  readonly models?: Record<string, ModelPatch | null>;
}

/** Catalog and status returned by provider model discovery. */
export interface DiscoveryResult {
  readonly fetched_at: number;
  readonly etag?: string | null;
  readonly offline: boolean;
  readonly warnings: readonly string[];
}

/** Model or provider inputs for a connectivity check. */
export interface PreflightRequest {
  readonly provider: string;
  readonly model: string;
  readonly requested_thinking: ThinkingLevel;
  readonly check_tools: boolean;
}

/** Outcome and diagnostics of a model preflight check. */
export interface PreflightResult {
  readonly ok: boolean;
  readonly latency_ms: number;
  readonly requested_thinking: ThinkingLevel;
  readonly effective_thinking: ThinkingLevel;
  readonly clamped: boolean;
  readonly budget_tokens?: number | null;
  readonly warnings: readonly string[];
  readonly error?: string | null;
}

/** Currently selected model and reasoning settings. */
export interface ActiveModelState {
  readonly provider: string | null;
  readonly model_id: string | null;
  readonly thinking_level: ThinkingLevel;
  readonly effective_thinking: ThinkingLevel;
  readonly clamped: boolean;
  readonly budget_tokens?: number | null;
  readonly configured: boolean;
  readonly available: boolean;
  readonly supported_thinking_levels: readonly ThinkingLevel[];
}

/** Model and thinking settings to apply. */
export interface SetActiveModelRequest {
  readonly provider: string;
  readonly model_id: string;
  readonly thinking_level?: ThinkingLevel;
}

/** One detected local model endpoint and its status. */
export interface LocalProviderDetection {
  readonly provider: string;
  readonly label: string;
  readonly baseUrl: string;
  readonly models: readonly string[];
}

/** Results returned by local model endpoint detection. */
export interface DetectLocalModelsResult {
  readonly detected: readonly LocalProviderDetection[];
  readonly catalog: ModelsCatalog;
}
