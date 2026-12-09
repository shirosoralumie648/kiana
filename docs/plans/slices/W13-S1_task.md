# Slice W13-S1: `kiana-coding-agent` — 接通 `kiana connect` 真实出站 WSS 远控 + `kiana sync` 双层配置/四层记忆同步 CLI + `kiana login --ephemeral --device-code` + Clippy 清零

## 背景与范围
- 负责 crate：`crates/kiana-coding-agent`（**在 W12-S1 与 W10-S2 / W9-S5 完成后执行；严禁修改任何其他 crate 或 `Cargo.toml`/`Cargo.lock`**；零新增外部依赖！）。
- **绝对禁止**任何 git 写操作（禁止 `git commit`/`checkout`/`reset`/`stash`/`clean`）。
- **重要**：严禁破坏既有 `--help` 黄金快照测试、`args.rs` 测试、`cli_smoke.rs` 与 `ephemeral_zero_trace.rs` 零落盘保证！
- **严禁**使用 `serde_json::to_string` / `to_string_pretty` / `to_vec` / `to_writer`；统一走 `kiana_json`。

## 必须完成的 4 项具体任务

### 任务 1：打通 `kiana connect` 实时出站 WSS 远控模式（`crates/kiana-coding-agent/src/connect_cli.rs`）
- 保留既有 `--dry-run --json`、`--help` 与全部安全校验完全不变；
- 去掉原先“live remote control requires Mesh frame I/O support”的占位报错，接入 W12-S1 交付的 `kiana_rpc_print::mesh_client::run_mesh_live_session`：
  - 新增 `--token-env <ENV_VAR>`（默认 `KIANA_MESH_TOKEN`，严禁把 token 放到命令行明文参数，读取后交由内存 `MeshLiveSessionConfig` 并在结束时清零）与 `--max-reconnects <N>`；
  - 默认实连模式使用 fail-closed 本地受限执行器与默认拒绝高危 Step-Up 审批器（除非显式 `--auto-approve-readonly` 只放行白名单目录内只读查看，写/执行始终须可信本机审批）；
  - 实连支持优雅响应 Ctrl-C / `CancellationToken` 退出并输出 JSON/文本运行摘要；
  - 在 `crates/kiana-coding-agent/tests/connect_cli.rs` 补充真实端到端测试（连接本地回环 mock WebSocket 中继完成握手、只读任务分发回执与越界拦截；沙箱若禁 TCP bind 则兼测内存/错误路径，宿主机 Grand Gate II 实跑真 TCP！）。

### 任务 2：新增 `kiana sync` 子命令（`crates/kiana-coding-agent/src/sync_cli.rs` ≤ 320 行）
- 在 `lib.rs` 导出 `pub mod sync_cli;` 并在 `app/subcommands.rs` 接入 `Some("sync")`；
- 复用 `kiana_config::config_sync_engine`（W10-S2）与既有 `kiana_config::cloud_sync`：
  - 支持 `kiana sync status [--json]`、`kiana sync plan [--json]`、`kiana sync check-isolation [--json]`、`kiana sync --help`；
  - 明确报告双层配置（`account-settings.json` 便携层 vs `device-settings.json` 本机层，`trust.json` 永不同步）与四层记忆（`Account`/`Project`/`Device`/`Ephemeral`）的出站隔离检查结果，`--offline` / `--ephemeral` 模式下严格报告零出站/零写盘，JSON 走 `kiana_json::js_object::stringify`；
  - 新增集成测试 `crates/kiana-coding-agent/tests/sync_cli.rs`。

### 任务 3：补齐 `kiana auth device-code` / `--ephemeral` 扫码配对计划支持（独立轻量模块 `crates/kiana-coding-agent/src/device_auth_cli.rs` ≤ 260 行）
- 实现对齐 `cloud/kiana-worker/src/device_auth.ts`（W9-S7）的客户端协议封装（`DeviceAuthStartRequest` / `DeviceAuthPollResponse` / 指数轮询退避 / 一次性领取后严格注入 `EphemeralSessionGuard` 内存凭证库、零落盘、Drop `write_volatile` 擦零！）与测试 `crates/kiana-coding-agent/tests/device_auth_cli.rs`（验证内存凭证零落盘与 410/403/202 协议状态机）。

### 任务 4：清零 `kiana-coding-agent --lib --bins` 全部 Clippy `-D warnings` 告警
- 运行 `cargo clippy -p kiana-coding-agent --lib --bins --no-deps -- -D warnings` 确保 **退出码 0（零警告）**！

## 统一增量编译环境变量与验收命令（必须全部执行并记录真实输出）
```bash
export CARGO_INCREMENTAL=1
export RUSTC_WRAPPER=
export CARGO_TARGET_DIR=/data/cargo-target
export CARGO_BUILD_JOBS=4

cargo fmt -p kiana-coding-agent -- --check
cargo check -p kiana-coding-agent --all-targets
cargo clippy -p kiana-coding-agent --lib --bins --no-deps -- -D warnings
cargo nextest run -p kiana-coding-agent --test connect_cli --test sync_cli --test device_auth_cli --test ephemeral_zero_trace --test args --test-threads 4
python3 scripts/check_architecture.py
```

完成后将详细的中文结果报告写入 `docs/plans/slices/W13-S1_result.md`。
