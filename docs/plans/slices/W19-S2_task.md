# Slice `W19-S2`: `kiana-host` P0 跨平台宿主机/解除强制离线禁扩展/Fail-Closed 项目信任 + Writer Lease + ACP 暴露

## 1. 严格边界与禁令
- **唯一可修改路径**：`crates/kiana-host/**` 与结果报告 `docs/plans/slices/W19-S2_result.md`。
- **绝对禁止修改**：任何 `Cargo.toml`、`Cargo.lock` 或其他 crate 文件（注意：`agent-client-protocol` 与 `agent-client-protocol-schema` 已预置在 `crates/kiana-host/Cargo.toml` 中！）；禁止任何 `git` 写操作；禁止在生产/wire 路径使用 `serde_json::to_string` 等（统一用 `kiana-json`）。
- **前置依赖**：`kiana-coding-agent`（`W18-S4`）、`kiana-rpc-print`（`W18-S3`）、`kiana-session`（`W18-S1`）、`kiana-core`（`W15-S6`）、`kiana-config`（`W16-S4`）、`kiana-extensions`（`W17-S3`）均已完成；可阅读 `reports/crate-gap-audit/kiana-host.md`。

## 2. 核心整改清单（P0 全清 + 高 ROI P1 + ACP 暴露）
1. **`KIANA-HOST-001` [P0 Platform Compat] 实现 Windows 跨平台宿主支持 + 修复 macOS `ProcessGroup::reap` 升级 SIGKILL**：
   - 将平台相关逻辑清晰拆分为 `src/sys/{mod.rs, unix.rs, windows.rs}`：
     - 令牌生成彻底移除 `/dev/urandom` 硬编码，改用跨平台安全随机源（如 `getrandom` / 标准安全随机）；
     - 移除 `lib.rs` 中非 Unix 下 `kiana-host requires Unix stdio and writer leases` 的直接失败存根！实现跨平台 stdio 传输（Windows 用标准 tokio/专用线程异步 stdio + `tokio::signal::ctrl_c` + Win32 `JobObject` `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`）；
     - 必须通过 `cargo check -p kiana-host --target x86_64-pc-windows-msvc` 零错误零警告！
   - 修复 macOS (`#[cfg(not(target_os = "linux"))]`) 的 `ProcessGroup::reap`：先向进程组发 `SIGTERM`，等待短窗并 `waitpid(WNOHANG)` 轮询回收，超时后对进程组与追踪子进程升级 `SIGKILL`，绝不永久遗留 `SIG_IGN` 或僵尸进程！
2. **`KIANA-HOST-002` [P0 Functionality] 移除 `KIANA_OFFLINE=1` 硬编码与无条件 `no_extensions = true`，补齐凭据/代理/扩展装配**：
   - 立即删除 `crates/kiana-host/src/main.rs` 中 `unsafe { std::env::set_var("KIANA_OFFLINE", "1") }` 的硬编码！改为遵循用户环境/设置或显式 `--offline` CLI 标志（启动期模型目录刷新保持非阻塞后台策略）。
   - 移除硬编码 `no_extensions = true`（改为显式可选 `--no-extensions` 标志），在 `LocalSet` 中装配 `ExtensionHost::new()`（失败记录诊断而非静默瘫痪），并在项目信任门控下初始化 `ModelRuntime` 凭据设置、HTTP 代理/TLS 配置及默认 MCP 沙箱。
3. **`KIANA-HOST-003` [P0 Security] Fail-Closed 项目信任（Project Trust）校验**：
   - 在 `open_runtime` 构造 `CreateAgentSessionServicesOptions` 前，必须通过 `ProjectTrustStore` 查询 `--cwd` 的持久化信任决策：
     - 当存在 `has_trust_requiring_project_resources(cwd)` 且未显式受信任时，以 `SettingsManagerCreateOptions { project_trusted: Some(false) }` **Fail-Closed** 构造 `SettingsManager`；
     - 依据信任状态安装默认 MCP 沙箱并禁止未信任工作区自动加载项目级扩展/钩子/MCP 配置！
     - 在宿主状态/握手信息中清晰反映 `workspace_trusted` 状态。
4. **`KIANA-HOST-004` & `KIANA-HOST-005` & `KIANA-HOST-006` [P1 Architecture/Correctness/Observability]**：
   - 将 `SessionWriterLease` 与活跃会话生命周期绑定（支持会话切换/关闭时释放旧 lease、避免僵尸锁泄漏）；
   - 尽可能消费 `W18-S3` 提供的无副作用 `RpcServer` 入口，减少或消除脆弱的双管道 + SIGTERM 轮询抢夺；
   - 加固 `logging.rs`：`Diagnostics` 输出带 ISO8601 时间戳/级别/PID 并互斥防交错，完善 `install_panic_hook` 捕获 `panic.location()`、线程名与脱敏堆栈。
5. **ACP 暴露**：
   - 为 `kiana-host` CLI 增加 `--protocol acp`（或 `--acp`）模式，经由 `kiana_rpc_print::acp::run_acp_stdio(...)` 对外提供标准 ACP stdio 服务！

## 3. 测试与验收（全部必须通过）
- 补充全面单测与安全回归测试：
  1. `KIANA-HOST-001`：Windows MSVC 交叉检查零警告通过；跨平台安全令牌生成不依赖 `/dev/urandom`；macOS/Unix 进程组回收超时升级逻辑单测；
  2. `KIANA-HOST-002`：默认启动不再强设 `KIANA_OFFLINE=1`；支持 `--offline` 与 `--no-extensions` 显式开关；
  3. `KIANA-HOST-003`：对包含 `.kiana/settings.json` / `.kiana/hooks` / `.mcp.json` 的未信任临时目录，验证宿主启动严格 fail-closed（`project_trusted == false`），拒绝加载项目级危险配置；对已信任目录则放行；
  4. `KIANA-HOST-004/006`：会话切换释放旧 lease 测试；Panic hook 记录位置与线程名测试；`--protocol acp` 参数解析测试。
- 架构与代码规范：遵守 `.config/arch-ratchet.json`；零 Clippy 告警。
- 必须执行并记录退出码：
  ```bash
  CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo fmt -p kiana-host -- --check
  CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo check -p kiana-host --target x86_64-pc-windows-msvc
  CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo clippy -p kiana-host --all-targets -- -D warnings
  CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo nextest run -p kiana-host --test-threads 4
  python3 scripts/check_architecture.py --check-ratchet --check-serde
  ```
- 将完整中文结果报告写入 `docs/plans/slices/W19-S2_result.md`。
