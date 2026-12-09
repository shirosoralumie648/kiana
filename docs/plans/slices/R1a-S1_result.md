# R1a-S1 恢复工作区编译与协议兼容

## 修改清单

- [`crates/kiana-rpc-print/src/print_mode.rs`](../../../crates/kiana-rpc-print/src/print_mode.rs) 接入私有结果模块，原有面板命令和模型调用继续走各自的结果输出路径。
- [`crates/kiana-rpc-print/src/print_mode/result.rs`](../../../crates/kiana-rpc-print/src/print_mode/result.rs) 接收迁移的结果构造、终止状态和预算映射。面板命令和模型调用的两个 `ResultObject` 都把 `error_code`、`error_category`、`exit_code`、`duration_ms`、`query_id` 初始化为 `None`，沿用序列化器省略缺省字段的行为。根模块从 2,299 行生产代码降至 2,078 行，以满足现有 ratchet。
- [`crates/kiana-rpc-print/tests/headless_result_and_stream.rs`](../../../crates/kiana-rpc-print/tests/headless_result_and_stream.rs) 按既有协议断言无效流输入诊断，并验证原始畸形输入已脱敏。原有退出码、结果输出和终止行为断言继续覆盖同一路径。
- [`crates/kiana-rpc-print/tests/stdio_control.rs`](../../../crates/kiana-rpc-print/tests/stdio_control.rs) 验证 stdio 和 MCP 权限响应可以省略 `updatedInput`，同时检查缺少响应体和数组形式的非法 `updatedInput` 仍被拒绝。下游断言漂移见 [W20-S9](W20-S9_result.md)。

## 验收实测

```bash
export CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4
cargo fmt -p kiana-rpc-print -- --check
cargo check --workspace --all-targets
cargo clippy -p kiana-rpc-print --all-targets -- -D warnings
INSTA_UPDATE=no cargo nextest run -p kiana-headless-protocol -p kiana-rpc-print -p kiana-sdk --test-threads 4
python3 scripts/check_architecture.py --check-ratchet --check-serde
python3 scripts/check_cpo_redlines.py --check
```

| 验收项 | 实测结果 |
| --- | --- |
| RPC 格式检查 | 退出 `0`。 |
| 全工作区全目标编译检查 | 退出 `0`。首次全量检查报告 37 个 crate，最终版本增量复跑也退出 `0`。 |
| RPC 全目标 Clippy | 退出 `0`，`-D warnings` 检查通过。 |
| 三套 Nextest 回归 | 最终退出 `0`。42 个测试二进制合计 449 项通过、0 项失败、26 项按默认配置跳过。`kiana-headless-protocol` 54 项，`kiana-rpc-print` 326 项，`kiana-sdk` 69 项。 |
| 架构与 Serde | 退出 `0`，两项通过，共扫描 2,242 个文件。 |
| CPO 红线 | 退出 `0`，发现 101 处存量匹配，新增 0 处。 |

首次 Nextest 运行有 448 项通过、1 项失败。失败项 `stdio_control_allow_updated_input_and_deny_interrupt` 的旧断言拒绝省略 `updatedInput`。按既有协议补齐成功断言和非法输入覆盖后，全量复跑通过。

旧协议文件 `result_success.jsonl`、`result_budget.jsonl`、`rpc_client/command_bodies.json`、`rpc_server/records.json` 均与 `HEAD` 的 Git blob 逐字节相同。`result_success_exact` 和 `result_budget_exact` 验证字节、键序、行尾换行及旧帧解析后的重编码。`protocol_v3_legacy_compat` 的旧请求、响应字节和分派回归通过。

本切片代码和测试改动均位于 `kiana-rpc-print`。实测根 `Cargo.toml`、`Cargo.lock` 和 `.config/arch-ratchet.json` 的 SHA-256 在执行前后一致。

## 双仓里程碑提交切点

以下是待用户授权的内部基线。实盘中主仓位于 `integration-hardening`，HEAD 为 `f2831ea6a3ae868f52fd2492042db1c73f8825d8`，工作树含多切片在途改动。`../kiana-cloud` 指向尚无提交的 `main`，实盘有 120 个未跟踪文件。依据 [Batch 0 执行计划](../plan/2026-12-04-V1-UIUX-AND-RELEASE-EXECUTION-PLAN.md)、[R0-S2 对账](R0-S2_result.md)与[发布治理 §2.1](../../release/RELEASE_ROADMAP_AND_GOVERNANCE.md#21-清理-2120-条未提交脏工作树的标准收口流程)。

| 顺序 | 提交切点 | 纳入内容与放行条件 |
| --- | --- | --- |
| 1 | `kiana-cloud` 首个内部基线提交 | 审阅 `worker/`、`web/`、`deploy/`、`docs/` 和根项目文件的逐文件清单。对待切内容执行云仓测试及 Web 构建检查，通过后记录首个 commit SHA。 |
| 2 | `kiana` 集成分支内部基线提交 | 以 R0 台账选取 Phase I–III 和已核对的 Phase IV 产物。把 W24-S1 的协议增量和本报告列明的 R1a-S1 改动放在同一可构建提交。按切片归属核对共享文件的各处差异，尤其是 `headless_result_and_stream.rs` 中既有的取消帧测试改动。根据 R0 回执逐项审阅 durable、core、mcp 三个范围。对实际待提交文件集合重跑本报告的验收命令。 |
| 3 | 配对并启用主干 PR 门禁 | 双仓验收通过后，给主仓基线打内部快照 tag，在配对记录中填写双方完整 SHA、WASM 内核协议版本与四层记忆同步 Schema 版本。随后保护 `main`，后续切片使用独立短期分支，合入需 `gate-check` 通过及至少一份独立审核。 |

本次通过只读 Git 命令盘点双仓并记录切点。配对 SHA、云仓验收、提交、tag 和主干保护待后续授权执行。
