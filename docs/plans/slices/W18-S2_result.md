# W18-S2 执行结果

`kiana-interactive` 已改为结构化退出和事件驱动，接入了主题热重载。Linux 全量测试 1,267 项全部通过，默认与 `easter-egg` 特性的严格 Clippy、`kiana-coding-agent` 编译以及架构检查均通过。Windows MSVC 整包交叉检查受本机原生依赖工具链阻塞，指定验收尚有这一项未通过。

## 实现与回归

| 项目 | 实现与验证 |
| --- | --- |
| KIA-INT-001 退出与终端恢复 | 移除库内六处进程退出。正常关停、信号、终端断联、致命运行时错误及 panic 都记录 `InteractiveExit`，通过 `last_exit()` 和 `exit_code()` 读取。`run().await` 保持返回 `()`，关停后向宿主返回。回归覆盖真实 Unix SIGTERM、重复关停、续聊提示、终端断联与 panic 记录。 |
| KIA-INT-001 panic 与异常降级 | panic hook 从全局原子快照直接恢复原始终端模式，并写出备用屏、Kitty 键盘协议、鼠标、粘贴及光标复位序列。快照带持有代号，旧句柄无法恢复新一轮终端。模型筛选中的重排按模型 ID 保留选中项，缺压缩条目时保留聊天并提示，外置编辑器 I/O 失败时保留草稿。panic 崩溃记录保留载荷与源位置，原 Rust hook 继续输出诊断。 |
| KIA-INT-002 平台与编辑器 | Unix 信号和文件描述符按平台门控。Windows 使用 Ctrl+C 通知，识别错误码 109 和 232 为终端断联，并使用 Win32 输入与控制台模式恢复。外置编辑器按引号和转义规则分词，经 `Command` 分项传递参数。Windows 批处理走 Rust 标准库的参数转义。回归覆盖带空格的 `code.exe` 路径，以及 `a & calc.txt` 和 `$(id).txt` 作为独立文件名参数。`/plan edit` 复用同一启动逻辑。 |
| KIA-INT-003 空闲唤醒 | 原生 Unix 终端通过 `AsyncFd`、SIGWINCH 与重绘通知驱动，SIGCONT 通过自管道唤醒。Windows 输入通过 Win32 读取完成后通知，独立线程每 200 ms 检查尺寸，仅在变化时唤醒 UI。不暴露就绪事件的兼容终端保留 50 ms 输入探测。空闲回归在一秒虚拟时间内记录零次事件唤醒，并验证独立重绘通知和按需帧截止时间。 |
| 主题热重载 | 事件泵在输入分发后、绘制前调用 `InteractiveThemeController::pump()`。主题文件变化触发重绘，终端颜色查询仅安排所需的截止时间。启动时的语法高亮预加载移至阻塞任务线程，使配置去抖定时器能继续推进。配置文件外部编辑回归通过。补充探针修改自定义主题文件后，在没有按键输入的情况下观察到新配色的终端帧。 |

`kiana-coding-agent` 的现有调用可以继续执行输出排空和析构。当前调用点在 `run().await` 后返回 `Ok(0)`，进程退出码的转发由后续调用方切片消费 `exit_code()`。

## 验收命令

Cargo 命令均使用任务指定的 `CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4`。

| 命令 | 退出码 | 结果 |
| --- | ---: | --- |
| `cargo fmt -p kiana-interactive -- --check` | 0 | 格式通过 |
| `cargo check -p kiana-interactive --target x86_64-pc-windows-msvc` | 101 | `zstd-sys` 缺少 `lib.exe`，`aws-lc-sys` 缺少 NASM 并在宿主 GNU C 工具链下失败 |
| `cargo clippy -p kiana-interactive --all-targets -- -D warnings` | 0 | 无告警 |
| `cargo clippy -p kiana-interactive --features easter-egg --all-targets -- -D warnings` | 0 | 无告警 |
| `cargo nextest run -p kiana-interactive --test-threads 4` | 0 | 123 个测试二进制，1,267 项通过，0 失败，0 跳过，耗时 103.834 秒 |
| `python3 scripts/check_architecture.py --check-ratchet --check-serde` | 0 | Ratchet 和 serde 检查均通过，各扫描 2,059 个源文件 |
| `cargo check -p kiana-coding-agent` | 0 | 上游调用编译通过 |
| `rg "std::process::exit" crates/kiana-interactive/src` | 1 | 零匹配，符合预期 |

首轮 Nextest 在宿主默认的 `TERM=dumb` 和 `NO_COLOR=1` 下执行，1,212 项通过、55 项失败。随后修正测试环境和隔离配置的夹具，并将阻塞 UI 的语法预加载移出事件循环。最终复跑使用 `TERM=xterm-256color`、`COLORTERM=truecolor`、可写的临时 `KIANA_CODING_AGENT_DIR`、`RUST_MIN_STACK=16777216` 与 `INSTA_UPDATE=no`，并清除 `NO_COLOR`。运行 ID 为 `9cb1acb4-c61f-4812-9a93-29b6184c0db1`。

## 补充证据与范围

- Linux PTY 探针在 UI 的 `RefCell` 可变借用和 stdout 锁均被持有时触发 panic。终端模式恢复为初始 `termios`，所检查的复位序列各输出一次，且早于 panic 诊断。探针退出码为 0。
- Windows MSVC 目标已安装。终端事件、紧急恢复、外置编辑器及断联判断通过了独立的 Windows 目标元数据与严格 Clippy 检查。整包 Cargo 检查在依赖原生构建阶段停止，Windows 实机行为未验证。
- 源码及测试修改位于 `crates/kiana-interactive/**`。根 `Cargo.toml`、`Cargo.lock` 及 crate 清单的前后 SHA-256 一致，Git 操作为只读。为腾出构建空间临时归档的 166 个测试缓存文件已全部还原，并核对了大小、权限与修改时间。最终原始日志位于 `/tmp/kiana-w18-s2.zSqH0L/`。
