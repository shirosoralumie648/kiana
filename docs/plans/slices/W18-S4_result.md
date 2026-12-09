# W18-S4 执行结果

格式、严格 Clippy、架构和 serde 检查通过。71 项定向回归全部通过。全量 Nextest 仍有 114 项失败，当前环境下的全量验收未达成。

## 实现

- **CA-01 Cron**。启动仅采信用户和系统策略等受信配置层，继续支持用户显式设置的 `KIANA_CRON`。相对的 `cron.dir` 以用户 agent 目录为基准。受管脚本使用由配置和 CLI 沙箱选项经共享解析器得到的 `SandboxManager`，并在 job 工作目录运行。脚本启动前校验只读、禁网、无可写根和实际沙箱后端。Unix 上校验调度目录和受管文件的所有者、权限与链接，权限设置失败会终止启动。
- **CA-01 会话隔离**。每次调度创建新的内存会话，将工具权限绑定到 job 工作目录。代理只开放 `read`、`grep`、`find` 和 `ls`，回合上限为 8，墙钟上限为 120 秒。`context_from` 通过语法和目录内打开时的两道校验，仅接受受管 sessions 目录中的合法会话 ID 或 JSONL 文件名。拒绝绝对路径、穿越、符号链接、硬链接和无合法会话头的文件。嵌入提示的脚本输出与引用内容会做 XML 边界转义。非 Unix 时区偏移复用已有的 `chrono::Local` 解析路径。
- **CA-02 临时模式**。无头打印将 `doctor_hook` 置空，并拦截会访问磁盘或启动本地集成的命令。所有顶层子命令适用全局标志规范化。`--ephemeral` 关闭上下文文件、技能、提示模板、主题、扩展和 Git 状态采集。临时会话跳过用户与项目普通磁盘配置，保留经过筛选的管理员策略，使用内存凭据和模型存储，并停用默认代理发现。
- **CA-02 凭据**。两种 `--api-key` 形式的进程内缓冲区均受擦除保护，新增 `--api-key-stdin`，并在解析阶段拒绝与其他 stdin 消费方组合。Mesh 连接移动原 bearer token 的所有权，移除了 CLI 侧的明文克隆。
- **CA-06 启动**。独立的 `--version` 和 `--help` 在进入 Tokio、配置迁移、网络初始化或 JavaScript 引擎之前直接返回。常规会话启动集中初始化 HTTP dispatcher 并传入 Core TLS/mTLS 选项。扩展引擎按需装配，初始化和重载错误使用结构化日志。交互模式的 Doctor、版本检查、安装遥测和 IDE 握手退出首帧等待链。
- **交互、Daemon 与 ACP**。交互宿主转发 `InteractiveMode::exit_code()`，并在返回前排空输出。Daemon 仅在显式提供 `--serve-control` 时连接会话控制面和打印可用配对码。`--mode acp` 通过标准输入输出调用 W18-S3 的 ACP 实现，每个客户端工作目录使用单独的会话、信任判定和内置 MCP 沙箱。启动参数 `--approve` 的信任授权仅应用于启动目录。ACP 会话保存在当前连接内。

## 验收

Cargo 命令使用任务指定的 `CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4`。最终 Nextest 设定 `TERM=xterm-256color`、`COLORTERM=truecolor`、`RUST_MIN_STACK=16777216` 和 `INSTA_UPDATE=no`，并清除 `NO_COLOR`。

| 命令 | 退出码 | 结果 |
| --- | ---: | --- |
| `cargo fmt -p kiana-coding-agent -- --check` | 0 | 格式通过 |
| `cargo clippy -p kiana-coding-agent --all-targets -- -D warnings` | 0 | 零告警 |
| `cargo nextest run -p kiana-coding-agent --test-threads 4` | 100 | 81 个测试二进制，共执行 953 项，839 项通过、114 项失败，另有 6 项跳过。耗时 67.431 秒 |
| `python3 scripts/check_architecture.py --check-ratchet --check-serde` | 0 | 两项均通过，各扫描 2,069 个 Rust 文件 |
| 定向 Nextest 回归 | 0 | 71 项全部通过，耗时 5.191 秒 |
| `KIANA_REQUIRE_MESH_TCP_TEST=1 KIANA_REQUIRE_DAEMON_SOCKET_TEST=1 cargo nextest run -p kiana-coding-agent --test-threads 4 -E 'test(authenticates_to_a_loopback_relay_and_limits_remote_reads) \| test(serve_mode_serves_health_and_events_then_shuts_down_on_sigint)'` | 100 | 两项均在绑定本地 TCP 监听器时收到 `Operation not permitted (os error 1)` |

- Cron 定向执行 51 项全部通过，包括 Linux Landlock 下的受管脚本写入限制、进程组终止、上下文穿越和链接拒绝、项目层配置隔离，以及实际调用模型测试替身验证主会话历史不受影响。
- 临时模式测试验证了 `--api-key` 两种形式的缓冲区擦除、stdin 凭据输入、不兼容选项、全局标志前置与后置，以及损坏磁盘配置下的 `/doctor` 拒绝行为。
- ACP 进程测试验证了纯 JSON-RPC stdout、协议协商、相对目录拒绝和独立会话 ID。内置 MCP 回归验证两个 ACP 工作目录的沙箱根互相独立。Daemon 在默认测试环境验证了监听失败时不打印配对码，成功配对与实时控制的 TCP 端到端验收仍需宿主机执行。
- 损坏 `auth.json` 下，CLI 两种元数据命令分别执行三次，均返回 0。`--version` 观测为 19.1–23.6 毫秒，`--help` 为 19.0–24.4 毫秒。认证文件和目录内容保持一致。

全量失败归因如下。

| 数量 | 失败原因 |
| ---: | --- |
| 92 | 回环 TCP 测试夹具在创建监听器时被当前沙箱拒绝，其中 66 项使用 Wiremock，20 项属于产品 E2E，其余来自配置和 Doctor 测试 |
| 16 | 旧扩展探针与 W17 能力规则不兼容。规划探针读取设置时缺少 `env_read`，沙箱探针注册模型时缺少 `provider_register`，另有一项信任写入探针试图注册宿主保留事件 |
| 4 | CLI 用例预期 stderr 只包含自身诊断，当前环境的 Bubblewrap 降级到 Landlock 时追加了启动告警 |
| 2 | 启动界面的无效主题名错误文本和延迟终端配色刷新的断言仍失败，隔离复现未经过本次修改的会话启动流程 |

全量 Nextest 运行 ID 为 `10d1f0f5-c25e-4f51-8abc-1df1cde8dddf`。定向回归运行 ID 为 `2c95f6be-60e5-45e7-a4ef-bc57c4fb3895`。强制 TCP 运行 ID 为 `8a85e69c-2935-479b-9a6b-d171cdc6ca78`。原始日志在 `/tmp/kiana-w18-s4.CIaJO1/`。

## 平台与接口边界

- 非 Unix 平台当前缺少可复用的 Cron 私有目录 ACL 校验接口，调度器会拒绝启动。非 Unix 本地时区分支与调度器启动独立。
- 交互 `/doctor` 继续显示实时配置层级。W18-S2 仅接受构造时的 Doctor 固定快照，完整的后台检查结果以汇总日志呈现。命令行 `kiana doctor` 仍提供完整检查。
- W17 的扩展事件派发即使遇到空处理器列表也需要 JavaScript 引擎。普通会话在完成元数据短路后、进入运行模式前确保引擎可用。ACP 在建立首个工作目录会话时初始化，Cron 在执行实际回合时初始化。
- ACP 连接关闭时，由 W18-S3 适配器先使会话上下文失效，再由 CLI 释放运行时和排空输出。若扩展的关闭回调需要有效会话上下文，回调顺序需要由适配器提供关闭接口。
- CLI 负责擦除自己持有的凭据缓冲区。操作系统的命令行可见性，以及凭据或 Mesh 传输接口接管之后的内部副本，由各自的所有者管理。
- 源码、测试和帮助文本的写入限定在 `crates/kiana-coding-agent/`。42 个清单和锁文件均通过 SHA-256 复核。仓库 Git 操作为只读。
