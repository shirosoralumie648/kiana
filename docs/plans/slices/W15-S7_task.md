# Slice W15-S7: `kiana-env-client` — 清零 P0 (`ENV-CLI-002/003`) + 修复 EOF 30s 假死/帧上限 (`ENV-CLI-004/007`) + `SWE-ReX` `Deployment` 抽象

## 背景与范围
- 负责 crate：`crates/kiana-env-client`（**严禁修改任何其他 crate、根 `Cargo.toml` 或 `Cargo.lock`**）。
- **绝对禁止**任何 git 写操作（禁止 `git commit`/`checkout`/`reset`/`stash`/`clean`）。
- **权威输入**：实施前必先完整阅读 `reports/crate-gap-audit/kiana-env-client.md` 与 `reports/crate-gap-audit/01-frontier-papers-and-new-repos.md`（§4 `SWE-ReX`）。
- **建筑约束**：新文件 ≤ 600 生产行，新函数 ≤ 120 行，老文件不超出 `.config/arch-ratchet.json` 基线；严禁使用 `serde_json::to_string`。

## 必须完成的任务
1. **`ENV-CLI-003` [P0]：打破 `Connection` 强引用闭环，实现 RAII `Drop` 与事件驱动退出**
   - 将 `Connection` 拆分为持所有权的外层句柄（实现 `impl Drop` 自动触发 teardown/close 终止 SSH 子进程）与后台任务仅持 `Weak<Inner>` 的弱引用结构，彻底根除 SSH 进程与后台任务永久泄漏；
   - 用事件驱动 `tokio::select!` + `child.wait()` 替换 `20ms` `try_wait()` 忙轮询，补充 SIGTERM → SIGKILL 升级清理；
   - 为 `Handle`/Reader/`RemoteWatcher`/`RemoteTerminal` 补充 Drop 清理保证。
2. **`ENV-CLI-002` [P0]：补齐远端沙箱策略声明与敏感凭据环境脱敏**
   - 在协议 `hello.features` 与 `RemoteExecutionEnvOptions` / `exec_body` 扩展可选远端沙箱策略字段（可写根、只读保护子路径、禁网策略、严格 fail-closed 开关）与默认剥离高危凭据/加载器环境变量（`LD_PRELOAD`/`AWS_SECRET_ACCESS_KEY`/`OPENAI_API_KEY` 等，默认 `inherit_env = false` 或显式白名单）；
   - 保持既有公开 API 向后兼容。
3. **`ENV-CLI-004`/`007` [P1]：修复 `read_stdout` EOF 30s 假死与帧发送校验**
   - 修复 `connection.rs` `read_stdout` 遇 `Ok(0)` / `Err(_)` 时主动触发 `teardown`（彻底消除 30s 假死窗口！）；
   - 在 `begin_send` / `frame` 校验 `9 + body.len() + payload.len() <= MAX_FRAME`（超限立即返回本地 `EINVAL` 不发坏帧），请求 ID 回绕跳过 `0` 并避开在途 ID，有界化内部通道。
4. **`SWE-ReX` `Deployment` 统一部署抽象（`crates/kiana-env-client/src/deployment.rs` ≤ 260 行）**：
   - 定义正交 `#[async_trait] pub trait Deployment: Send + Sync`（`start`/`stop`/`is_alive`/`kind`：`DeploymentKind::{Local, Ssh, Docker, MicroVm}`）与 `DeploymentLifecycleHook`，让 `SshDeployment` 实现该契约，为 Wave 19 `kiana-evals` 接入统一异步远端/容器后端铺路。

## 统一增量编译环境变量与验收命令（必须全部执行并记录真实输出）
```bash
export CARGO_INCREMENTAL=1
export RUSTC_WRAPPER=
export CARGO_TARGET_DIR=/data/cargo-target
export CARGO_BUILD_JOBS=4

cargo fmt -p kiana-env-client -- --check
cargo check -p kiana-env-client --all-targets
cargo clippy -p kiana-env-client --lib --bins --no-deps -- -D warnings
cargo nextest run -p kiana-env-client --test-threads 4
python3 scripts/check_architecture.py --check-ratchet --check-serde
```

完成后将详细的中文结果报告写入 `docs/plans/slices/W15-S7_result.md`。
