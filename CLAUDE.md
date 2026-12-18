# Kiana contributor instructions

Use the [Kiana Wiki](docs/wiki/00-README.md) as the maintained guide for product behavior, architecture, code ownership, interfaces, validation, and release work. Start with [maintainer onboarding](docs/wiki/maintainer/onboarding.md), then read the page for the code being changed. Source code, protocol schemas, migrations, and CI definitions establish current behavior when descriptions disagree.

## Preserve workspace state

- Inspect `git status --short --branch` before editing. Keep existing user changes intact. Do not reset, clean, or format unrelated files.
- Trace product changes from the user entry point through state ownership, execution, persistence, and the visible result. Update the responsible Wiki page when a public behavior or contract changes.
- Do not claim a feature is complete based only on a design record or an old test report. State the scope and limits of evidence.

## Architecture constraints

工作区包含 28 个 crate，职责和依赖方向见[架构导览](docs/wiki/03-architecture.md)。

- Persisted JSON, model request JSON, and protocol JSON must use the shared `kiana-json` serialization rules. A persisted format change needs a versioned migration and compatibility review.
- Preserve the `LocalSet` execution model and existing `!Send` boundaries. Pass `CancellationToken` through the call chain where cancellation is supported.
- Keep workspace dependencies pinned. Before changing a dependency edge or public boundary, read the architecture and compatibility pages and update protocol schemas and SDKs when applicable.
- Agent and Work use the native terminal UI. Only the optional compatibility client builds from the upstream revision pinned in `third_party/codex/REVISION`. Change the pin or its build adaptation only as an intentional compatibility change.
- Agent and Work are separate product entry points. Keep the direct Agent path and the personal PM Work path distinct while they share lower-level runtime and safety components.

## Verification

Choose checks that cover the changed boundary. The [validation matrix](docs/wiki/12-validation.md) lists current commands and explains what each proves. Report commands actually run, their results, and any platform or integration gaps.
