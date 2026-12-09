# AF-S4a Rust core

- The clean-room Rust compaction implementation marks historical task snapshots, anchors verbatim user excerpts, and carries open objectives and media handles between generations. Bulky tool output retains bounded evidence about its function and outcome. The structured prompt preserves the conversation language, and the deterministic fallback uses Chinese prose for Chinese input.
- The main session uses the seven-layer `AgentPrecision` prompt. Main, Work PM, and Fleet prompts use `auto` by default and support explicit language locks. The English static instructions stay above `DYNAMIC_BOUNDARY`. The language rule occupies slot 4e and preserves code, paths, commands, and protocol literals. Legacy prompt builders and the explicit force override remain available.
- Context X-Ray adds a `cache_ledger` field with request counts, uncached input token counts, and the latest cause. The four causes are `normal_suffix_growth`, `compaction_repay`, `upstream_ttl_expired`, and `model_or_prefix_changed`. The ledger infers TTL expiry from observed cache usage and declared provider cache lifetime.

`af_s4_language_wire` captured 20 requests at a loopback HTTP server using the OpenAI Completions adapter. The same main session ran five turns. Master PM, Sub-PM, and Fleet each made five dispatches. Within each role, SHA-256 of the bytes above `DYNAMIC_BOUNDARY` stayed identical across `auto`, `auto`, `zh`, `en`, and `ja`. On turn three, a new addendum appeared ahead of the language rule in the suffix.

The deterministic fallback marks inferred objectives as unconfirmed. Its Chinese recovery check is limited to clearly Chinese user input with wholly non-Han summary output. The existing daemon feed publishes a turn-end update when the cache hit ratio changes, so a zero-hit turn can first appear on the wire at the next request. The in-process ledger records the result when usage arrives.

The focused regressions passed for Chinese summary recovery, cross-generation objectives, media retention, anchored snapshots, and all four Cache Ledger causes. Small synthetic model windows in session tests were adjusted to keep exercising their original threshold, overflow, and failed-summary paths with the larger layered prompt. The Work checkpoint assertion now includes the snapshot marker.

## Validation

| Check | Result |
| --- | --- |
| `cargo fmt --all -- --check` | Pass |
| `cargo clippy --locked -p kiana-compaction -p kiana-resources -p kiana-session --all-targets -- -D warnings` | Pass |
| `cargo nextest run --locked -p kiana-compaction -p kiana-resources -p kiana-session --test-threads 4` | 2,478 passed, 0 failed, 9 skipped |
| `python3 scripts/check_wasm_portability.py --strict-all` | 7/7 portable |
| `python3 scripts/check_architecture.py --check-ratchet --check-serde` | 2/2 passed |
| `python3 scripts/check_cpo_redlines.py --check --strict` | Exit 0, 0 violations |
