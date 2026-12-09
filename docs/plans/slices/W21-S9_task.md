# Slice `W21-S9`: `kiana-resources` PRD Stage 0 Quick-Win 清零（`GAP-04/05/06` + 0 CPO 红线残影）

## 1. 严格边界与禁令
- **唯一可修改路径**：`crates/kiana-resources/**` 与结果报告 `docs/plans/slices/W21-S9_result.md`。
- **绝对禁止修改**：任何 `Cargo.toml`、`Cargo.lock` 或其他 crate 文件；禁止任何 `git` 写操作；禁止在生产/wire 路径使用 `serde_json::to_string`（统一 `kiana-json`）。
- **权威参考**：完整阅读 `reports/crate-pm-audit/kiana-resources.md` 与 `docs/specs/KIANA_MASTER_PRD_v2.md` §15.4 `kiana-resources` 行。

## 2. 核心整改清单（`GAP-04/05/06` + 清零 `kiana-resources` 全部 3 处 CPO 静态红线）
1. **`GAP-04` [Quick-Win] 清除 V8/Node/MCP 底层行话与过期命令文案**：
   - 全量改为“说人话 + 下一步可复制命令”，清除 `loader/warnings.rs`、`package/parse.rs`、`package/settings_io.rs` 中的 `Cannot read properties of` 等全部 CPO 静态红线命中（目标 `crates/kiana-resources/` 为 **0**）。
2. **`GAP-05` [Quick-Win] `kiana remove` 跨 Scope 纠错 + `kiana list` 停止伪装配置错误**：
   - 当 `kiana remove` 在默认 scope 未找到包但存在于 `--local` 或另一 scope 时，给出精确可复制纠错命令；`kiana list` 遇到配置文件损坏/解析失败时直接透出清晰错误而非谎称“未安装任何包”。
3. **`GAP-06` [Quick-Win] Skill Frontmatter 宽容未引号冒号 + 缺 `description` 警示 + `init.md` 清扫**：
   - 宽容解析常见含未加引号冒号的 Skill YAML frontmatter（避免写中文说明或 `原因: ...` 直接炸掉），对缺少 `description` 的 Skill 给出清晰修复示例警告，并清扫 `init.md` 中的过时细节。

## 3. 验收命令（全部必须退出 0）
```bash
CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo fmt -p kiana-resources -- --check
CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo clippy -p kiana-resources --all-targets -- -D warnings
unset NO_COLOR && export TERM=xterm-256color COLORTERM=truecolor RUST_MIN_STACK=16777216 && CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo nextest run -p kiana-resources --test-threads 4
python3 scripts/check_architecture.py --check-ratchet --check-serde
python3 scripts/check_cpo_redlines.py --check
```
