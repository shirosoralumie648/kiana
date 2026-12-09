# Slice `W25-S1`: `kiana-env` Stage 3A 全量闭环（断线保活续传、Spill 截断不反杀、优雅信号退出、持久化 `BashSession`、PTY/Login Shell 与 0 CPO 红线 · `PM-01/02/03/04/09/10/11/12`）

## 1. 严格边界与禁令
- **唯一可修改路径**：`crates/kiana-env/**` 与结果报告 `docs/plans/slices/W25-S1_result.md`。
- **绝对禁止修改**：任何 `Cargo.toml`、`Cargo.lock` 或其他 crate 文件；禁止任何 `git` 写操作；禁止在生产/wire 路径使用 `serde_json::to_string`（统一 `kiana-json`）；**必须继续通过 `x86_64-pc-windows-msvc` 交叉编译检查**！
- **权威参考**：完整阅读 `reports/crate-pm-audit/kiana-env.md` 与 `docs/specs/KIANA_MASTER_PRD_v2.md` §9.4.3 & §15.4 `kiana-env` 行。

## 2. 核心整改清单（`PM-01..04, 09..12` + 清零 `kiana-env` 全部 4 处 CPO 红线）
1. **`PM-01` [Must-Have] 废除弱网断网 30s 无差别强杀：支持可配置断线保活与水位续传**：
   - 将 30s 心跳超时拆分为“默认兼容/可配置 `keepalive_grace_ms` + 分离（detach）保活模式”：开启断线保活时，断网超过 30s 不强杀仍在运行的远端进程组与 PTY，而是保留有界输出环形缓冲与序号水位（`seq`），允许重连后按 `resume_from_seq` 续传未读输出并重新挂载（同时保留原有无保活模式下的确定性回收与退出归因单测！）。
2. **`PM-02` [Must-Have] 超 256 MiB Spill 截断保活，绝不反杀用户命令**：
   - 当大输出超过 256 MiB Spill 上限或磁盘写失败时，标记输出截断（保留已落盘日志与截断统计/告警）并继续让用户命令平稳运行完成，严禁直接强杀命令并销毁已有日志。
3. **`PM-03` [Must-Have] 取消/超时/清理优先 `SIGINT`/`SIGTERM` 优雅退出窗口再升级 `SIGKILL`**：
   - 补齐显式信号发送协议与优雅终止期（如先发 `SIGTERM`/`SIGINT` 给进程组，等待可配置宽限期如 2000ms 未退出再发 `SIGKILL`），保留强制立即终止选项。
4. **`PM-04` [Must-Have] 远端协议接通持久化状态 `BashSession` 与非 PTY `stdin` 写入**：
   - 将库内已有 `BashSession` 接入远端协议操作（保持 `cwd`/环境变量跨命令持久），并为非 PTY 执行请求支持流式 `stdin` 帧写入与 EOF 关闭。
5. **`PM-09/10/11/12` [Should/Nice-to-Have] PTY 体验、Login Shell PATH、大仓诊断与守护进程自省**：
   - PTY 默认智能 `TERM=xterm-256color`、带输出重放缓冲、大段粘贴遇 `EAGAIN` 循环写不丢字；
   - `hello` 握手响应上报探测到的默认 Shell，远端 `exec` 支持可选 login shell 补齐云主机 `nvm`/`cargo`/`conda` PATH；
   - `listFiles` 明确上报截断原因，`watch` 超目录预算返回精确错误码而非模糊 `"invalid"`；补齐守护进程 `status` 自省与批量 `lstatBatch`/`copy` 原语。
6. **清零 `crates/kiana-env/src/**` 全部 4 处 CPO 静态红线命中**：
   - 审视并清理 `crates/kiana-env/src/cli.rs`（合法 CLI stderr 输出可使用 `writeln!(io::stderr(), ...)` 或明确 `// cpo-allow: CLI binary stderr output`）与 `crates/kiana-env/src/sys/windows/process.rs:136`（移除库内裸 `eprintln!`），验证 `python3 scripts/check_cpo_redlines.py --check --strict --json` 中 `crates/kiana-env/` 违规数为 **0**！

## 3. 验收命令（全部必须退出 0）
```bash
CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo fmt -p kiana-env -- --check
CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo check -p kiana-env --target x86_64-pc-windows-msvc
CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo clippy -p kiana-env --all-targets -- -D warnings
ulimit -n 8192 && CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo nextest run -p kiana-env --test-threads 4
python3 scripts/check_architecture.py --check-ratchet --check-serde
python3 scripts/check_cpo_redlines.py --check
```
