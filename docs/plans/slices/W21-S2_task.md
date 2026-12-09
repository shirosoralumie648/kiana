# Slice `W21-S2`: `kiana-theme` PRD Stage 0 Quick-Win 清零（`THEME-05/06/07` + 0 CPO 红线残影）

## 1. 严格边界与禁令
- **唯一可修改路径**：`crates/kiana-theme/**` 与结果报告 `docs/plans/slices/W21-S2_result.md`。
- **绝对禁止修改**：任何 `Cargo.toml`、`Cargo.lock` 或其他 crate 文件；禁止任何 `git` 写操作；禁止在生产/wire 路径使用 `serde_json::to_string`（统一 `kiana-json`）。
- **权威参考**：完整阅读 `reports/crate-pm-audit/kiana-theme.md` 与 `docs/specs/KIANA_MASTER_PRD_v2.md` §15.4 `kiana-theme` 行。

## 2. 核心整改清单（`THEME-05/06/07` + 清零 `kiana-theme` 全部 3 处 CPO 静态红线）
1. **`THEME-05` [Quick-Win] 清除 TypeBox/V8 报错并精准指出错写 token**：
   - 清除 `theme_schema.rs` 中的 `schema is false` 与 `Cannot read properties of` 等全部 CPO 静态红线命中；
   - 主题颜色/结构校验报错精准指明出错的 token 键名、非法值与合法格式示例（如 `#RRGGBB` 或命名色）。
2. **`THEME-06` [Quick-Win] 浅色自定义部分主题正确继承 `light` 基座 + 目录异常容错**：
   - 根据主题声明或检测到的浅色基座继承 `light` 主题（不再全部错误回落 `dark` 导致白底暗字毁容），增加自定义主题目录缺失/单文件损坏时的降级容错与本地 Schema 导出辅助。
3. **`THEME-07` [Quick-Win] 修复 `/theme` 预览光标旧色残留与 `(current)` 标记**：
   - 实时预览切换主题时同步刷新设置面板光标色；保留 `(current)` 标记、稳定排序与快捷键操作提示。
4. **验证 `python3 scripts/check_cpo_redlines.py --check --strict --json` 中 `crates/kiana-theme/` 违规数为 0**！

## 3. 验收命令（全部必须退出 0）
```bash
CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo fmt -p kiana-theme -- --check
CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo clippy -p kiana-theme --all-targets -- -D warnings
unset NO_COLOR && export TERM=xterm-256color COLORTERM=truecolor RUST_MIN_STACK=16777216 && CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo nextest run -p kiana-theme --test-threads 4
python3 scripts/check_architecture.py --check-ratchet --check-serde
python3 scripts/check_cpo_redlines.py --check
```
