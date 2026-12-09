# Slice W8-S1: `kiana-coding-agent` — 清零 `--check-hygiene` + `Args::offline` 收口 + `--ephemeral` 零残留临时登录 + `kiana connect` 免 SSH 远控 CLI + `app.rs` 纯结构拆分

## 背景与范围
- 负责 crate：`crates/kiana-coding-agent`（**严禁修改任何其他 crate 或 `Cargo.toml`/`Cargo.lock`**）。
- **绝对禁止**任何 git 写操作（禁止 `git commit`/`checkout`/`reset`/`stash`/`clean`）。
- **重要**：`crates/kiana-coding-agent` 当前工作区存在多个既有未提交本地改动（含 `src/app.rs`、`src/cli/args.rs` 等），**必须基于磁盘上当前最新内容进行改动与拆分，100% 保留全部既有修复与黄金测试，严禁回退**！
- **严禁**新增外部 Cargo 依赖；**严禁**使用 `serde_json::to_string` / `to_string_pretty` / `to_vec` / `to_writer`（统一走 `kiana_json`）。

## 必须完成的 5 项具体任务

### 任务 1：清零全仓最后 1 处 `--check-hygiene` 违规
- 删除空文档骨架文件 `crates/kiana-coding-agent/src/source_resolver.rs`。
- 从 `crates/kiana-coding-agent/src/lib.rs` 移除 `pub mod source_resolver;` 及其顶部注释中对 `source_resolver` 骨架的说明（检查仓内若有任何测试或文档引用 `source_resolver` 一并同步）。
- 验证 `python3 scripts/check_architecture.py --check-hygiene` 返回 **`[PASS] hygiene`（全仓 0 违规）**！

### 任务 2：收口 `Args::offline` 死字段
- 在 `crates/kiana-coding-agent/src/cli/args.rs` 中更新 `pub offline: bool` 的过时注释（不再标注“死字段：main 不读取它”）。
- 在启动路径 `app` 中，让离线判断消费解析后的 `parsed.offline`（同时保留对早期原始 argv `--offline` 与 `offline_from_env()` 的一致语义，确保 `doctor --offline`、RPC/IDE 启动前跳过网络行为 100% 保持且不破坏任何已有测试）。

### 任务 3：实现 `--ephemeral` 零残留临时登录模式（CLOUD-W5.5）
- 在 `crates/kiana-coding-agent/src/cli/args.rs` 中新增 `pub ephemeral: bool` 字段，在 `parse_args` 中解析 `--ephemeral`（**注意**：修改前请先核对 `tests/args.rs` 与 `tests/cli_smoke.rs` 是否对 `--help` 逐字快照；若存在逐字快照，请确保不破坏既有 `--help` 黄金测试，或同步检查帮助输出）。
- 新增独立小模块 `crates/kiana-coding-agent/src/ephemeral.rs`（≤ 250 行，单函数 ≤ 80 行，0 `serde_json::to_string`）：
  - 定义 `EphemeralSessionGuard` / `EphemeralPolicy`：启用 `--ephemeral` 时强制进程进入纯内存无落盘会话（禁止写入凭证文件 `auth.json`、历史/会话 JSONL、记忆文件、设备私钥与日志缓存），同时禁用非必要的遥测上报（`TelemetryPrivacyTier::Off` 对齐），退出时自动清零内存中的临时会话令牌与环境变量；
  - 在 `app` 启动路径接入 `--ephemeral`（自动等价激活无持久化会话语义 `--no-session` 并阻断凭证落盘），在 `lib.rs` 导出 `pub mod ephemeral;`。
- 新增集成测试 `crates/kiana-coding-agent/tests/ephemeral_zero_trace.rs`：**文件系统 diff 测试** — 在临时干净 `HOME` / `KIANA_AGENT_DIR` 目录中验证 `--ephemeral` 模式下认证/会话/内存凭证路径在执行前后对目标目录的磁盘文件集合 **零新增、零修改**！

### 任务 4：实现 `kiana connect` 免 SSH 出站 WSS 远控 CLI 子命令（CLOUD-W6）
- 新增模块 `crates/kiana-coding-agent/src/connect_cli.rs`（≤ 380 行，单函数 ≤ 90 行，0 `serde_json::to_string`），在 `lib.rs` 导出 `pub mod connect_cli;` 并在 `app` 顶层子命令分发中接入 `Some("connect")`（参考 `protocol_cli` / `stats_cli` 分发风格）。
- 复用 `kiana_rpc_print::mesh_client`（W7-S5 新增）：
  - 解析子命令参数：`kiana connect [--relay <wss://...>] [--device-id <id>] [--allow-root <dir>]... [--ceiling-readonly] [--allow-write] [--allow-execute] [--allow-network] [--require-e2ee] [--ephemeral] [--dry-run] [--json] [--help]`；
  - 校验安全约束：默认 **fail-closed 只读天花板**（除非显式 `--allow-write` / `--allow-execute`），强制 `wss://`（仅允许显式回环 `ws://127.0.0.1`/`localhost` 供本地调试），`--ephemeral` 模式下拒绝持久化设备身份；
  - `--help` 输出清晰使用说明；`--dry-run`（含 `--json`）输出经 `kiana_json::js_object::stringify` 序列化的规范化连接计划（含脱敏 endpoint、有效权限天花板、白名单根目录、`require_e2ee`、`ephemeral`），便于离线/CI 端到端校验而无需公网中继。
- 新增集成测试 `crates/kiana-coding-agent/tests/connect_cli.rs`（覆盖 `--help`、`--dry-run --json`、fail-closed 默认只读天花板、非回环明文 `ws://` 拒绝、`--require-e2ee`、`--ephemeral`、越界/非法根目录拒绝）。

### 任务 5：纯结构拆分 `crates/kiana-coding-agent/src/app.rs`（4,848 行 → 子模块目录）
- 将 `crates/kiana-coding-agent/src/app.rs` 转为目录模块 `crates/kiana-coding-agent/src/app/`（删除旧单文件 `src/app.rs`，创建 `src/app/mod.rs` 及按职责拆分的清晰子模块，如 `bootstrap.rs`、`subcommands.rs`、`auth_dispatch.rs`、`session_runtime.rs`、`modes.rs` 等；内联 `#[cfg(test)] mod tests` 移至 `src/app/tests.rs`）。
- 严格遵守架构红线：
  - 所有新建生产子模块（含 `mod.rs`）均 ≤ **600 行**（不含纯测试文件 `tests.rs`），每个生产函数 ≤ **120 行**；
  - 100% 保持 `kiana_coding_agent::app::*` 公开与 `pub(crate)` API、启动顺序、退出码与所有 CLI 黄金测试不变；
  - 零 `rustfmt` 差异，零 `rustdoc` 断链警告。

## 统一增量编译环境变量与验收命令（必须全部执行并记录真实输出）
```bash
export CARGO_INCREMENTAL=1
export RUSTC_WRAPPER=
export CARGO_TARGET_DIR=/data/cargo-target
export CARGO_BUILD_JOBS=4

cargo fmt -p kiana-coding-agent -- --check
cargo check -p kiana-coding-agent --all-targets
cargo nextest run -p kiana-coding-agent --test ephemeral_zero_trace --test connect_cli --test args --test cli_smoke --lib --test-threads 4
python3 scripts/check_architecture.py --check-ratchet --check-serde --check-hygiene --check-docs
git diff Cargo.lock
```

完成后将详细的中文结果报告写入 `docs/plans/slices/W8-S1_result.md`。
