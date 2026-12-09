# Slice `R1a-S1`: 消除 `ResultObject` `E0063` 编译断裂并恢复全工作区编译（兼容冻结）

## 1. 严格边界与禁令
- **唯一可修改路径**：`crates/kiana-rpc-print/**`、`crates/kiana-coding-agent/**`（仅编译适配，如有需要）、`docs/plans/slices/R1a-S1_result.md`。
- **绝对禁止修改**：任何 `Cargo.toml`、`Cargo.lock`、`crates/kiana-headless-protocol/**` 既有契约或其他无关 crate；禁止任何 `git` 写操作。
- **权威依据**：
  - `docs/plans/slices/W24-S1_result.md` §宿主集成状态（明确指出 `kiana-rpc-print/src/print_mode.rs` 两处 `ResultObject` 字面量缺字段报 `E0063`）
  - `docs/plans/plan/2026-12-04-V1-UIUX-AND-RELEASE-EXECUTION-PLAN.md` Batch 0 `R1a-S1`

## 2. 核心整改清单
1. **修补 `crates/kiana-rpc-print/src/print_mode.rs`（约 L1490 / L1550）及其他任何因 `W24-S1` `ResultObject` 新字段（`error_code` / `error_category` / `exit_code` / `duration_ms` / `query_id`）引起的全仓编译错误**：
   - 保证所有现有 `ResultObject` 构造补齐字段且旧 JSON golden 逐字节兼容（`None` 字段在写出时省略）；
   - 不在本切片强行塞入后期 W24-S4/S5 的完整 `initialize`/`call_host_tool` 大改造，聚焦“恢复全工作区 `--all-targets` 零错误编译 + 既有协议与 SDK 回归绿灯”。
2. **全仓编译与回归核验**：
   - 核验 `cargo check --workspace --all-targets` 退出 `0`；
   - 核验 `kiana-headless-protocol`、`kiana-rpc-print`、`kiana-sdk` 回归全绿；
   - 核验 `check_architecture.py --check-ratchet --check-serde` 退出 `0`（不引入任何新增 ratchet 超限）。

## 3. 验收命令（全部必须退出 0）
```bash
CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo fmt -p kiana-rpc-print -- --check
CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo check --workspace --all-targets
CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo clippy -p kiana-rpc-print --all-targets -- -D warnings
CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo nextest run -p kiana-headless-protocol -p kiana-rpc-print -p kiana-sdk --test-threads 4
python3 scripts/check_architecture.py --check-ratchet --check-serde
python3 scripts/check_cpo_redlines.py --check
```
将完整修改清单与验收命令实测结果写入 `docs/plans/slices/R1a-S1_result.md`。
