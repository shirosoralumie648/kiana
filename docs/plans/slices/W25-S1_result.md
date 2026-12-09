# W25-S1 执行结果

2026-12-03

## 实现与验证

| 任务项 | 实现和验证 |
| --- | --- |
| PM-01 断线保活与续传 | 普通会话默认仍在静默 30 秒后回收。Unix 可用 `--detach` 启动独立守护进程，默认保留断线会话 120 秒，可用 `--keepalive-grace-ms` 调整。新连接通过 `--resume-session` 接回原会话，并用 `resumeFromSeq` 补发未读帧。全会话重放缓冲上限为 4 MiB 和 4,096 帧，超出保留区间会显式报告截断。真实二进制测试断线超过 31 秒后续传输出，并向原 exec 进程和 PTY 继续写入。另有静默断开、宽限期到期回收和缓冲淘汰回归。 |
| PM-02 Spill 截断保活 | 达到 256 MiB 上限或发生 I/O 错误时保留已写日志，继续运行命令，并报告真实退出码、日志路径、截断原因及字节数。补充运行实际输出 268,439,560 字节，日志保留 268,435,456 字节，报告截断 4,104 字节，正常收到尾标记，退出码为 19。 |
| PM-03 优雅终止 | 新增 `signal` 操作和显式信号取消帧。取消、超时和守护进程回收先请求进程组退出，默认宽限期 2,000 ms，到期再强制终止。保留立即强制终止方式。回归覆盖 exec 与 PTY 的 TERM 清理钩子、显式 SIGINT 和忽略 TERM 后的升级。 |
| PM-04 BashSession 与 stdin | Unix 协议接入持久化 Bash 会话，支持初始化脚本、交互输入和中断。测试跨命令验证工作目录、环境和函数。非 PTY exec 支持按帧写入原始字节，并按顺序关闭 stdin。 |
| PM-09 / PM-10 PTY 与登录 Shell | 增加 `TERM=xterm-256color` 兜底、`ptyReplay` 与限时背压重试。验证 512 KiB 原始粘贴完整到达。握手报告默认执行 Shell 与登录 Shell，`exec.loginShell` 在执行前加载用户登录环境。 |
| PM-11 / PM-12 大仓诊断与自省 | `listFiles.truncatedReason` 区分条目、字节和时间三种预算。初始监听及重扫的目录超限均返回 `max_directories`，并报告路径和目录上限。新增 `status`、逐项返回错误的 `lstatBatch` 和支持文件、目录及符号链接的就地 `copy`。 |

断线保活采用同一远端账户下的私有目录和命名管道，BashSession 与这套重连传输均在 Unix 启用。Windows 信号送达取决于控制台进程组，强制回收使用 Job Object。本次用 Linux 上两次独立连接验证断开与接回。Windows 验证为交叉编译，真实 SSH 主机和 Windows 运行时未验证。切片交付守护进程及其协议，现有客户端的自动重连接入属于其他 crate。[线协议说明](../../../crates/kiana-env/docs/protocol.md)

## 验收命令

Cargo 命令使用任务书指定的 `CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4` 环境。

| 命令 | 退出码 | 结果 |
| --- | ---: | --- |
| `cargo fmt -p kiana-env -- --check` | 0 | 通过 |
| `cargo check -p kiana-env --target x86_64-pc-windows-msvc` | 0 | 通过 |
| `cargo clippy -p kiana-env --all-targets -- -D warnings` | 0 | 通过 |
| `ulimit -n 8192` 后执行 `cargo nextest run -p kiana-env --test-threads 4` | 0 | 15 个测试二进制，共 246 项通过，0 失败，0 跳过。断线重连用例用时 31.358 秒，普通会话的 30 秒静默回归用时 30.038 秒。 |
| `python3 scripts/check_architecture.py --check-ratchet --check-serde` | 1 | 全仓 Serde 通过。该次 ratchet 扫描发现 13 项超限，分布在 `kiana-headless-protocol`、`kiana-sandbox` 和 `kiana-tui`，均在切片范围外。 |
| `python3 scripts/check_cpo_redlines.py --check` | 0 | 通过，无新增违规 |
| `python3 scripts/check_cpo_redlines.py --check --strict --json` | 1 | 本次扫描共发现 115 处全仓违规。`crates/kiana-env/` 的原 4 处命中已清零，严格结果为 0。 |

补充使用同一架构检查器对 `crates/kiana-env/src/` 的 63 个 Rust 文件运行 ratchet 和 Serde 检查，两项均为零报项。全量测试重跑前已更新旧协议对拍对新增字段的预期，并消除 PTY 测试在启动长时间子进程期间发送 TERM 的时序竞争。修正后的 PTY 清理用例额外连续通过 20 次。

全仓架构检查因切片外的超限项失败，任务书的六条验收命令中有五条退出 0。本次修改限定在 `crates/kiana-env/` 及本报告，未编辑 Cargo 清单或锁文件，未执行 Git 写操作。
