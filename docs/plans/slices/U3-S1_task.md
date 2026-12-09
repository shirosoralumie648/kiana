# Slice `U3-S1`: `kiana-theme` 扩展 8 个 Islands/透明驾驶舱可选 Token 与内置精选主题

## 1. 严格边界与禁令
- **唯一可修改路径**：`crates/kiana-theme/**` 与 `docs/plans/slices/U3-S1_result.md`。
- **绝对禁止修改**：任何 `Cargo.toml`、`Cargo.lock` 或其他 crate；禁止任何 `git` 写操作；严禁重排或删除 `ThemeToken::ALL` 既有前 56 个冻结 token；严守 `check_architecture.py --check-ratchet`。
- **权威依据**：
  - `docs/specs/KIANA_UIUX_IDE_TUI_SPEC.md` §10.2（`kiana-theme` 零破坏兼容扩展约束）
  - `reports/crate-pm-audit/kiana-theme.md`（THEME-02/03/04/05/06）

## 2. 核心交付清单
1. **零破坏追加 8 个可选透明驾驶舱 Token（`crates/kiana-theme/src/theme_tokens.rs`）**：
   - 在既有 56 个 token 末尾追加：`islandBg`（Bg → `selectedBg`）、`pulseBg`（Bg → `selectedBg`）、`decisionAccent`（Fg → `accent`）、`decisionBg`（Bg → `selectedBg`）、`execCellMuted`（Fg → `muted`）、`verifyPassed`（Fg → `success`）、`verifyPending`（Fg → `warning`）、`staleBadge`（Fg → `warning`）；
   - 确保所有既有自定义主题 JSON 省略这 8 个键时 100% 经 fallback 正常加载，全部既有 token 顺序/slot/schema 测试通过。
2. **新增内置精选主题（均过 WCAG AA ≥ 4.5:1 核心文本对比度检查）**：
   - `islands-dark`（JetBrains Islands Dark 语义色阶，匹配规格 §10.1）
   - `islands-light`（JetBrains Islands Light 语义色阶）
   - 精选社区色板（遵循 MIT 许可转换自 `reference_project/opencode/packages/ui/src/theme/themes/`，不含任何 OpenCode 品牌文案）：`catppuccin`、`tokyonight`、`github-dark`、`nord`
   - 无障碍主题：`daltonized-dark`（红绿色盲友好）与 `high-contrast`
3. **补齐浅色部分主题继承 `light` 基座、人话报错与 `NO_COLOR`/16 色体面降级回归测试**。

## 3. 验收命令（全部必须退出 0）
```bash
COLORTERM=truecolor CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo fmt -p kiana-theme -- --check
COLORTERM=truecolor CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo clippy -p kiana-theme --all-targets -- -D warnings
COLORTERM=truecolor CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo nextest run -p kiana-theme --test-threads 4
python3 scripts/check_architecture.py --check-ratchet --check-serde
python3 scripts/check_cpo_redlines.py --check
```
将完整实现与实测结果写入 `docs/plans/slices/U3-S1_result.md`。
