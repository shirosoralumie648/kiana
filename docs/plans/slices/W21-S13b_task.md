# Slice `W21-S13b`: `kiana-evals` PRD Stage 0 Quick-Win 与 CPO 红线归零（`PM-05/06/07` + 0 CPO 红线）

## 1. 严格边界与禁令
- **唯一可修改路径**：`crates/kiana-evals/**` 与结果报告 `docs/plans/slices/W21-S13b_result.md`。
- **绝对禁止修改**：任何 `Cargo.toml`、`Cargo.lock` 或其他 crate 文件；禁止任何 `git` 写操作；禁止在生产/wire 路径使用 `serde_json::to_string`（统一 `kiana-json`）。
- **权威参考**：完整阅读 `reports/crate-pm-audit/kiana-evals.md` 与 `docs/specs/KIANA_MASTER_PRD_v2.md` §15.2 & §15.4 `kiana-evals` 行。

## 2. 核心整改清单（`PM-05/06/07` + 清零 `kiana-evals` 全部 11 处 CPO 静态红线）
1. **`PM-05` [Quick-Win] 移除反直觉强制 `--sandbox` 与 3 个静默失效死参数**：
   - 修复默认强制手敲 `--sandbox` 的摩擦；清理或真实接入那 3 个静默失效的 CLI 参数（对不再支持的参数给出清晰迁移报错而非静默吞掉）。
2. **`PM-06` [Quick-Win] 清除 Node/libuv 报错原文，补齐下一步可复制操作与产物路径提示**：
   - 替换 Node/libuv 底层报错文案，输出可读失败原因、产物/报告路径及下一步排查命令。
3. **`PM-07` [Quick-Win] 原生评测套件实时逐题进度打印与耗时/缓存汇总**：
   - 终结运行期全程静默假死：实时输出逐题序号、状态（PASS/FAIL/CACHED）与耗时，结束汇总清晰列出总通过率、总耗时、缓存命中与产物位置。
4. **清零 `crates/kiana-evals/src/**` 全部 11 处 CPO 静态红线命中**：
   - 将 `cli/commands.rs`、`cli.rs`、`docker/rust_runner.rs`、`native/cli.rs` 中的库内裸 `println!` 改为注入式 `Write` 输出流或显式合规 CLI 输出（验证 `python3 scripts/check_cpo_redlines.py --check --strict --json` 中 `crates/kiana-evals/` 违规数为 **0**！）。

## 3. 验收命令（全部必须退出 0）
```bash
CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo fmt -p kiana-evals -- --check
CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo clippy -p kiana-evals --all-targets -- -D warnings
CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo nextest run -p kiana-evals --test-threads 4
python3 scripts/check_architecture.py --check-ratchet --check-serde
python3 scripts/check_cpo_redlines.py --check
```
