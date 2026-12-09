# Slice `W18-S2`: `kiana-interactive` P0 零 `process::exit`/无锁终端恢复/Windows 编译 + 消除 100Hz 空转 + 主题热重载接线

## 1. 严格边界与禁令
- **唯一可修改路径**：`crates/kiana-interactive/**` 与结果报告 `docs/plans/slices/W18-S2_result.md`。
- **绝对禁止修改**：任何 `Cargo.toml`、`Cargo.lock` 或其他 crate 文件；禁止任何 `git` 写操作；禁止在生产/wire 路径使用 `serde_json::to_string` 等（统一用 `kiana-json`）。
- **前置依赖**：`kiana-session`（`W18-S1`）、`kiana-tui`（`W14-S8`）、`kiana-theme`（`W16-S7`）、`kiana-ui-kit`（`W16-S9`）均已完成；可阅读 `reports/crate-gap-audit/kiana-interactive.md`。
- **注意签名兼容**：若调整 `InteractiveMode::run` 返回值或保留兼容封装，务必确保不破坏 `crates/kiana-coding-agent` 现有调用编译（推荐新增 `run_with_exit(&mut self) -> Result<InteractiveExit, ...>` 或让 `run(&mut self)` 返回 `InteractiveExit` 同时在 `W18-S4` 消费；但因 `W18-S2` 与 `W18-S3` 先于 `W18-S4` 编译验收，**本切片内必须保持 `cargo check -p kiana-coding-agent` 仍能编译通过！** 最佳方案：让现有 `pub async fn run(&mut self)` 返回 `InteractiveExit` 仅当 `kiana-coding-agent` 也接受它，否则先在 `kiana-interactive` 移除所有 `std::process::exit` 并让 `run()` 正常返回 `()`/`InteractiveExit` 且通过 `exit_code(&self) -> i32` 访问退出码，既 100% 移除 `std::process::exit` 又零破坏上游签名！）。

## 2. 核心整改清单（P0 全清 + 高 ROI P1）
1. **`KIA-INT-001` [P0 Correctness] 移除库内全部 `std::process::exit` + 无锁 Panic Hook 终端恢复 + 消除 JS 遗留 panic**：
   - 彻底移除 `crates/kiana-interactive/src/interactive_mode/lifecycle.rs`（5 处）与 `session.rs`（1 处）中全部 6 处库内 `std::process::exit(...)` 调用！改为记录结构化退出状态（`InteractiveExit { code: i32, resume_hint: Option<String>, reason: ExitReason }`，暴露 `last_exit()`/`exit_code()`）并有序跳出事件循环，让调用方 `kiana-coding-agent::main` 排空输出与完整运行 RAII `Drop` 后统一退出。
   - 重写 `install_uncaught_panic_hook`：将紧急终端恢复逻辑从 `InteractiveModeInner` (`RefCell`) 彻底解耦为**无锁、无 `RefCell` 依赖的全局原子状态 + 原始终端/stdout 恢复函数**（确保即使 panic 发生在 `mode.inner.borrow_mut()` 持有期间，也能第一时间发送退出 raw mode / alt-screen / Kitty 键盘协议 / 鼠标追踪 / 恢复光标序列！）。
   - 清理 `components/scoped_models_selector.rs:757`（`panic!("Cannot read properties of undefined...")`）以及 `events.rs` / `input.rs` 中生产 `panic!`，全部改为防御性状态降级与错误诊断。
2. **`KIA-INT-002` [P0 Platform Compat] 补齐 `lifecycle.rs` `#[cfg(unix)]` 实现 Windows 交叉编译通过 + 修复 `external_editor.rs` 命令注入**：
   - 为 `crates/kiana-interactive/src/interactive_mode/lifecycle.rs` 中所有 Unix 专属符号（`std::os::fd`、`libc::sigaction`/`SIGHUP`/`pipe`/`fcntl`、`tokio::io::unix::AsyncFd`、`libc::ENOTTY`/`ENOTCONN`）补齐 `#[cfg(unix)]` 门控，并提供 `#[cfg(not(unix))]` / `#[cfg(windows)]` 实现（`tokio::signal::ctrl_c`、Windows 断联错误码映射 `ERROR_BROKEN_PIPE`/`ERROR_NO_DATA`）。
   - 验证 `cargo check -p kiana-interactive --target x86_64-pc-windows-msvc` 零错误通过！
   - 修复 `crates/kiana-interactive/src/external_editor.rs`：用规范的 shell-words 词法解析替换脆弱的 `command.split(' ')`，直接以 `Command::new(prog).args(&args).arg(file_path)` 传参，绝不在 Windows 上用未转义 `cmd /d /s /c format!("{} {}", ...)` 拼接导致空格断裂与命令注入（仅对 `.cmd`/`.bat` 使用安全参数转义）。
3. **`KIA-INT-003` [P1 Performance] 消除 10ms (100Hz) 主循环空转与 SIGCONT 25ms 忙等**：
   - 将交互主循环的 10ms 固定高频 `tokio::time::sleep` 轮询改造为事件驱动（`Notify` / `mpsc` / 真正需要动画帧时才按需激活帧定时器，空闲时零 100Hz `ioctl` 唤醒），并将 SIGCONT 恢复改由信号通知驱动而非 25ms 忙等。
4. **主题热重载接线（联动 `W16-S7` `kiana-theme`）**：
   - 在交互事件循环中接入 `kiana-theme` 的 `InteractiveThemeController::pump()`（或新增的非阻塞热重载回调），使主题文件变更可在运行中即时刷新且不阻塞渲染线程。

## 3. 测试与验收（全部必须通过）
- 补充单测与回归测试：
  1. `rg "std::process::exit" crates/kiana-interactive/src` 返回零生产匹配；
  2. 模拟 `RefCell` 已 `borrow_mut()` 状态下触发紧急终端恢复函数，验证仍完整输出终端复位转义序列且不二次 panic；
  3. `external_editor` 解析带引号空格路径（`"C:\\Program Files\\Code\\code.exe" --wait`）与含 shell 元字符文件名（`a & calc.txt`、`$(id).txt`）不发生拆分错位或命令注入；
  4. 空闲事件循环唤醒次数测试（无事件时不按 100Hz 持续空转）；
  5. 同时验证默认特性与 `--features easter-egg` 均零 Clippy 告警，且 `x86_64-pc-windows-msvc` 编译通过！
- 架构与代码规范：遵守 `.config/arch-ratchet.json`；零 Clippy 告警。
- 必须执行并记录退出码：
  ```bash
  CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo fmt -p kiana-interactive -- --check
  CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo check -p kiana-interactive --target x86_64-pc-windows-msvc
  CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo clippy -p kiana-interactive --all-targets -- -D warnings
  CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo clippy -p kiana-interactive --features easter-egg --all-targets -- -D warnings
  CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo nextest run -p kiana-interactive --test-threads 4
  python3 scripts/check_architecture.py --check-ratchet --check-serde
  ```
- 将完整中文结果报告写入 `docs/plans/slices/W18-S2_result.md`。
