# Slice W5-S1: `kiana-ai` — DAG/WASM 门禁收口 + `new-api`/`sub2api` `UpstreamQuotaGateway` + `utils/validation.rs` 拆分

## 背景与范围
- 负责 crate：`crates/kiana-ai`（**严禁修改任何其他 crate 或顶层 `Cargo.lock`**）。
- **绝对禁止**任何 git 写操作（禁止 `git commit`/`checkout`/`reset`/`stash`/`clean`）。工作区包含约 320 个既有未提交改动（包括 `crates/kiana-ai/src/api/anthropic_messages.rs` 等），**严禁破坏或回退**。
- **严禁**新增外部 Cargo 依赖或修改 `Cargo.lock`；仅允许在 `crates/kiana-ai/Cargo.toml` 内把既有 `libc` 依赖迁移到 `[target.'cfg(not(target_arch = "wasm32"))'.dependencies]`。
- **严禁**在任何新增或修改的生产/协议路径使用 `serde_json::to_string` / `to_string_pretty` / `to_vec` / `to_writer`；统一使用 `kiana_json`。

## 必须完成的 4 项具体任务

### 任务 1：消除 `--check-dag` 违规（`crates/kiana-ai/tests/stream.rs:508`）
- `crates/kiana-ai/tests/stream.rs` 第 508 行存在包装函数 `fn format_js_number(value: f64) -> String`（被 `scripts/check_architecture.py --check-dag` 判定为重复声明）。
- 将调用处（约第 473 行 `text: format_js_number(result)`）改为直接调用 `kiana_json::js_num::format_js_number(result)`，删除 `fn format_js_number` 包装函数。

### 任务 2：让 `kiana-ai` 通过 `check_wasm_portability.py --strict-all`（7/7 全绿）
- 在 `crates/kiana-ai/Cargo.toml` 中，将 `[dependencies]` 下的 `libc = { workspace = true }`（连同其注释）移动到 `[target.'cfg(not(target_arch = "wasm32"))'.dependencies]`（位于 `[dependencies]` 之后、`[build-dependencies]` 之前）。
- 验证：
  1. `Cargo.lock` 无任何变更（`git diff Cargo.lock` 为空）；
  2. `python3 scripts/check_wasm_portability.py --strict-all` 返回 **7/7 PASS**；
  3. Linux（及 Windows 交叉目标如可用）下 `cargo check -p kiana-ai --all-targets` 零警告。

### 任务 3：新增 `crates/kiana-ai/src/api/upstream_gateway.rs`（`new-api` / `sub2api` 上游配额中转适配层）
- 与 `crates/kiana-sdk/src/gateway.rs` 与 `cloud/kiana-worker` 契约对齐，但 `kiana-ai` 不依赖 `kiana-sdk`，自行提供传输/适配模块：
  - 在 `crates/kiana-ai/src/api/mod.rs` 按字母序添加 `pub mod upstream_gateway;`（遵守 `api/mod.rs` 注释约束：仅加 `pub mod`，不插入 `use` 或初始化代码）。
  - 新文件 `crates/kiana-ai/src/api/upstream_gateway.rs`（严格 ≤ 400 行，单函数 ≤ 90 行，0 `serde_json::to_string`，0 内联大测试块；单元测试放 `crates/kiana-ai/tests/upstream_gateway.rs`）：
    - `UpstreamGatewayKind::{NewApi, Sub2Api, OpenAiCompatible}`，提供 `quota_path()`（`NewApi => Some("/api/usage/token/")`, `Sub2Api => Some("/v1/usage")`, `OpenAiCompatible => None`）与 `chat_completions_path() -> &'static str`（`"/v1/chat/completions"`）、`models_path() -> &'static str`（`"/v1/models"`）。
    - `UpstreamGatewayEndpoint`（`kind`, `base_url`, `channel_group: Option<String>`, `timeout_ms: u64`, `priority: u16`），提供 URL 安全校验：强制 `https://`，仅显式允许 `http://localhost` / `http://127.0.0.1` / `http://[::1]` 本地开发调试，拒绝内嵌 userinfo（`user:pass@`）或非法 scheme。
    - `UpstreamGatewaySecret` / `UpstreamGatewayHeaders`：校验 Bearer token 合法性，自定义 `Debug` / `Display` 必须脱敏（`<redacted>`），绝不把明文 API Key 打印到日志或错误中。
    - `UpstreamFailoverDecision::{RetryNextEndpoint, AbortAuthError, AbortClientError, Succeed}` + `classify_upstream_status(status: u16) -> UpstreamFailoverDecision`（402/429/500/502/503/504 触发故障切换，`401`/`403` 区分鉴权错误、`400`/`404`/`422` 为客户端错误）。
    - `UpstreamGatewayPool`：按 `(priority, index)` 排序维护主备端点与冷却时间（外部传入 `now_ms: u64` 保持纯确定性，无系统时钟耦合），提供 `select_endpoint(now_ms)`、`record_failure(endpoint_index, now_ms, status)`、`record_success(endpoint_index)`、`build_chat_request(...)`（用 `kiana_json::js_object::stringify` 序列化 JSON payload）。
    - `UpstreamQuotaSnapshot` + `parse_quota_snapshot(kind, body_str, checked_at_ms)`：兼容解析 `new-api`（`data.total_available` / `data.total_used` / `data.unlimited_quota`）和 `sub2api`（`remaining_quota` / `used_quota` / `currency_unit` / `rate_limit_rpm`）响应体。
  - 新增集成测试 `crates/kiana-ai/tests/upstream_gateway.rs`（覆盖 URL 校验、脱敏 Debug、new-api/sub2api 配额解析、429/503 failover 与冷却恢复、401 不盲切、kiana_json 序列化与非法 payload 拒绝）。

### 任务 4：纯结构拆分 `crates/kiana-ai/src/utils/validation.rs`（6,054 行 → 子模块目录）
- 将 `crates/kiana-ai/src/utils/validation.rs` 转为目录模块 `crates/kiana-ai/src/utils/validation/`（删除旧单文件 `validation.rs`，创建 `validation/mod.rs` 及按职责拆分的同级子模块；内联 `#[cfg(test)] mod tests` 提取到 `crates/kiana-ai/src/utils/validation/tests.rs`）。
- 严格遵守架构红线：
  - 每个新建生产 `.rs` 文件 ≤ **600 行**，每个函数 ≤ **120 行**（若原文件存在单个超过 120 行的函数，请在不改变任何语义/报错文案的前提下拆出清晰的私有 helper）；
  - `tests.rs` 为纯测试文件（由 `#[cfg(test)] mod tests;` 挂载）；
  - 100% 保持原 `crate::utils::validation::*` 公开与 `pub(crate)` 签名、类型、错误文案、边界行为不变；
  - 所有新建/修改文件零 `rustfmt` 差异（运行 `cargo fmt -p kiana-ai -- --check` 通过）。

## 统一增量编译环境变量与验收命令（必须全部执行并记录真实输出）
```bash
export CARGO_INCREMENTAL=1
export RUSTC_WRAPPER=
export CARGO_TARGET_DIR=/data/cargo-target
export CARGO_BUILD_JOBS=4

cargo fmt -p kiana-ai -- --check
cargo check -p kiana-ai --all-targets
cargo clippy -p kiana-ai --lib --tests -- -D warnings
cargo nextest run -p kiana-ai --test upstream_gateway --test stream --test anthropic_prefix_cache_breakpoints --test-threads 4
cargo nextest run -p kiana-ai --lib validation --test-threads 4
python3 scripts/check_wasm_portability.py --strict-all
python3 scripts/check_architecture.py --check-ratchet --check-serde --check-dag
git diff Cargo.lock
```
（注意：沙箱内无网络且禁止本地 TCP bind，若 `stream` 测试中有依赖外部 API key 的用例会自动跳过；`validation` 与 `upstream_gateway` 为纯内存测试必须 100% 通过。注意观察 `check_architecture.py --check-dag` 输出中应**不再出现** `crates/kiana-ai/tests/stream.rs`！）

完成后将详细的中文结果报告写入 `docs/plans/slices/W5-S1_result.md`。
