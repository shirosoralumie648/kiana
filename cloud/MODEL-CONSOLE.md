# Hosted models and planning

Open `/models` to search, filter and compare up to three hosted entries. Capabilities and rates come from the same catalog used by the hosted gateway. Account statistics use the existing metadata-only usage and request APIs. A missing latency sample remains unknown.

Catalog entries can explicitly declare `structuredOutput`. Existing Chat Completions entries are enabled by default for backward compatibility unless explicitly disabled. Messages, Responses and Gemini require `structuredOutput: true`. Configure it only after verifying that the model returns valid structured proposals. Every reply passes one proposal schema and the normal permission, account and revision checks. A removed or incompatible configured model produces a reviewable error when planning is requested.

The optional `pricing` field accepts `published`, `unlisted`, or `free`. Published zero is formatted as a measured zero rate. Free requires all rates to be zero. Unlisted costs remain unknown in metering and cost-based admission fails closed. Trials use the existing metered protocol routes. A sentence and its output live only in the page during the trial; upstream processing follows the configured provider policy. Kiana retains request metadata, including timing and recognized token counts, without saving the trial text or adding it to the Assistant conversation.

## Price snapshots and request details

A metered request locks the catalog `cost` (and optional `searchCostPer1000`) as its price snapshot; the snapshot's digest is its `priceVersion`, so later price changes do not affect in-flight or past requests. `/api/requests/{id}` returns `priceSnapshot`, `priceVersion`, `costMicros`, `costEstimated`, and the cache write buckets `cacheWrite5mTokens` / `cacheWrite1hTokens`. The request detail page shows the per-item calculation (uncached input, cache read, cache write 5m/1h tiers, output, search) plus the price version; the model list shows `cacheRead`, `cacheWrite`, `cacheWrite5m` and `cacheWrite1h` unit prices only when the catalog entry defines them.

Deployments can set `PM_DEFAULT_MODEL` to a hosted model id as the planning model for accounts that never picked one. It is used only while the model remains in the active catalog and can plan; an account that explicitly turned planning off stays off. The admin console can add or edit hosted models without a deploy, and `POST /api/admin/models/probe` reports whether a model's endpoint accepts a minimal structured request.

For local verification after rebuilding the Worker, run:

```sh
node --test --test-concurrency=1 test/model_console.test.mjs
```

The tests use synthetic upstreams only. The standalone trial-wire test can be run without a Worker using `--test-name-pattern='model trials'`. The model page is designed for the existing Cloud shell; navigation registration is integrated separately.
