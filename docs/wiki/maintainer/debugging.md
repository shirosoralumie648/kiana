# 调试指南

> 目标：出问题时能在**正确的层**定位，而不是盲目 `cargo test --workspace`。
> 文中命令均可直接执行；行为描述以当前源码为准。

---

## 1. 先收集四件事

1. **复现命令**：完整 argv、环境变量（尤其 `KIANA_*`）、工作目录；
2. **模式**：interactive / print / json / rpc（`--mode` 或 `-p`）；
3. **退出码**：`kiana ...; echo $?`；
4. **stdout 与 stderr 分开保存**：很多协议/渲染问题只在其中一路可见。

```bash
kiana -p "..." >/tmp/out.txt 2>/tmp/err.txt; echo "exit=$?"
```

启动阶段耗时（TS 的 `KIANA_TIMING` 等价物）：

```bash
KIANA_TIMING=1 kiana --help 2>&1 | tail -40
```

`kiana_core::timings` 只在该环境变量为 `"1"` 时记录并打印。

---

## 2. 按层定位

`verify-tests` 的某一份失败时，在 GitHub Actions 摘要里查看它的普通失败与 SIGABRT 崩溃条数。重试后通过的不计入失败。日志不全时，按 `verify-part-tests-几` 里的 `nextest-几.log` 核对已确认的结果。最后的 `verify` 跟着变红，不用单独修。

| 现象 | 优先检查 | 代码入口 |
|---|---|---|
| 编译失败 | 工具链版本、feature、C 工具链、build.rs | `Cargo.toml`、各 crate `build.rs` |
| 启动即退出 | 参数诊断、认证、模型、信任、端点 | `app/mod.rs` 入口与 `app/bootstrap.rs` 的 `run_main` |
| 模型请求失败 | 代理、TLS、认证、SSE、超时 | `kiana-ai/src/http/`、`src/api/` |
| 工具行为异常 | 路径解析、权限/信任、输出截断、沙箱 | `kiana-tools`、`kiana-extensions::builtins` |
| TUI 花屏/输入异常 | 终端能力、备用屏、resize、转义序列 | [终端输入与帧](../../../crates/kiana-coding-agent/src/terminal_ui/mod.rs)、`kiana-tui` |
| 扩展加载失败 | `ExtensionHost` 生命周期、loader、JS 栈 | `kiana-extensions` |
| 会话丢失/格式错误 | JSONL 写入、键序、cwd、迁移 | `kiana-session-core` |
| 卡死/不返回 | 事件流未 end、取消未传播、锁重入 | `agent_loop.rs`、`local` set |
| 崩溃 | panic 钩子、崩溃日志 | `setup.rs`、`kiana-resources/src/crash_log.rs` |

### 2.1 主线程卡顿日志

开发构建（`cfg!(debug_assertions)`）下，Agent 与 Work 的 TUI 启动 `MainThreadStallMonitor`：后台线程每 10ms 查看主线程心跳，主线程超过 50ms 没打点就向 `kiana::tui::stall` 记录一条 `warn`，字段为 `main_thread_stalled_ms` 和 `phase`（`agent_poll`/`agent_draw`/`agent_input`/`agent_dispatch`/`agent_idle` 等）。同一段卡顿只报一次，下一次打点后重新计时；release 构建不启动该线程。它不需要也不会读取新的环境变量。

---

## 3. 构建问题

### 3.1 工具链

- edition 2024，`rust-version = "1.97"`；用 `rustc --version` 确认。
- workspace 的依赖是**精确 pin**；不要为了让某个依赖“更新一点”而改版本，
  这会破坏与 TS 的字节级对齐。

### 3.2 扩展运行时与 C 工具链

`kiana-extensions` 默认启用 `runtime`（rquickjs + oxc）。若构建时报 C 编译器相关错误，
先确认 `cc`/`clang` 可用；若只想编译其他 crate：

```bash
cargo check -p kiana-extensions --no-default-features
cargo check -p kiana-coding-agent --no-default-features
```

`--no-default-features` 会改变公开面（扩展运行时消失），只用于定位构建问题。

### 3.3 模型目录 build.rs

`kiana-ai/build.rs` 读取模型目录数据：优先 `KIANA_MODEL_DATA_DIR`，否则用仓库内
`crates/kiana-ai/data/`。因此普通 `cargo build` 不需要 Node。若报找不到数据，
按 [build.rs](../../../crates/kiana-ai/build.rs) 检查所选目录及其 `.manifest.json`。
清单必须覆盖目录中的模型 JSON，且各文件摘要要匹配。

### 3.4 磁盘

日常编译只保留行号，依赖库不带调试信息，崩溃时仍能看到文件和行。要用调试器逐行看变量时，加
`--profile debugging` 单独编一份。`[profile.test]` 完全不带调试信息。
如果磁盘吃紧：只跑受影响 crate 的测试，不要反复全量构建，过时的产物用 `cargo clean` 清掉。

---

## 4. 启动问题

启动从 `app/mod.rs` 进入 `app/bootstrap.rs` 的 `run_main`，源码注释标注各阶段。

| 错误/现象 | 原因 | 处理 |
|---|---|---|
| `Error: ...` + 退出码 1 | 参数诊断或启动期致命错误 | 看 stderr 原文；`FatalStartupError` 由 panic 钩子映射成 Node 风格 |
| `no models available` | 未配置凭据/模型，或远端目录不可用 | 配置 auth；或用 `--model`；离线时用内置/缓存模型 |
| 一直询问信任 | 项目未受信任 | 交互确认并检查 `ProjectTrustStore`。也可通过 `--trust-project` / `--no-trust-project` 显式选择 |
| `Extension runtime engine is not installed` | `ExtensionHost` 未创建/创建太晚/被提前 drop | 确认入口先创建宿主；不要在 `main` 前做扩展加载 |
| 会话 cwd 不存在 | 会话文件记录的目录被移动/删除 | 交互模式会提示重选；非交互模式报错退出 |
| 端点相关报错 | `KIANA_API_BASE_URL` 未配置 | 按[模型、凭据和环境变量](../10-engineering-operations.md#模型凭据和环境变量)配置 |

`--offline` / `KIANA_OFFLINE=1` 会设置 `KIANA_SKIP_VERSION_CHECK=1` 并跳过网络刷新。

---

## 5. 模型/网络问题

### 5.1 先区分“请求没发出去”和“响应解析失败”

- 请求没发出去：认证、代理、DNS、TLS、超时；
- 发出去了但失败：HTTP 状态、SSE 分块、JSON 解析、事件映射、取消。

`kiana-ai` 的 provider 适配器把厂商响应翻译成统一的 `AssistantMessageEvent`；
按当前 provider 的错误类型、HTTP 状态、错误码和取消分支定位，再核对适配层对用户呈现的文案。协议字段以当前测试为准。

`scripts/test_chinese_compaction_tui.py` 的发送前预检用例使用默认工具和 32000 token 窗口。等待压缩或回复失败时，先看追加长消息后的摘要和普通请求次数，再看隔离会话里的检查点数、最后一次回复的结束原因和预算。预算数字只从终端或会话错误中提取，缺失时不能据此断定请求被预检拦下。

### 5.2 代理

`kiana-core::http_dispatcher` 统一配置代理与空闲超时；启动时先应用 bootstrap 设置，
之后设置加载完再应用一次。若代理只在某些请求生效，检查这两次调用之间的路径。

### 5.3 用测试复现协议问题

provider 的流式行为有 `wiremock` 测试与黄金 fixture：

```bash
cargo test -p kiana-ai --tests -- <相关测试>:: --nocapture
```

不要用真实 API key 跑测试；测试禁止真实网络（[架构参考](../reference/ARCHITECTURE.md) §4.8）。

---

## 6. 工具问题

- **路径**：工具参数里的相对路径基于会话 cwd；`kiana-core::paths` 做词法规范化，
  不碰文件系统（除少数函数）。
- **权限/信任**：项目未受信任时，项目级配置与扩展不会加载；某些工具可能被拦截。
- **输出**：大输出会被截断/落盘（见 `kiana-tools/src/truncate.rs`、
  `output_accumulator.rs`），模型看到的是截断后的文本。
- **bash/powershell**：环境变量会被注入 `KIANA_SESSION_ID` 等；`!`/`!!` 命令不注入。
- **编辑冲突**：文件修改有队列（`file_mutation_queue.rs`）；并发编辑同一文件的顺序
  由该队列保证。

---

## 7. TUI 问题

1. 先检查是否重定向了标准输入或输出。打印、JSON 和 RPC 模式不启动 TUI。临时终端使用逐行输入。
2. 以相同参数分别尝试 `--tui-mode regular` 和 `--tui-mode fullscreen`。在合一终端里，两种标签共用同一个终端设备。记录 `TERM`、`COLORTERM`、终端尺寸和是否经过 tmux 或 SSH，避免附上整个环境变量表。
3. 点击异常时查看[鼠标解析](../../../crates/kiana-coding-agent/src/terminal_ui/mouse.rs)和对应视图的 `pointer.rs`。先缩放窗口再复现一次，区分命中区域过期和输入事件未送达。
4. 正常退出由 [`Device::drop`](../../../crates/kiana-coding-agent/src/terminal_ui/frame.rs) 关闭鼠标、恢复光标和屏幕模式，并停止终端。强制终止进程可能跳过清理。在 Unix 终端执行 `reset` 可恢复显示。
5. 排查崩溃时可用 `RUST_BACKTRACE=1` 在本地复现，分享前移除用户名、路径、提示词和凭据。仅当宿主调用过 [crash_log](../../../crates/kiana-resources/src/crash_log.rs) 的记录接口时，才会有相应的 `crashes.json`。不要把缺少记录当作没有崩溃的证据。

---

## 8. 扩展问题

1. 确认 `ExtensionHost` 已创建且存活（见 §4）；
2. 看加载器错误：TS 路径解析、去类型、CJS 转换、虚拟模块；
3. JS 异常先保留脱敏后的栈与扩展入口文件名，核对实际加载的路径和版本。
4. 事件顺序：扩展的 `on(...)` 回调与代理事件同线程分发；如果事件“丢了”，先确认
   扩展是否在加载完成前注册、是否被 `dispose` 取消；
5. 关闭：扩展运行时在 Drop 时显式关闭；不要在回调里 `tokio::spawn` 持有 JS 值。

---

## 9. 会话与持久化问题

- 会话文件是一行一个 JSON；键序与数字格式由 `kiana-json` 保证；
- 写入失败会作为运行期持久化错误返回，不会静默；
- 旧会话打不开：先看 `kiana-coding-agent/src/migrations.rs` 是否有对应迁移；
- 会话 cwd 丢失：见 §4；
- 不要手工编辑 JSONL 后期待键序稳定；需要修复时用程序读写并保持原有键序。

---

## 10. 卡死与并发问题

### 10.1 `result()` 永不返回

最常见原因：agent loop 内部失败或 panic，流没有 `end()`。检查：
- provider 是否返回错误；
- `convertToLlm`/钩子是否 panic；
- 是否在等待一个已经放弃的任务。

### 10.2 取消没有生效

取消是 `CancellationToken` 的**协作式**传播：工具/请求必须主动检查。检查：
- `stream_fn` 是否把 signal 传给了 HTTP 客户端；
- 工具批次是否在每次调用后 `is_aborted`；
- 扩展回调是否阻塞了单线程（会拖住取消）。

### 10.3 借用/重入 panic

单线程 crate 里常见 `RefCell` 重入或 `Mutex` 嵌套。注意：
- 本仓库的 `lock()` 辅助通常忽略 poisoning（`unwrap_or_else(|p| p.into_inner())`），
  所以一次 panic 不会让后续锁全部失败，但状态可能不一致；
- 不要在持锁时调用可能重入的用户回调。

### 10.4 看不到日志

启动和退出、诊断计数及无界面记忆回执使用 tracing；记忆回执只记录发生事件，不记录正文。其他旧调用点仍待迁移（#523）。

代码只用 `tracing` 打点。进程启动后，`kiana.log` 是 tracing 的默认输出：警告和错误不设环境变量
就会写进 `<agentDir>/logs/kiana.log`，格式仍是 `<时间> <级别> <target>: <消息>`，沿用 8 MiB × 5 份
轮转和只写元数据的隐私规则。`KIANA_LOG` 只控制这个文件的级别（`off`/`error`/`warn`/`info`/`debug`/`trace`，
默认 `info`；别名与非法值回退见 `kiana_config::logging`）。第三方库的 target 默认不收。

终端界面运行时日志不往 stderr 写；只有显式设置 `RUST_LOG=<级别>` 才把同样的事件镜像到 stderr，
协议 stdout 与诊断 stderr 仍分开。Host 自己的 `--log` 诊断文件与 panic hook 保持独立。实现见
`crates/kiana-core/src/tracing_init.rs`、`crates/kiana-config/src/logging_runtime.rs` 和
`crates/kiana-coding-agent/src/main.rs`。

---

### 10.5 监听器的回调顺序偶尔出错

先记录发送、各个监听器的进入和退出、对端收到消息这几个事件。后台线程有可能先于调度函数返回就开始工作。检查扩展 UI 是否在调用方的同步栈内执行时，直接比较[调度线程和回调线程](../../../crates/kiana-extensions/tests/extension_ui_prompt.rs)的 ID。增加休眠时间容易掩盖问题。

[MCP 进程内传输](../../../crates/kiana-mcp/src/transports/in_memory.rs)用于在测试中连接客户端和模拟服务。监听器里的回复会立刻占据队列位置，等本轮所有监听器退出才交给对端。若对端已经在处理上一条消息，它也要在未就绪的队首停下。排查时同时检查[发送侧的就绪标志](../../../crates/kiana-mcp/src/transports/in_memory/emission.rs)与接收侧的 `front_ready`。这个顺序约定只适用于进程内传输，不能据此推断外部 stdio 或 HTTP 服务的响应时序。

```sh
cargo test --locked -p kiana-mcp --tests -- in_memory::
cargo test --locked -p kiana-extensions --tests -- extension_ui_prompt::
```

## 11. 常用命令

```bash
# 只检查受影响的 crate
cargo check -p kiana-agent-core --all-targets
cargo test -p kiana-json
cargo test -p kiana-ai --tests -- <name>:: --nocapture

# 文档构建（检查 intra-doc link / 私有项链接 / 代码块）
RUSTDOCFLAGS='-D warnings' cargo doc -p <crate> --no-deps

# 格式检查（不要自动格式化）
cargo fmt --all -- --check

# 全量（昂贵）
cargo test --workspace
```

调试 panic：

```bash
RUST_BACKTRACE=1 kiana -p "..." 2>&1 | tail -80
```

---

## 12. 不要做的事

- 不要为了“先跑起来”把公开错误换成 `anyhow` 或改错误文案；
- 不要重新生成黄金文件来让测试变绿；
- 不要在库代码里加 `unwrap()`/`expect()` 除非能写清不变量；
- 不要用 sqlite 实现明确声明“不支持”的平台后端；
- 不要在未确认归属时回滚工作区里的用户改动。
