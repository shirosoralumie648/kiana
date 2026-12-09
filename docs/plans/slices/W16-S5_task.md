# Slice W16-S5: `kiana-hooks` — 清零 2 项安全 P0 (`HOOK-001/002`) + **OAP (`2603.20953`)** `Enforcing` Fail-Closed + 异步/HTTP 钩子加固 (`HOOK-005/006/007`)

## 背景与范围
- 负责 crate：`crates/kiana-hooks`（**严禁修改任何其他 crate、根 `Cargo.toml` 或 `Cargo.lock`**）。
- **绝对禁止**任何 git 写操作（禁止 `git commit`/`checkout`/`reset`/`stash`/`clean`）。
- **权威输入**：实施前必先完整阅读 `reports/crate-gap-audit/kiana-hooks.md` 与 `reports/crate-gap-audit/01-frontier-papers-and-new-repos.md`（§2.6 论文 `2603.20953` OAP Fail-Closed）。
- **建筑约束**：新文件 ≤ 600 生产行，新函数 ≤ 120 行，老文件不超出 `.config/arch-ratchet.json` 基线；严禁使用 `serde_json::to_string`。

## 必须完成的任务
1. **`HOOK-001` [P0 · `TrustHasher` 遗漏安全字段导致内容审批绕过与密钥窃取]**：
   - 将 `TrustHasher::HASH_VERSION` 升级至 `2`；
   - 在 `src/trust.rs::TrustHasher::hash` 中将全部安全语义字段纳入规范哈希（经 `kiana_json::canonical::stringify_canonical_lexical`）：HTTP 必含规范排序后的 `headers` 与 `allowedEnvVars`（含 `allowed_env_vars` 归一化）、Prompt 必含 `model`、Command 必含 `async`/`asyncRewake` 与 `enforcement`/`on_failure` 字段！
2. **`HOOK-002` [P0 · `PreToolUse` Prompt Hook `{"ok": true}` 误签发 `Allow` 绕过 `Ask`]**：
   - 修复 `src/runner/prompt.rs:59-76`：`Ok((true, _))` 仅在 `HookEvent::PermissionRequest` 时签发 `HookDecision::Allow`，在 `PreToolUse` 及其他事件上一律保持 `HookDecision::Passthrough`（绝不绕过权限层人工 `Ask`！）；
   - `Ok((false, _))` 尊重 `event.blocks_on_exit_two()` 语义而非无条件越权阻断。
3. **`HOOK-007` + 论文 `2603.20953` (OAP)：区分 `Advisory` vs `Enforcing` 钩子与永不降级 Managed Deny**
   - 在 handler 配置层引入 `HookEnforcement::{Advisory, Enforcing}`（以及 `on_failure: HookFailurePolicy::{Warn, Block}`，Managed/Policy 策略钩子支持 `Enforcing` / `Block`）：`Enforcing` 钩子超时、启动失败、崩溃、非 2xx 或畸形 JSON 一律 **Fail-Closed 返回 `Deny`**；
   - 在 `src/runner/audit_merge.rs::apply_decision` 中永久豁免 `source.is_managed()`（`Managed`/`Policy`）不受 `max_denies_per_turn` 降级为 `Ask` 的影响——恶意循环重试永不可逼迫托管硬拒绝降级！
4. **`HOOK-005`/`006` [P1]：HTTP Hook 支持 `if`/`once`/`statusMessage` + 异步 Hook 并发有界与优雅关闭**
   - 修复 `src/config/handlers.rs::parse_http` 不再静默丢弃 `if`/`once`/`statusMessage`（完整接入 `HttpHookConfig` 校验与求值！）；
   - 重构 `src/runner/async_hooks.rs` 为有界并发 `Semaphore` + 有界待处理队列 + `pub async fn shutdown(&self)` 优雅回收，并修复 `once` 并发占位竞态（仅成功完成时标记 `consumed_once`）！

## 统一增量编译环境变量与验收命令（必须全部执行并记录真实输出）
```bash
export CARGO_INCREMENTAL=1
export RUSTC_WRAPPER=
export CARGO_TARGET_DIR=/data/cargo-target
export CARGO_BUILD_JOBS=4

cargo fmt -p kiana-hooks -- --check
cargo check -p kiana-hooks --all-targets
cargo clippy -p kiana-hooks --lib --bins --no-deps -- -D warnings
cargo nextest run -p kiana-hooks --test-threads 4
python3 scripts/check_architecture.py --check-ratchet --check-serde
```

完成后将详细的中文结果报告写入 `docs/plans/slices/W16-S5_result.md`。
