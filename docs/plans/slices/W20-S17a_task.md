# Slice `W20-S17a`: `kiana-permissions` PRD Stage 0 Quick-Win 清零（`PERM-06/07/08`）

## 1. 严格边界与禁令
- **唯一可修改路径**：`crates/kiana-permissions/**` 与结果报告 `docs/plans/slices/W20-S17a_result.md`。
- **绝对禁止修改**：任何 `Cargo.toml`、`Cargo.lock` 或其他 crate 文件；禁止任何 `git` 写操作；禁止在生产/wire 路径使用 `serde_json::to_string`（统一 `kiana-json`）。
- **权威参考**：完整阅读 `reports/crate-pm-audit/kiana-permissions.md` 与 `docs/specs/KIANA_MASTER_PRD_v2.md` §15.4 `kiana-permissions` 行。

## 2. 核心整改清单（`PERM-06/07/08`）
1. **`PERM-06` [Quick-Win] 修复审批摘要失实与关键信息漏印**：
   - 为 `web_fetch` 审批摘要明示目标域名/主机（脱敏查询参数与认证信息）；修正 `write writes` 等病句及过时尾注，确保所有模式说明与实际行为 100% 一致。
2. **`PERM-07` [Quick-Win] 危险审批卡明示确认键并统一中英文提示语种**：
   - 修复危险审批卡对视觉用户隐藏确认快捷键的问题（明确呈现确认键与取消键，兼容非 CSI-u 终端提示），消除同一张审批卡中英文混杂割裂的现象。
3. **`PERM-08` [Quick-Win] 消除 `workspace` 默认模式对开发环境变量与引号内字面量的过度误报**：
   - 在 `workspace` 默认安全模式下，放行常见良性开发环境变量前缀（如 `RUST_BACKTRACE=1`、`RUST_LOG=...`、`NO_COLOR=1`、`CARGO_TERM_COLOR=always`、`CI=true` 等，仍严禁 `LD_PRELOAD`/`DYLD_INSERT_LIBRARIES`/`PATH` 劫持等危险变量），并修复命令词法/语法分析中把单/双引号字符串字面量内的 `eval`/`exec`（如 `rg "eval(" src/`、`git commit -m "fix exec"`）误判为真实命令执行的高频误报！补齐正反红队用例（真实 `eval`/`exec` 必须继续 100% 拦截！）。

## 3. 验收命令（全部必须退出 0）
```bash
CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo fmt -p kiana-permissions -- --check
CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo clippy -p kiana-permissions --all-targets -- -D warnings
CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo nextest run -p kiana-permissions --test-threads 4
python3 scripts/check_architecture.py --check-ratchet --check-serde
python3 scripts/check_cpo_redlines.py --check
```
