# Slice W14-S3: `kiana-env` — 清零 2 项 P0 (`ENV-001/002`) + 有界背压 (`ENV-005`) + Windows 每进程 Job (`ENV-003`) + `SWE-ReX` 持久化 `BashSession` 原语

## 背景与范围
- 负责 crate：`crates/kiana-env`（**严禁修改任何其他 crate、根 `Cargo.toml` 或 `Cargo.lock`**）。
- **绝对禁止**任何 git 写操作（禁止 `git commit`/`checkout`/`reset`/`stash`/`clean`）。
- **权威输入**：实施前必先完整阅读 `reports/crate-gap-audit/kiana-env.md` 与 `reports/crate-gap-audit/01-frontier-papers-and-new-repos.md`（§4 `SWE-ReX`）。
- **建筑约束**：新文件 ≤ 600 生产行，新函数 ≤ 120 行，老文件不超出 `.config/arch-ratchet.json` 基线；严禁使用 `serde_json::to_string`。

## 必须完成的任务
1. **`ENV-001` [P0]：杜绝大帧超限杀掉唯一 stdout 写线程 + 校验时间/窗口参数防 Panic 与并发槽泄漏**
   - 核查 `output.rs`、`frame.rs`、`exec/run.rs`、`window.rs`、`watch/`、`fs/`：
   - 入队前强制分片与预算限制（`exec::deliver` 按 UTF-8 字符边界切分至 `MAX_PAYLOAD`、`watch::flush` 超大批次分片或发 `overflow`）；`Output::run` 区分 `InvalidData`（帧超限记录告警并丢弃/回报）与底层 I/O 断链，绝不因单帧超限杀掉全局写线程；
   - 修复 `Window::from_json` 等非有限/负数/超大 `Duration` 转换改用 `Duration::try_from_secs_f64` 返回结构化错误而非 panic，确保并发槽位在 RAII `Drop` 守卫下永不泄漏！
2. **`ENV-002` [P0]：修复 Unix 进程生命周期四大缺陷**
   - 早期启动阻塞 `SIGTERM`/`SIGHUP`/`SIGINT` 并由专用信号处理线程触发 `kill_all` 与有序停机；
   - Linux 子进程 `pre_exec` 增加 `prctl(PR_SET_PDEATHSIG, SIGTERM)` + `getppid()` 复检；
   - 改用 `waitid(P_PID, pid, ..., WEXITED | WNOWAIT)` 观察退出并加锁消除 PID 复用误杀；
   - 修复 `openpty` FD 泄漏竞态（确保 `O_CLOEXEC` 与 RAII 关闭）及孙进程持有管道时的有界退出收尾。
3. **`ENV-003`/`005`/`007` [P1]：有界通道背压 + `--token` 严格校验 + Windows 每进程 JobObject**
   - 将 `exec`/`pty` 内部无限通道替换为有界 `sync_channel` 形成真实背压；
   - `main.rs` 校验 `--token` 仅允许非空 ASCII 十六进制字符（拒空白/控制符）；
   - `sys/windows/process.rs` 改造为每命令/PTY 独立 `JobObject`（禁用 `BREAKAWAY_OK` 防止逃逸），并保证 `cargo check -p kiana-env --target x86_64-pc-windows-msvc` 零警告通过！
4. **`SWE-ReX` 持久化有状态 `BashSession` 原语（`crates/kiana-env/src/bash_session.rs` ≤ 320 行）**
   - 提供可组合的有状态 Bash REPL 协议封装：唯一 `PS1`/`PS2` 哨兵标记与退出码提取、`bash -n` 执行前语法预检（返回结构化 `BashSyntaxError`）、多阶段中断策略（`Ctrl-C` 重试后回退 `Ctrl-Z` + `kill -9 %1`）及完整单测/集成测试。

## 统一增量编译环境变量与验收命令（必须全部执行并记录真实输出）
```bash
export CARGO_INCREMENTAL=1
export RUSTC_WRAPPER=
export CARGO_TARGET_DIR=/data/cargo-target
export CARGO_BUILD_JOBS=4

cargo fmt -p kiana-env -- --check
cargo check -p kiana-env --all-targets
cargo check -p kiana-env --target x86_64-pc-windows-msvc
cargo clippy -p kiana-env --all-targets --no-deps -- -D warnings
cargo nextest run -p kiana-env --test-threads 4
python3 scripts/check_architecture.py --check-ratchet --check-serde
```

完成后将详细的中文结果报告写入 `docs/plans/slices/W14-S3_result.md`。
