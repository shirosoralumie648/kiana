# AF-S4b Worker 1 · Daemon and Desktop Context X-Ray

The daemon emits the request frame after the session prompt transform and before provider dispatch. The frame carries the seven layers with optional verbatim `raw_prompt` text and the `output_language` token estimate. The turn-end frame keeps the request revision and republishes when either the hit ratio or `cache_ledger` changes. The ledger includes request counts, uncached input tokens, and the latest cause across `normal_suffix_growth`, `compaction_repay`, `upstream_ttl_expired`, and `model_or_prefix_changed`.

Desktop renders all seven layer titles and descriptions, both cache badges, the output-language details, and the four attribution rows in `en` and `zh-CN`. Opening a layer shows the original text and whitespace. An open layer stays open when the ledger updates. Legacy events can still show layer metadata with the optional fields absent.

The daemon tests compare the WebSocket and SSE ledger payloads and exercise two consecutive zero-hit turns through a bound agent. The mock provider verifies that the displayed rule comes from the transformed request. The desktop tests cover both locales, literal prompt text, and a same-revision update through the live workbench. Raw text represents the effective system sections in the stock daemon request. Providers can package those sections in separate system updates, and custom embedding converters can alter them further.

## Verification

Cargo validation used the requested terminal and build settings with `/data/cargo-target` and two build jobs.

| Check | Result |
| --- | --- |
| `cargo fmt -p kiana-rpc-print -- --check` | Pass |
| `cargo clippy --locked -p kiana-rpc-print --all-targets -- -D warnings` | Pass |
| `cargo nextest run --locked -p kiana-rpc-print --test-threads 4` | 346 passed, 0 failed, 26 skipped |
| `npm run build && npm test && npm run check:branding` in `desktop/ui` | Pass, 86 Node tests and 86 Vitest tests, 0 branding matches |
| `python3 scripts/check_desktop_isolation.py` | Pass |
| `python3 scripts/check_i18n_catalog.py` | Pass, 895 desktop keys per locale with matching placeholders |
| `python3 scripts/check_architecture.py --check-ratchet --check-serde` | Pass, 2/2 |
| `python3 scripts/check_cpo_redlines.py --check --strict` | Exit 0, 0 violations |
