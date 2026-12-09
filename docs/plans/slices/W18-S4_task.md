# Slice `W18-S4`: `kiana-coding-agent` P0 Cron/Ephemeral 安全封堵 + 冷启动快路径 + `--serve`/ACP/TLS 接线

## 1. 严格边界与禁令
- **唯一可修改路径**：`crates/kiana-coding-agent/**` 与结果报告 `docs/plans/slices/W18-S4_result.md`。
- **绝对禁止修改**：任何 `Cargo.toml`、`Cargo.lock` 或其他 crate 文件；禁止任何 `git` 写操作；禁止在生产/wire 路径使用 `serde_json::to_string` 等（统一用 `kiana-json`）。
- **前置依赖**：`kiana-interactive`（`W18-S2`）、`kiana-rpc-print`（`W18-S3`）、`kiana-session`（`W18-S1`）、`kiana-core`（`W15-S6`）均已完成；可阅读 `reports/crate-gap-audit/kiana-coding-agent.md`。

## 2. 核心整改清单（P0 全清 + 高 ROI P1 + 跨 Crate 接线）
1. **`CA-01` [P0 Security] 无人值守 Cron 全面安全封堵**：
   - `cron/runner.rs`：`spawn_managed_script` 必须统一消费 `settings.sandbox` + CLI `--sandbox` 解析出的 `SandboxManager`（不再仅靠已废弃的 `KIANA_SANDBOX_POLICY` 环境变量，默认无人值守脚本 fail-closed 启用沙箱！），严格校验 `cron_root`/`jobs`/`scripts` 权限（处理 `set_permissions` 错误而非 `let _ = ...`）。
   - `cron/store.rs` & `cron/runner.rs`：
     - `CronJob::validate` 与 `execute_cron_turn` 严格校验 `context_from`：禁止任意绝对路径或 `..` 穿越读取，仅允许指向受管 sessions 目录内的合法 session ID/文件并校验无符号链接逃逸；
     - 为 `<managed-script-output>` 做 XML/边界标签转义防提示注入；
     - 每个 Cron job 在**独立隔离会话 + 真正绑定 `job.workdir` 的受限沙箱/只读或白名单权限 + 显式 wall-clock/turns 预算**下执行，严禁直接复用/污染交互主会话 `session.clone()`！
   - 仅允许全局/用户级配置指定 `cron.dir` 或开启 `cron`（严禁项目层 `.kiana/settings.json` 覆盖 `cron.dir` 或自动激活后台 Cron）。
   - `cron/time.rs`：非 Unix 平台接入 `chrono` 本地时区偏移而非恒返回 `None`。
2. **`CA-02` [P0 Security] 彻底封堵 `--ephemeral` 临时模式逃逸与凭据泄漏**：
   - `app/modes.rs`：`run_headless_mode` 在 `parsed.ephemeral == true` 时强制传 `doctor_hook: None`（封堵 `/doctor` 逃逸）。
   - `ephemeral.rs`：`EphemeralPolicy::apply_args` 补齐 `no_context_files = true`、`no_skills = true`、`no_prompt_templates = true`、`no_themes = true`；在 `app/session_runtime.rs` 中当 `parsed.ephemeral` 时跳过 `session_git_status`；避免无意加载项目磁盘配置与代理。
   - `app/runtime_models.rs`：`TemporaryApiKey::take_from_args` 同时覆盖 `--api-key <val>` 与 `--api-key=<val>` 两种形式；提供 `--api-key-stdin`（或环境变量读取）并用 `Zeroizing` / 自定义 `Drop` 擦除句柄包裹临时凭据（同步修复 `connect_cli.rs` 明文 `bearer_token` 克隆）。
   - `app/subcommands.rs`：`normalize_global_flags` 覆盖所有子命令，禁止 `--ephemeral work`/`--ephemeral doctor` 绕过封锁。
3. **`CA-06` [P1 Performance] 冷启动零 I/O 快路径 + 非关键启动异步化**：
   - 在 `src/main.rs` 最前端建立零运行时快路径：`--version` 零 I/O / 零 Tokio / 零 `ExtensionHost` 直接输出返回；`--help` 默认零迁移、零网络、零 `rquickjs` 直接输出（绝不因 `auth.json` 损坏阻断 `--help`）。
   - 将 `ExtensionHost::new()` 延迟到真正需要加载扩展时，移除 `.ok()` 静默吞错改为结构化告警，并接入 `ExtensionHost::reload()` 控制路径（呼应 `W17-S3` `EXT-02`）。
   - 交互模式的 `doctor::collect_checks`、版本检查、`install_telemetry::report_install` 与 `connect_startup_ide` 移出首帧阻塞关键路径（改为后台异步执行），并合并重复的 4 次 `configure_http_dispatcher` 为单次初始化（同时透传 `kiana-core` 的 TLS/mTLS 启动配置 `CORE-001`）。
4. **消费 `W18-S2` 与 `W18-S3` 新能力**：
   - 消费 `W18-S2` `InteractiveMode` 无 `process::exit` 的有序退出码，确保 `Output::process().flush().await` 与 RAII `Drop` 完整执行；
   - 在 `--serve` / `run_daemon_mode` 中真正接入 `W18-S3` 的 `DaemonControlOptions` / `with_live_control`（未启用 `--serve-control` 时不再打印无效配对码）；
   - 新增 `--mode acp`（或 `acp` 传输入口）直接调用 `kiana_rpc_print::acp::run_acp_stdio(...)` 暴露标准 Agent Client Protocol！

## 3. 测试与验收（全部必须通过）
- 补充全面单测与安全红队测试：
  1. `CA-01`：Cron `context_from` 传入 `/etc/passwd` / `../../auth.json` 被拒绝；项目级配置无法篡改 `cron.dir`；无人值守脚本走沙箱策略而非裸 `sh`；Cron 执行不污染主会话；
  2. `CA-02`：`--ephemeral` 下 `/doctor` 被禁用、`no_context_files`/`no_skills`/`no_themes` 全开启、`--api-key=secret` 被正确擦除、`--ephemeral doctor` 被拦截；
  3. `CA-06`：`kiana --version` 与 `kiana --help` 在损坏 `auth.json` 环境下仍瞬时退出 `0`；
  4. 既有全部测试（含 `KIANA_REQUIRE_MESH_TCP_TEST=1` 实网 TCP 测试，Coordinator 将在宿主机复跑）全部通过。
- 架构与代码规范：遵守 `.config/arch-ratchet.json`；零 Clippy 告警。
- 必须执行并记录退出码：
  ```bash
  CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo fmt -p kiana-coding-agent -- --check
  CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo clippy -p kiana-coding-agent --all-targets -- -D warnings
  CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo nextest run -p kiana-coding-agent --test-threads 4
  python3 scripts/check_architecture.py --check-ratchet --check-serde
  ```
- 将完整中文结果报告写入 `docs/plans/slices/W18-S4_result.md`。
