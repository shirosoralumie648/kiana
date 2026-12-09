# W19-S2 执行结果

2026-12-03，Linux x86_64，Rust 1.99.1，cargo-nextest 0.9.151。

**本切片未通过全部验收。** 格式、严格 Clippy、33 项 Linux 测试以及工作区架构与序列化检查通过。Windows MSVC 整包交叉检查退出 `101`。宿主的 JS 扩展引擎装配受本切片的依赖边界阻塞，ACP 已实测可以初始化和创建会话，模型回合仍会失败。

## 实现与覆盖

| 项目 | 实现及证据 |
| --- | --- |
| KIANA-HOST-001 跨平台宿主与进程回收 | 平台代码拆到 `src/sys/{mod.rs,unix.rs,windows.rs}`。令牌以 Linux `getrandom` 系统调用、macOS `arc4random_buf` 或 Windows `BCryptGenRandom` 生成 256 位随机数。Windows 路径使用独立的协议句柄、Tokio Ctrl+C 和带 `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE` 的 Job Object。Unix 宿主独立接管 SIGINT/SIGTERM，清理时先发 SIGTERM，再用 `waitpid(WNOHANG)` 轮询，超时对存活的组成员与追踪子进程升级 SIGKILL。Linux 实测覆盖忽略 SIGTERM 的子进程、已脱离原进程组的后代、信号处理动作恢复、安全令牌格式和硬链接文件身份。Windows、macOS 系统层通过独立的目标元数据检查，保留原生运行验证缺口。 |
| KIANA-HOST-002 离线、凭据及扩展 | 默认保留用户的 `KIANA_OFFLINE`，只有显式 `--offline` 在进程启动时设置该变量。模型目录刷新由后台任务执行，受离线设置和 15 秒超时约束。会话装配接入 `ModelRuntime` 的凭据设置。进程共享的 HTTP 客户端使用用户或受管配置及环境中的代理和 TLS 参数，避免跨工作区共享项目身份。默认注册原生 MCP、codemode 和 tool-search，显式 `--no-extensions` 跳过扩展装配。真实进程检查确认默认命令表有 `builtin:mcp`，指定开关后消失。JS 扩展引擎缺口见下节。 |
| KIANA-HOST-003 项目信任 | 宿主在构造会话服务前读取 `ProjectTrustStore`。显式拒绝、缺少决定或读取错误均使用 `project_trusted: Some(false)`。对干净目录也沿用该默认值，防止启动后新增项目资源通过 reload 获得权限。设置层据此屏蔽项目设置、扩展、钩子及 MCP 配置。内置 MCP 使用按工作区解析的默认沙箱，无法满足策略时停止装配并输出诊断。WP21 握手返回 `result.workspace_trusted`。真实宿主回归验证了有 `.kiana/settings.json`、`.kiana/hooks` 和 `.mcp.json` 的工作区显式信任前后，字段与项目 `SessionStart` 钩子执行结果同步变化。单测检查了信任存储损坏和项目设置来源。项目 MCP 和钩子沿用现有配置加载入口 `.kiana/mcp.json` 和设置层的 `hooks`。 |
| KIANA-HOST-004/005 会话写租约和 RPC | 启动时取得临时写租约，保护会话初始化及旧文件迁移，再交给会话管理器随会话持有。切换目标被其他宿主持有时，测试验证原活动会话保留。连续两次切换后，另一个宿主均能取得上一会话的租约，当前会话仍保持独占，退出后可重新打开。宿主使用 `run_rpc_mode_with_io` 注入流及取消令牌，取消原来的 stdin 描述符替换和 SIGTERM 抢占轮询。单个 Tokio 内存流处理旧版 WP21 鉴权后关停的兼容应答，握手鉴权和 v3 派发继续交给共享 RPC。现有的 EOF、SIGINT、SIGTERM、输出纪律、过长帧、无效令牌、关停应答及桌面 Work 集成回归通过。 |
| KIANA-HOST-006 诊断 | 诊断记录含 ISO 8601 UTC 时间戳、级别和 PID，stderr 写入及文件日志入队由互斥锁排序。Panic hook 记录线程名、文件及行列和脱敏堆栈。测试覆盖并发记录、凭据及路径脱敏、日志轮转和日志读端阻塞时的退出期限。 |
| ACP | `--protocol acp` 经 `kiana_rpc_print::acp::run_acp_stdio` 提供标准 ACP JSON-RPC stdio。客户端提供绝对工作区路径，每个会话建立独立的内存会话和信任设置。指定 `--cwd` 时，该连接限于该工作区。进程回归验证 `initialize`、相对路径拒绝、`session/new`、stdout 纯 JSON-RPC 和 EOF 退出。已确认的模型回合限制见下节。 |

## 未通过的项目

- **JS 扩展和模型回合**。`ExtensionHost::new()` 由 `kiana-extensions` 提供，当前 `kiana-host` 清单没有该直接依赖。现有 CLI 的宿主装配入口位于 `kiana-coding-agent` 的 crate 私有模块。任务范围禁止更改清单和其他 crate，故宿主继续使用现有公开接口装配原生扩展，并输出引擎缺失和扩展加载失败的诊断。使用本地模型配置和回环地址的 ACP 探测中，`initialize` 和 `session/new` 成功，`session/prompt` 返回 JSON-RPC `-32603`，错误详情是 `Extension runtime engine is not installed`。
- **Windows MSVC 整包交叉检查**。Rust 的 `x86_64-pc-windows-msvc` 目标已安装。当前环境没有可用的 MSVC 兼容 C 工具链及 Windows SDK。依赖 `zstd-sys` 的构建脚本报告 `GNU compiler is not supported for this target`，`aws-lc-sys` 的 C 编译也失败。Windows 平台源码和测试通过独立 `rustc --test --emit metadata -D warnings` 检查，完整 Cargo 检查及 Windows 原生运行仍待验证。macOS 平台源码和测试亦通过相同的独立元数据检查，SIGKILL 升级的实际运行证据来自 Linux。

## 指定验收命令

| 命令 | 退出码 | 结果 |
| --- | ---: | --- |
| `CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo fmt -p kiana-host -- --check` | 0 | 格式通过 |
| `CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo check -p kiana-host --target x86_64-pc-windows-msvc` | 101 | C 依赖构建失败，未达零警告验收 |
| `CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo clippy -p kiana-host --all-targets -- -D warnings` | 0 | Linux 上全部目标通过，零警告 |
| `CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo nextest run -p kiana-host --test-threads 4` | 0 | 33 通过，0 失败，0 跳过。运行 ID 为 `92bf0991-45a7-43ca-ad91-2732c1141cb8` |
| `python3 scripts/check_architecture.py --check-ratchet --check-serde` | 0 | 工作区架构与序列化检查均通过 |

核对了工作区 `Cargo.toml`、`Cargo.lock` 与宿主 `Cargo.toml` 的前后 SHA-256，三者完全一致。任务改动位于 `crates/kiana-host/` 与本报告，使用的 Git 命令均为只读检查。
