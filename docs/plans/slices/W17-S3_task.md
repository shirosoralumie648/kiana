# Slice `W17-S3`: `kiana-extensions` P0 JS 沙箱/泵/看门狗/Drop 修复 + Extism 范式 WasmPluginHost

## 1. 严格边界与禁令
- **唯一可修改路径**：`crates/kiana-extensions/**` 与结果报告 `docs/plans/slices/W17-S3_result.md`。
- **绝对禁止修改**：任何 `Cargo.toml`、`Cargo.lock` 或其他 crate 文件（注意：`crates/kiana-extensions/Cargo.toml` 已开启 `default = ["runtime", "locale-data", "webassembly"]`，内置 `wasmtime = "=50.0.0"`，切勿修改依赖！）；禁止任何 `git` 写操作；禁止在生产/wire 路径使用 `serde_json::to_string` 等（统一用 `kiana-json`）。
- **前置依赖**：`kiana-tools`（`W17-S2`）、`kiana-ext-api`（`W16-S8`）、`kiana-sandbox`（`W14-S2`）、`kiana-permissions`（`W16-S1`）均已完成；可阅读 `reports/crate-gap-audit/kiana-extensions.md`、`reports/crate-gap-audit/01-frontier-papers-and-new-repos.md`（Extism 章节）以及 `reference_project/extism/` 源码设计模式。

## 2. 核心整改清单（P0 全清 + P1 阻塞卸载 + Extism 范式 WASM 宿主）
1. **`EXT-01` [P0 Security] JS 扩展能力清单与默认最小权限沙箱**：
   - 引入/复用 `W16-S8` `kiana-ext-api` 新增的 `ExtensionCapabilityManifest` / `ExtensionCapabilities` / `CapabilityCheckedExtensionApi`（支持 `allowed_read_roots`、`allowed_write_roots`、`allow_subprocess`、`allowed_net_hosts`、`allowed_env_keys`、`max_decompress_bytes` 等；提供安全的默认策略与显式兼容策略供既有内部信任测试使用），并同步在 `runner/ui_prompt.rs` 实现 `dialog_delegate` 转发 `plan_approval`/`ask_user`/`permission_card` 杜绝静默吞卡（联动 `EXTAPI-001/002`）。
   - 加固 `crates/kiana-extensions/src/loader/js_host.rs`：
     - `fs`：规范化路径后校验必须落入允许根路径，防 `..` 与 symlink 逃逸；
     - `process.env`：按白名单过滤或剥离敏感凭据键（`*_KEY`/`*_TOKEN`/`*_SECRET`/`*_PASSWORD`/`AWS_*`/`ANTHROPIC_*`/`OPENAI_*`）；
     - `process.chdir`：禁止修改宿主进程全局 cwd，改为每扩展虚拟 `virtual_cwd`；
     - `process.kill`：仅允许向本扩展 `ChildState` 登记的子进程发送信号，严禁向任意宿主 PID 发信号；
     - `fetch` / `net`：默认阻断云元数据（`169.254.169.254`、`fd00:ec2::254`、`metadata.google.internal`）及未授权私有网段 SSRF，并受 `allowed_net_hosts` 门控；
     - `zlib_op`：强制 `Read::take(max_decompress_bytes)` 防止 Zip Bomb OOM；
     - `sys::write_fd`：将 stdout 输出路由至受控诊断/输出通道而非污染协议裸 stdout。
   - 在 `loader/discovery.rs` 中强制校验 `package.json` 的 `kiana.extensions` 入口经 `canonicalize` 后严格位于包目录内。
   - 在 `js/prelude_core.js` 中冻结关键全局桥接对象（`Object.freeze` + `writable: false, configurable: false` 保护 `__kiana`/`__kiana_host`/`__kiana_api`/`__kiana_dispatch`）。
2. **`EXT-02` [P0 Functionality] 背景事件泵与代际重载接线**：
   - 在 `ExtensionHost` / `Generation` 构造时提供受 `CancellationToken` 管理的常驻背景驱动任务（`spawn_local`），以 `tokio::select!` 驱动 `pump_completions()`、`next_timer_deadline()` + `fire_due_timers()`、`run_gc_if_needed()` 以及 `take_errors()` → 路由至 `ExtensionErrorListener` / `tracing::warn!`（并确保与 `await_promise` 无锁竞争）。
   - 确保 `ExtensionHost::reload()` 具备原子事务性：先构建并验证新 `Generation`，全部成功后才原子切换缓存与 TLS 登记，并取消旧代际后台驱动与定时器；新代际构造失败时保持旧代际完好无损。
3. **`EXT-03` [P0 Correctness] 修复 100ms 墙钟同步看门狗误杀**：
   - 为 `loader/load_single.rs` 模块加载与顶层求值使用工厂级宽限预算（`with_js_factory_deadline` / 10s），并将磁盘读盘与 `oxc` 转译移出 `with_js`（或 `spawn_blocking`）。
   - 拆分 `apply_completions` 为逐事件独立预算事务，区分渲染短预算与 handler/async 续体预算。
   - 在进入同步阻塞宿主原语（`fsSync`/`spawnSync` 等）前后暂停/补偿看门狗墙钟计时，并将看门狗阈值配置化暴露于 `EngineConfig`。
4. **`EXT-04` [P0 Correctness] 消除 `Drop` 析构 abort 与跨代际资源泄漏**：
   - 将引擎外裸 `Persistent` 表（`RETAINED_CALLBACKS`）迁入 `EngineShared` 内部容器，随 `JsEngine::drop` 统一在 `JS_FreeRuntime` 前清零；为 `wasm.rs` 的导入函数 `JsCallback` 实现 `Drop` 自动注销。
   - 在 `EngineShared` 引入代际级 `shutdown_token: CancellationToken`，`JsEngine::drop` 第一步即 cancel；让 `handle_watch_kind`（改为通道驱动消除 5ms 轮询）、`handle_listen_kind`（同时修复错误路径漏删 `servers`）、`handle_connect_kind`、`handle_spawn_kind`（Unix `process_group(0)` 进程组查杀）、`handle_fetch_kind` 全部监听 `shutdown_token.cancelled()`，收到立即清理句柄并终止子进程组。
   - 将 `handle_fs_kind` 中的阻塞磁盘 I/O 改用 `tokio::task::spawn_blocking`（`EXT-06` 短期关键项），消除对主 `LocalSet` 阻塞。
5. **2026 前沿项目落地 — Extism 范式原生 `WasmPluginHost`（基于预置 `wasmtime = "=50.0.0"`）**：
   - 新增独立模块 `crates/kiana-extensions/src/wasm_host/`（或 `wasm_plugin_host.rs`，门控于默认开启的 `#[cfg(feature = "webassembly")]`）：
     - 参考 `reference_project/extism/` 架构实现四大生产原语（零 `extism` 外部 crate 冲突，直接跑在 `wasmtime 50` 上）：
       1. `WasmPluginManifest`：声明字节码源、内存页硬顶（`max_memory_pages`）、超时（`timeout_ms`）、`allowed_hosts`、`allowed_paths`、只读配置 `config: BTreeMap<String, String>`；
       2. `CompiledWasmPlugin`：共享 `wasmtime::Engine`（开启 `epoch_interruption(true)`）预编译 `Module`，支持一次编译多次实例化；
       3. `WasmPluginPool`：天然 `Send + Sync` 的并发实例池（`Arc<CompiledWasmPlugin>` + 有界槽位信号量），可被 `kiana-host` / 多线程 tokio worker 安全调用；
       4. `WasmCancelHandle` + `StoreLimits` 内存上限 + 宿主 ABI 导入函数（受 Manifest 能力门控）+ 后台/按需 epoch 递增触发硬超时中断。

## 3. 测试与验收（全部必须通过）
- 补充全面单测与安全红队测试：
  1. `EXT-01`：越界 `fs` 读/写拒绝、任意 PID `kill` 拒绝、`chdir` 不影响宿主 `std::env::current_dir()`、`169.254.169.254` SSRF 拒绝、Zip Bomb 截断拒绝、`__kiana_host` 不可覆写；
  2. `EXT-02/03/04`：后台 timer/error pump 自动驱动、reload 失败回滚保持旧代际、长耗时 `oxc`/同步宿主调用不被 100ms 误杀、重复创建与销毁 `ExtensionHost`/`JsEngine`（含 watcher/child/listener/WASM callback）零 abort 零泄漏；
  3. `WasmPluginHost`：在测试中动态编译最小 WAT/WASM 字节码（支持直接构造最小合法 `.wasm` 二进制，无需额外 `wat` 依赖），验证：(a) 函数调用往返；(b) `WasmPluginPool` 多线程 `Send + Sync` 并发调用；(c) 死循环 WASM 触发 `epoch_interruption` / `WasmCancelHandle` 在超时内被精准中断；(d) 超限内存分配被 `StoreLimits` 拒绝。
- 架构与代码规范：遵守 `.config/arch-ratchet.json`；零 Clippy 告警。
- 必须执行并记录退出码：
  ```bash
  CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo fmt -p kiana-extensions -- --check
  CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo clippy -p kiana-extensions --all-targets -- -D warnings
  CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo nextest run -p kiana-extensions --test-threads 4
  python3 scripts/check_architecture.py --check-ratchet --check-serde
  ```
- 将完整中文结果报告写入 `docs/plans/slices/W17-S3_result.md`。
