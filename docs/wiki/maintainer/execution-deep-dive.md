# 执行流程：从进程启动到一次任务结束

> 本文只描述**当前源码实际做什么**，每一步都给出文件与函数。若行为与文档冲突，
> 以源码和测试为准，并请修正本文。
>
> 阅读建议：先看第 1、4、5 节；需要调试时再看第 3、8、9 节。

---

## 1. 进程入口

[main.rs](../../../crates/kiana-coding-agent/src/main.rs) 从调用时的可执行文件名和第一项
参数分发。安装别名 `kiana-host` 与子命令 `kiana host` 直接交给 `kiana_host::run_with_args`。
安装别名 `kiana-rpc`、开发用的 [RPC 二进制](../../../crates/kiana-coding-agent/src/bin/kiana-rpc.rs)
和子命令 `kiana rpc` 共用 RPC 启动路径。普通 `kiana` 使用同一启动函数的普通模式。

[entrypoint.rs](../../../crates/kiana-coding-agent/src/entrypoint.rs) 先处理适用平台上的
常驻终端入口和独立的帮助、版本查询，再配置进程并构建单线程 Tokio runtime。
RPC 路径向参数注入 `--mode rpc`。随后 `LocalSet::block_on` 运行库入口
`kiana_coding_agent::main`，冲刷输出，返回进程退出码。
`LocalSet` 让扩展运行时（rquickjs）和部分 `!Send` 会话状态留在所属线程。装配的
`ExtensionHost` 必须在资源和扩展加载前就绪。

---

## 2. 启动编排：`run_main`

[app/mod.rs](../../../crates/kiana-coding-agent/src/app/mod.rs) 先提取全局开关，独立入口由
[app/subcommands.rs](../../../crates/kiana-coding-agent/src/app/subcommands.rs) 分发，其余交给
[app/bootstrap.rs](../../../crates/kiana-coding-agent/src/app/bootstrap.rs) 的 `run_main`。
原 43 步的编号注释分散在 `subcommands.rs`、`bootstrap.rs`、`startup_args.rs`、
`startup_session.rs`、`modes.rs` 和 `background.rs`，按下列阶段查找更直接。

### 2.1 早期短路与参数

`initialize` 安装主题校验、组装扩展工厂、初始化本机日志，并处理 `auth`、`config`
等可提前结束的命令。
[app/startup_args.rs](../../../crates/kiana-coding-agent/src/app/startup_args.rs) 解析参数、校验
冲突、选择输出模式并准备显式请求的工作树。RPC 或 JSON 接管 stdout 后，经 `Output`
发送的普通诊断转到 stderr。

### 2.2 启动设置、信任与模型

[app/startup_session.rs](../../../crates/kiana-coding-agent/src/app/startup_session.rs) 迁移旧配置、
读取启动设置、配置 HTTP 代理与 TLS，并建立运行期工厂。读取启动设置时，信任尚未
确定的项目按不受信任处理。工厂在 [app/runtime_project.rs](../../../crates/kiana-coding-agent/src/app/runtime_project.rs)
解析目录的信任，再在 [app/runtime_services.rs](../../../crates/kiana-coding-agent/src/app/runtime_services.rs)
装配项目资源和扩展。项目未获信任时，默认跳过项目设置及受信任条件约束的资源。
离线时，模型目录使用内置与已缓存的数据。
`--list-models` 等需要运行期数据的查询由 `run_modes` 处理。

### 2.3 会话选择

`sessionDir` 优先级为 `--session-dir`、`KIANA_CODING_AGENT_SESSION_DIR`、设置。
`startup_session::open_startup_session` 交给
[app/session_selection.rs](../../../crates/kiana-coding-agent/src/app/session_selection.rs) 打开或新建会话。
`--continue`、`--resume` 和选择器可以指定已有 JSONL。若该会话原来的目录不存在，
交互模式允许重选，非交互模式报错退出。`--name` 追加会话名。
ACP 由 `run_main` 提前交给 `run_acp_mode`，适配器通过工厂按工作区创建会话。

### 2.4 运行时与服务装配

`CreateAgentSessionRuntimeFactory` 将设置、认证、模型、资源加载器、扩展宿主、工具集合、
主题和会话管理器装配为 `AgentSessionRuntime`。初次创建和切换、导入、分叉会话时都可调用
该工厂，按目标目录重建服务。扩展加载失败进入启动诊断。

### 2.5 模式分发

| `AppMode` | 调用 | 说明 |
|---|---|---|
| `Rpc` | `run_rpc_mode` | 行协议 JSON-RPC |
| `Interactive` | [`run_interactive_mode`](../../../crates/kiana-coding-agent/src/app/modes/interactive.rs) | 通常进入原生终端。布局由 `--tui-mode` 和用户设置选择 |
| `Print` / `Json` | `run_headless_mode` | 单次执行 / 逐行 JSON |

[应用分派](../../../crates/kiana-coding-agent/src/app/modes/application.rs)先恢复 Agent 或 Work 焦点，
再选择处理器。临时交互会话走 `ephemeral_terminal`，临时 RPC 走 `ephemeral_rpc`。
Work 首页在没有初始消息和图片时可直接进入个人工作台。启动会保留已选中的工作焦点，
详见[终端界面](../09-terminal-ui.md)。

---

## 3. 会话与代理的边界

- `AgentSession`（`kiana-session/src/agent_session/`）是**业务门面**：
  持有 `Agent`、`ModelRuntime`、`SettingsManager`、`SessionManager`、事件监听器；
  公开 `prompt`、`abort`、`set_model`、`subscribe`、`dispose` 等。
- `Agent`（`kiana-agent-core/src/agent.rs`）是**循环的持有者**：
  消息、模型、工具、思考级别、steering/follow-up 队列、订阅者。
- 事件订阅：前端通过 `AgentSession::subscribe` 注册监听器；Agent 产生
  `AgentEvent`，会话层转发给监听器，同时由会话层负责持久化与压缩。

会话线程辅助函数 `run_on_session_thread` / `spawn_on_session_thread`
（`agent_session/session_thread.rs`）用于把工作投递回会话所在线程，避免跨线程访问 `!Send` 状态。

---

## 4. 一次任务的入口

```text
用户输入
  → 前端（interactive/print/rpc）调用 AgentSession::prompt(text, options)
  → AgentSession 把输入转成 AgentMessage，加入队列
  → Agent::prompt / prompt_messages
  → agent_loop(...) 或 agent_loop_continue(...)
  → 返回 AgentEventStream（事件流）
```

`agent_loop`（`kiana-agent-core/src/agent_loop.rs` 的 `agent_loop`）是**同步返回流**的：

- 创建 `AgentEventStream`；
- `tokio::spawn` 一个任务运行 `run_agent_loop`；
- 循环正常结束时 `stream.end(messages)`；
- 循环失败（provider 报错、`convertToLlm` panic 等）时任务直接退出，
  调用方须按失败或取消路径处理，事件流保持 pending。
  调用方若只等 `result()`，会永远 pending；必须同时处理失败/取消路径。

`agent_loop_continue` 在创建流之前做两项校验：上下文不能为空、最后一条不能是
assistant 消息。

---

## 5. Agent loop 状态机

核心函数：`run_loop`（`agent_loop.rs` 的 `run_loop`）。

```text
run_agent_loop
 ├─ declare_tool_changes(context, prompts)     // 工具声明变化 → 合成消息
 ├─ emit AgentStart / TurnStart
 ├─ 对每条初始消息 emit MessageStart / MessageEnd
 ├─ resolve_stream_fn
 └─ run_loop
      outer loop:
        inner loop（while 有工具调用或有待处理 steering）:
          1. 若有上一轮：prepare_next_turn（可替换 context/model/thinking）
          2. 取 steering 消息（poll_steering）
          3. declare_tool_changes + emit 消息事件
          4. prepare_request（可再次替换 context/model/thinking）
          5. stream_assistant_response：
             transform_context → convert_to_llm → get_api_key
             → stream_fn → 逐事件转成 AgentEvent（MessageStart/Update/End）
          6. stop_reason 为 Error/Aborted：
                finish_turn → TurnEnd → AgentEnd → 返回
          7. stop_reason 为 Length：工具调用参数可能被截断，
                全部按失败处理（不执行）
          8. 否则执行工具批次（顺序或并行）
          9. 工具结果写入 context 与 new_messages
         10. finish_turn → TurnEnd
         11. decision == End → AgentEnd → 返回
         12. decision == Continue → 记录显式继续
         13. 继续条件：有更多工具调用 / 有 steering / 显式继续
        inner 结束:
          - 取 follow-up 消息；有则回到 outer
          - 显式继续则再跑一次
          - 否则 emit AgentEnd 并返回
```

### 5.1 消息与上下文变换

- `transform_context`（可选）：裁剪旧消息、注入外部上下文；
- `convert_to_llm`（必需）：把 `AgentMessage[]` 转成模型能理解的 `Message[]`；
- `prepare_request`：在真正请求前调整模型/思考级别/上下文；
- `prepare_next_turn`：在下一轮开始前调整，常用于压缩后替换上下文。

### 5.2 工具批次

[`execute_tool_calls`](../../../crates/kiana-agent-core/src/agent_loop/tool_scheduler.rs) 按助手消息
中的原顺序准备并执行工具。[并发分类](../../../crates/kiana-agent-core/src/tool_concurrency.rs)
将工具分为 `Shared` 与 `Exclusive`。未申报并发能力的工具默认 `Exclusive`。
全局 `Sequential` 模式也会让调用独占执行。

1. 组内依次发送 `tool_execution_start` 并准备调用，包括参数校验、钩子和授权。
2. 只把相邻的 `Shared` 调用合成一组并发执行。每组默认最多 8 个；`Exclusive` 调用独占一组。
   准备阶段改写参数后如果变为独占，先完成上一组，再运行已准备的调用。
3. 组内的 `tool_execution_end` 随完成发出。工具结果和已计费用量按源顺序写入批次，
   再检查新输入或取消。

`stop_reason == Length` 时，消息可能包含不完整的工具参数，整批按失败处理。

### 5.3 steering 与 follow-up

队列条目的要求只在该条消息写入会话时追加，与正文共用投递时点。队列保留来源，编辑后的文字在投递时成为原文。

- **steering**：用户在代理运行期间输入的消息。`poll_steering` 按配置的
  `QueueMode`（一次一条 / 一次全部）取；
- **follow-up**：代理本应停止时检查的后续消息；有则继续外层循环；
- 这两条队列保留任务进行中提交的输入，并在各自的消费点进入上下文。

---

## 6. 模型请求与流式响应

`stream_assistant_response`（`agent_loop.rs` 的 `stream_assistant_response`）做这些事：

1. `transform_context` → `convert_to_llm` → `normalize_context`；
2. 解析 API key（过期 token 场景下可能异步刷新）；
3. 合并客户端身份，注入取消信号；
4. 调 `stream_fn(model, context, options)` 得到 `AssistantMessageEventStream`；
5. 循环 `recv()`：

   - `Start`：把 partial assistant 消息放进上下文，发 `MessageStart`；
   - `Update`：发 `MessageUpdate`（前端增量渲染）；
   - `Done`/`Error`：取最终消息（`result()` 在终态事件 push 时已提交），替换 partial，
     发 `MessageEnd`。重试发生在 `kiana-ai` 的 provider/`provider_retry` 内部；
     `agent_loop` 只消费终态事件，**不再重试**。

`stream_fn` 的默认实现由 `kiana-agent-core/src/stream_fn.rs` 提供，最终进入
`kiana-ai` 的 provider 适配器。provider 负责把各自的 SSE/JSON 流翻译成统一的
`AssistantMessageEvent`。改动时核对当前 provider 测试约定的事件顺序、错误分类和取消行为。

---

## 7. 事件到前端

`AgentEvent` 的主要类型（`kiana-agent-core/src/types.rs`）：

- `AgentStart` / `AgentEnd`
- `TurnStart` / `TurnEnd`
- `MessageStart` / `MessageUpdate` / `MessageEnd`
- `ToolExecutionStart` / `ToolExecutionUpdate` / `ToolExecutionEnd`

不同前端的消费方式：

- **会话视图**经[事件适配](../../../crates/kiana-coding-agent/src/terminal_ui/events.rs)关联工具、回合和审批请求，再由 `agent_tui` 重绘。
- **个人工作台**经 [DeskClient](../../../crates/kiana-server/src/daemon/desk/local.rs) 和 Office 查询或修改团队状态。前端只保留导航、草稿和选中项。
- **print**：只关心最终 assistant 文本与退出码；
- **json**：每个事件编码成一行 JSON（键序走 `kiana-json`）；
- **rpc**：把事件包装成协议消息，并处理 stdout 背压。

[内嵌 RPC](../../../crates/kiana-coding-agent/src/terminal_ui/rpc/output.rs) 按发送顺序暂存 JSON 行，接收时再解析。积压达到 64 帧或 4 MiB，等待背压的任务会暂停，直到终端取走当时已排队的帧。此后新到的帧不会延长这次等待。输入仍能传递审批回复和中断。请求单行超过服务端的 8 MiB 上限，终端会在写入前报错。

同步回调不能在终端线程上等接收方。突发输出若会让队列超过 1024 帧或 64 MiB，内置终端会按正常退出流程取消并等待在途审批，再报错结束会话。外部兼容客户端若卡在网络写入，终端会直接停止该连接并报错。回合取消会解除对应的事件等待。服务端关停时先通知客户端停止写入，再等已排队的输出被取走。接收方断开或终端停止会解除等待。

所有前端都必须处理“流没有 `end` 就失败”的情况（见第 4 节）。

---

## 8. 持久化、压缩与导出

- 每轮产生的消息由会话层追加到 JSONL（`kiana-session-core/src/session_manager.rs`）；
- 写入顺序、键序、数字格式是兼容性契约，必须走 `kiana-json`；
- 上下文超过阈值时，`kiana-session-core::compaction` 生成摘要并替换旧消息；压缩本身也可能被取消；
- 分支会话用 `branch_summarization` 生成分叉摘要；
- `kiana-session-core::export` 把会话渲染为 HTML（ANSI → HTML、工具结果、主题）。

持久化失败会作为会话错误向上返回（`AgentSessionError` 中的运行期持久化错误），
不会静默丢失。

---

## 9. 结束、取消与错误

- **正常结束**：`run_loop` 发 `AgentEnd`，`agent_loop` 的任务调用 `stream.end(messages)`；
- **模型错误/中止**：`stop_reason` 为 `Error`/`Aborted` 时，发 `TurnEnd` + `AgentEnd`
  后返回；上层据此显示错误；
- **用户取消**：`AgentSession::abort` → `request_abort` 设置标志并中止 Agent；
  工具批次在每个调用后检查取消，顺序批次会提前 break；
- **进程退出**：正常路径只有两个二进制入口调用 `std::process::exit`；库内另有启动期 panic
  钩子（`kiana-coding-agent/src/cli/setup.rs` 的 `install_fatal_startup_panic_hook`），
  它把 `FatalStartupError` 映射为 Node 风格的 `Error: <message>` 并以 1 退出。
  `run_main` 内部统一返回 `Result<i32, CliExit>`（`CliResult<i32>`），便于测试在进程内断言退出码。

---

## 10. 一个具体例子（print 模式）

```bash
kiana -p "统计 crates 目录下每个 crate 的源码行数"
```

1. `main.rs` 创建运行时与 `ExtensionHost`；
2. `run_main` 解析 `-p`，进入 `AppMode::Print`；
3. 加载设置/认证/模型，打开或新建会话；
4. `run_print_mode` 创建 `AgentSession`，调用 `prompt`；
5. `Agent::prompt` → `agent_loop`；
6. 第一轮：provider 返回一个 `bash` 工具调用；
7. 工具批次执行 `bash`，结果回灌；
8. 第二轮：模型返回最终文本；
9. `AgentEnd` → 会话把消息写入 JSONL；
10. print 前端输出最终文本，进程以 0 退出。

如果中途 Ctrl-C：取消信号沿 `stream_fn`、工具执行、会话写入传播；工具批次停止，
循环以 `Aborted` 结束，前端按该模式的取消契约提交结果。
