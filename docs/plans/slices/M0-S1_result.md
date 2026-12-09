# M0-S1 result

## MAW-01 model overlays

- The production registry loads the selected `models.json` first, then reads sibling `models.d/*.json` files in filename order. Create and refresh use the same loader. `ModelConfig::load` remains the strict single-file entry point. [Overlay loader](../../../crates/kiana-config/src/models/config_file/overlays.rs)
- `mode: "override"` patches only supplied fields on the resolved model. The loader merges cost, headers, thinking budgets, compatibility and extension objects field by field. `mode: "define"` accepts an ID, API and base URL, with the API and URL also inheritable from the provider. It accepts the existing array shape and the ID-keyed model object. [Model normalization](../../../crates/kiana-config/src/models/config_file/overlays/model.rs), [Provider composition](../../../crates/kiana-config/src/models/composer.rs)
- A malformed provider or model produces a diagnostic with its source file, location, IDs when known, and validation message. Composition also isolates definitions that cannot resolve an API or endpoint. Tests exercise the two-field `contextWindow` and `thinking.budgets` patch against a seed model, bad-entry isolation, filename precedence, minimal definitions, and refresh after file removal. [Registry tests](../../../crates/kiana-config/tests/model_overlays.rs)
- Configured `extraBody` and unknown model-level fields flow through sampling parameters to request bodies. Local HTTP capture verifies extension fields and request-level precedence for Anthropic and Gemini. [Body extension handling](../../../crates/kiana-ai/src/api/body_extensions.rs), [HTTP capture test](../../../crates/kiana-ai/tests/model_body_extensions.rs)

## MAW-03 thinking levels and Ultra

- The independent defaults for `minimal`, `low`, `medium`, `high`, `xhigh`, and `max` are 1,024, 2,048, 8,192, 16,384, 32,768, and 65,536 tokens. A model can override all six. Budget adapters bound the result by the request, model, context, and protocol limits that apply to the endpoint. [Budget resolution](../../../crates/kiana-ai/src/api/simple_options.rs)
- `clamp_thinking_level_with_info` returns the requested and effective levels, whether they differ, and why. `Off` stays `Off`. A request for an unsupported level first selects the closest lower reasoning level. If only higher reasoning levels exist, the diagnostic API explicitly identifies the lowest supported fallback, while the existing level-only API returns `Off` so automatic callers never promote. The slice exports the diagnostic for callers. Status-bar rendering is assigned to M0-S2. [Capability and clamp logic](../../../crates/kiana-ai/src/models/thinking.rs), [M0-S2 scope](M0-S2_task.md)
- Mock requests verify native effort strings and numeric budgets for Anthropic, OpenAI Responses and Completions, Gemini and Vertex, and Bedrock. Native Responses uses effort. Google-compatible budget endpoints can use all three upper tiers when their limits permit, and Gemini 2.5 models retain their documented budget ceilings. If the provider has no wire-level disable setting, omitting the override leaves the provider default. [Claude extended thinking](https://platform.claude.com/docs/en/build-with-claude/extended-thinking), [OpenAI Responses API](https://developers.openai.com/api/reference/resources/responses/methods/create), [Google thinking limits](https://docs.cloud.google.com/gemini-enterprise-agent-platform/models/thinking), [Bedrock extended thinking](https://docs.aws.amazon.com/bedrock/latest/userguide/claude-messages-extended-thinking.html)

## OpenCode catalog references

`build.rs` lists `opencode` and `opencode-go` as provider IDs for catalog generation. `providers/catalog.rs` asserts their positions in the provider-order test. The literal `opencode.ai` domain is in the corresponding seed shards and supplies third-party inference endpoints for OpenCode Zen and Go. The references identify providers used for request dispatch and authentication. [Build provider list](../../../crates/kiana-ai/build.rs), [Catalog test](../../../crates/kiana-ai/src/providers/catalog.rs), [OpenCode models](https://opencode.ai/docs/console/models/), [OpenCode Go](https://opencode.ai/docs/console/go/)

## Verification

Cargo used `CARGO_INCREMENTAL=0 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=2`. Clippy and nextest used `--locked`.

| Check | Result |
| --- | --- |
| `cargo fmt -p kiana-ai -p kiana-config -- --check` | Passed. |
| `python3 scripts/check_wasm_portability.py --strict-all` | Passed, 7/7 crates. |
| `python3 scripts/check_architecture.py` | Passed, 5/5 checks. |
| `python3 scripts/check_architecture.py --check-ratchet --check-serde` | Passed, 2/2 checks. |
| `python3 scripts/check_cpo_redlines.py --check` | Passed with zero new violations. |
| `cargo clippy -p kiana-ai --all-targets -- -D warnings` | Passed. |
| `cargo clippy -p kiana-config --lib --test 'model*' --test provider_composer --test 'virtual_models_*' -- -D warnings` | Passed. |
| `cargo clippy -p kiana-ai -p kiana-config --all-targets -- -D warnings` | Exit 101. Eight disallowed JSON serializer calls in the settings manager test are outside the model-test scope. [Settings test](../../../crates/kiana-config/tests/settings_manager_bug.rs) |
| Focused `cargo nextest run` across the MAW-01 and MAW-03 unit and integration suites | Passed, 456/456. Includes the registry overlays and reload, request payload capture, native effort, token budgets, clamp diagnostics, and retained compatibility behavior. |
| Full `cargo nextest run -p kiana-ai -p kiana-config --test-threads 4` | Exit 100. Of 3,270 tests run, 3,260 passed and 10 failed, with 342 skipped. The failures are nine keybinding default/schema assertions and one environment-variable registry assertion. [Keybinding tests](../../../crates/kiana-config/tests/keybindings.rs), [Schema test](../../../crates/kiana-config/tests/keybindings_schema.rs), [Environment registry test](../../../crates/kiana-config/tests/env_registry.rs) |
