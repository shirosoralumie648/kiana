# W20-S3 执行结果

2026-12-03，`kiana-env` 完成 PM-05～08 的守护进程侧整改。任务书指定的五条验收命令最终均退出 `0`。作为整改依据，已完整阅读 `kiana-env` 产品审计和主 PRD §15.4 的对应条目。

## 整改结果

- **PM-05 报错诊断**。保留 `timeout`、`spawn_error`、`EBUSY`、`shell_unavailable`、`ENOTSUP` 等协议错误码。超时消息包含命令或程序、工作目录、实际配置的毫秒数和排查建议，支持小数毫秒及已有的 `spillPath` 字段。启动失败给出实际程序或路径和远端检查方法。`EBUSY` 区分重复请求 ID 与 64 个活动请求的并发上限。缺失或无效的目录、非法 `argv`、自定义 shell 路径及 ConPTY 不可用均有具体提示。长命令和路径最多预览 1024 字节，按 UTF-8 字符边界截断，使诊断适合协议帧上限。
- **PM-06 退出归因**。连续 30 秒无 stdin 字节，或在 Unix 收到 `SIGTERM`、`SIGHUP`、`SIGINT` 时，守护进程在清理进程组前向 stderr 写入一条 JSON。该记录包含退出原因和活动进程组数，超时另含实际静默时长和阈值，信号退出另含信号名。正常 stdin EOF 仍静默退出，stdout 继续承载握手与协议帧。真进程测试验证了完整的 30 秒心跳超时、三个信号及运行中子进程回收。 [协议说明](../../../crates/kiana-env/docs/protocol.md#liveness)
- **PM-07 输出窗口**。发生裁剪时，首个保留帧同时携带原 `skipped` 总计与 `stdout_skipped`、`stderr_skipped`。三者均包含省略字节数、换行数和末尾换行状态，保留片段按原流和到达顺序交付。`window` 和 `spill` 仍可省略，显式配置的缺项或非法值提前返回具有字段名的 `EINVAL`。两个 spill 阈值都无法在 256 MiB 上限前触发时同样返回 `EINVAL`。测试验证两条流各自的字节和换行数守恒。 [输出协议](../../../crates/kiana-env/docs/protocol.md#operations)
- **PM-08 CLI 自检**。提供 `--help` / `-h`、`--version` / `-V` 与 JSON `doctor`。自检报告 OS、架构、默认执行与交互 shell、PTY、当前目录的原生监听与轮询能力、协议句柄上限及临时目录写入和清理结果。Unix 另报告系统文件描述符软、硬上限，Windows 检查 ConPTY 入口。`doctor` 成功生成报告时返回 `0`，各项探测失败通过 JSON 字段呈现。缺失、非法或相互冲突的 `--token` 均以退出码 `2` 报告，并提示检查启动命令和 SSH 包装脚本，诊断不回显令牌。若包装脚本把传入守护进程的唯一令牌改成另一个合法值，当前握手协议只有客户端掌握期望值，仍由客户端判定不匹配。 [CLI 用法](../../../crates/kiana-env/README.md)

## 验收记录

| 验收 | 最终退出码 | 结果 |
| --- | --- | --- |
| `cargo fmt -p kiana-env -- --check` | `0` | 格式通过 |
| `cargo check -p kiana-env --target x86_64-pc-windows-msvc` | `0` | Windows MSVC 目标交叉检查通过，未运行 Windows 真机测试 |
| `cargo clippy -p kiana-env --all-targets -- -D warnings` | `0` | 零告警 |
| `cargo nextest run -p kiana-env --test-threads 4` | `0` | 221 项通过，0 项失败，0 项跳过 |
| `python3 scripts/check_architecture.py --check-ratchet --check-serde` | `0` | 扫描 2101 个文件，ratchet 和 Serde 均通过 |

```bash
CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo fmt -p kiana-env -- --check
CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo check -p kiana-env --target x86_64-pc-windows-msvc
CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo clippy -p kiana-env --all-targets -- -D warnings
CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo nextest run -p kiana-env --test-threads 4
python3 scripts/check_architecture.py --check-ratchet --check-serde
```

首轮完整测试退出 `100`，协议文档和 README 的两项快照断言失败。同步更新文档字节数、行数及 FNV-1a 指纹后，完整重跑通过。`the_handle_limit_is_4096_with_libuv_wording` 使用当前 `ulimit -n 1048576` 通过。工作中的全仓架构检查曾报告 `kiana-json` 和 `kiana-sandbox` 的片外超限，最终全仓复跑通过。另用同一脚本逻辑定向检查 `kiana-env` 的 55 个源码文件，ratchet 和 Serde 均为 0 项违规。

本次写入范围为 `crates/kiana-env/**` 与本报告。仓库根目录和 `kiana-env` 的 `Cargo.toml` 以及根 `Cargo.lock` 的内容哈希与任务开始时一致，直接依赖树中没有 workspace 内部 crate。本次执行仅使用只读 Git 命令。
