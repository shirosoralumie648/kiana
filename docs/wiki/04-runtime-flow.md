# 进程启动与一次请求

| 页面字段 | 内容 |
| --- | --- |
| 页面范围 | CLI 启动、运行时组装、模式分发、Agent 请求、事件流和关闭清理 |
| 负责维护者 | `kiana-coding-agent`、`kiana-session`、`kiana-server` 模块维护者 |
| 最后核对 | 2026-12-27，核对系统提示词动态段与 `<environment>` 增量 patch |
| 权威性 | 本页以当前 Rust 调用链为准；具体 CLI flags 以参数定义和 `kiana --help` 为准 |

## 进程入口

主入口位于 `crates/kiana-coding-agent/src/main.rs`。应用建立 current-thread Tokio runtime 和 `LocalSet`，然后进入库级 CLI 启动流程。使用 `LocalSet` 是因为扩展运行时和部分 session state 使用 `!Send` 类型。

```text
kiana main
  → CLI bootstrap / 参数与环境整理
  → 选择工作树、执行适用的迁移、加载初始设置
  → SessionManager 打开或创建会话
  → 工厂按会话目录处理信任、模型、资源、工具和扩展
  → AgentSessionRuntime 与 AgentSession
  → 按 AppMode 分发
```

上图描述需要创建会话的常规请求。排查启动问题时先判断进程走到哪一步。

| 看到的现象 | 先看哪一段 | 分支与可观察结果 |
| --- | --- | --- |
| 只有帮助或版本信息 | [进程入口](../../crates/kiana-coding-agent/src/main.rs) | 单独的帮助和版本参数在创建 Tokio 运行时之前返回。组合参数中的帮助还可能收集扩展选项 |
| 没有打开本地对话 | [顶层分派](../../crates/kiana-coding-agent/src/app/subcommands.rs) 和[引导流程](../../crates/kiana-coding-agent/src/app/bootstrap.rs) | 子命令可以提前返回。普通 ACP 请求把工厂交给编辑器适配层，等待工作区请求 |
| 打开了已有的 Work | [会话选择](../../crates/kiana-coding-agent/src/app/session_selection.rs) | 显式选择、分叉、续接和命名会话优先。默认本地持久 Work 才按目录复用 `WorkspaceHome` |
| 执行环境与启动目录不同 | [运行时工厂](../../crates/kiana-coding-agent/src/app/session_runtime.rs) | 工作树准备和会话恢复都可能影响实际目录。核对 `session_cwd` 以及该目录的信任和设置 |
| 没出现全屏终端 | [输出分类](../../crates/kiana-coding-agent/src/app/startup_args.rs) 和[应用分派](../../crates/kiana-coding-agent/src/app/modes/application.rs) | 协议模式优先。非文本输出、打印参数或重定向都会影响交互判定。临时交互使用逐行输入，常规交互进入 Kiana 原生会话或工作台。Agent 默认使用普通屏幕 |

`CliExit` 同时承载错误和提前结束。比如用户拒绝跨项目分叉时，命令可以返回 0，且没有进入模型请求。定位这类问题应同时核对退出码、诊断和是否创建了会话。

## 模式分发

| 模式 | 所有者 | 职责 |
| --- | --- | --- |
| Interactive Agent | `kiana-coding-agent` 的 `agent_tui` 和 `terminal_ui` | 进程内 RPC 接入会话，原生终端显示对话、工具和审批 |
| 个人 Work 首页 | [交互分派](../../crates/kiana-coding-agent/src/app/modes/interactive.rs) → [work_tui](../../crates/kiana-coding-agent/src/app/work_tui/mod.rs) | `kiana work` 启动原生界面，个人会话处理管家消息，Office 调度团队。`/web` 共享当前会话 |
| 浏览器工作台 | [个人工作台服务](../../crates/kiana-server/src/daemon/desk.rs) | `kiana work --web` 独立启动同一个人档案的回环服务并持有调度器 |
| 经典 Work 和项目 Work | `agent_tui` | `kiana work --classic` 和 `kiana --app work` 保留已有焦点或打开对应 PM Home |
| Print / JSON | `kiana-server` | 单次提示或流式事件输出 |
| RPC | `kiana-server` | 供其他进程驱动会话的流协议入口 |
| Daemon | `kiana-coding-agent`、session services | 无前台终端的计划任务与服务任务 |
| ACP / Host | `kiana-host`、`kiana-server` | 适配外部编辑器与本机控制面协议 |

显式 Work 缺少可持久化的账本时，应用分派返回退出码 2。打开目标失败时返回 1。这两个分支都发生在启动常规终端客户端之前。

常规本地交互中，`kiana`（含 `--app agent`）和 `kiana work` 进入同一个[终端外壳](../../crates/kiana-coding-agent/src/app/modes/unified.rs)，分别以 Agent 和个人 Work 为首个标签。首次切换才启动另一个标签，两边各自持有会话、输入和审批。项目 `--app work`、`kiana work --classic` 和临时、远程或外部客户端会话使用各自的启动路径。详见[产品模式](02-product-modes.md)和[终端 UI](09-terminal-ui.md)。

## 一次模型请求

```mermaid
sequenceDiagram
    actor User as 用户或集成客户端
    participant UI as 终端/UI adapter
    participant Session as AgentSession
    participant Agent as Agent loop
    participant Model as ModelRuntime/provider
    participant Tool as 工具与权限管线
    User->>UI: 提交消息
    UI->>Session: prompt / RPC 命令
    Session->>Agent: 追加输入并启动本轮
    Agent->>Model: 模型请求
    Model-->>Agent: 流式内容或工具调用
    opt 模型请求工具
      Agent->>Session: 工具调用
      Session->>Tool: policy → approval → sandbox/execute
      Tool-->>Session: 工具结果、拒绝或失败
      Session-->>Agent: 工具结果事件
      Agent->>Model: 后续模型请求
    end
    Agent-->>Session: AgentEvent 流
    Session-->>UI: 事件、最终消息与运行状态
    UI-->>User: 显示结果
```

每个箭头都必须有协议或类型边界。实时 UI 的进度、权限卡和最终响应是会话事件投影，不是第二套工具执行逻辑。

每轮请求前，会话按当前生效状态编译分层系统提示词，并与前一份系统消息的 sections 比较。主会话首轮会带上完整的 `<environment>` 段（内容见[当前环境与生效边界](05-agent-model-and-tools.md#当前环境与生效边界)）；之后权限档位、模型、日期、项目信任、审批/提问通道、沙箱或网络状态发生变化时，只把变化的段作为新的 system 消息 patch 加入本轮请求，不改写已有消息，也不重排或改写首条系统提示词开头。状态没有变化时不追加新的 system 消息。

## 会话与模型的所有权

`AgentSession` 是执行门面，连接 `Agent`、`ModelRuntime`、`SessionManager`、资源、工具和监听器。`Agent` 拥有模型循环和内存中的事件状态。`SessionManager` 负责写入及恢复本地会话记录。Work 的持久工作状态由 Work Engine 管理，与会话聊天历史不是同一数据表或同一标识。

上下文被转换为模型可用消息前，可能经过资源提示组装、上下文变换、压缩和工具可见性计算。模型不能直接决定 UI 权限；工具执行必须回到 session 的策略与授权链。

## 定时任务的会话上下文

新建任务保存时固化首次计划，重新启用从启用时刻重算；旧记录缺少生效历史时保守初始化，不追溯派发。并发写入检查版本，到期槽位按宽限规则处理。自定义 CronStore 须声明并实现按任务版本、槽位和 owner 原子创建执行记录；旧实现默认在 tick 持久写之前报不支持。取消只是账本状态，不保证进程已停止或旧进程与后续任务互斥。若启动失败后无法将已写入的执行记录标为 unknown，或释放 owner 连续 16 次发生版本冲突，调度器报错并可能保留 pending；需在存储故障或竞争结束、原 owner 退出后由后续扫描恢复。

执行中的交付认领、确认、取消和收尾原子更新当前记录；取消保留为账本终态，不表示执行已停止。自定义 CronStore 须声明并实现锁内原子更新；旧实现默认在 tick 持久写之前报不支持，不能安全调度。

定时任务通过 `contextFrom` 引用最多 8 个会话（会话 ID 或 `.jsonl` 文件名），每次触发的上下文总预算为 64 KiB，结构化报告、提示和会话正文都计入预算。来源先按 ID 排序，再分配预算，因此交换 `contextFrom` 顺序不会改变结果。每个来源最多保留最近 50 条记录；分配预算时先给所有来源保留最新的一条完整记录，再用余量放置更早的记录。放不下的超大单条不会输出半截 JSON，而是输出带 `incomplete: true` 的 `cron_context_incomplete_record` 标记（含来源、记录编号、总条数、原字节数和截断预览）。

提示词中的 `<cron-session-context>` 以 `cron-context` 报告开头：逐来源标明 `included`、`empty`、`read_failed` 或 `not_selected`，选中的记录范围（如 `records=2-51/51`），完整与不完整条数，以及因条数或字节上限省略的数量。空会话、读取失败（只给出不含路径的错误类别）和读取成功但未选入分别表示；报告本身不写入本机路径或私聊正文。任一来源未选入、有省略或有不完整记录时，报告标为 `material_incomplete`（材料不全），提示模型仍可生成普通摘要，但不能把缺失材料说成“没有变化”，并给出用 `kiana sessions list --all --json` 回看、调整 `contextFrom` 后重跑的入口。来源完整时报告标为 `material_complete=true`。执行进入模型回合前将版本为 1 的结构化报告写入该次执行账本；写入失败或记录已不再运行时停止回合。使用 `kiana work schedule-history <账本目录> <任务 ID> <开始时间> <结束时间>` 可按区间查看执行 ID、逐来源状态与范围，旧记录或未进入模型回合的记录显示证据未知。报告证明材料已准备；执行失败或中断时不能证明模型已收到。账本只保存来源标识及计数，不保存会话正文或本机路径。独立使用 `CronSessionHost` 时需设置账本目录才会持久化，Work 后台入口会设置。旧版程序可读带新字段的账本，但旧版写回执行记录可能丢弃该证据；升级读取旧记录时缺省为未知。

定时任务配置了 `script` 时，调度器先在受管沙箱里运行脚本（只允许写 `KIANA_CRON_STATE_DIR` 指向的每任务状态目录）。脚本输出符合约定 JSON 时，`decision = "skip"` 直接记为一条 `skipped_no_change` 执行记录并跳过模型回合，`decision = "wake"` 只把 `payload` 放进 `<managed-script-output>`；不是约定 JSON 时仍把整段脚本输出交给模型。调度器在每次派发前后检查 `deadline`、`max_runs` 和脚本 `finish: true`，连续失败 3 次自动暂停；停止与暂停写入任务状态和原因，并通过 tick 报告的通知列表只通知一次。脚本输出约定和状态原因见[后台任务与对话结束后的收尾](user/background-tasks.md#定时任务)。

Windows 进程启动指纹按完整整数落盘，派发认领时可以精确核对；此前已舍入的记录无法恢复原值。旧版本或使用 JavaScript 数值读写记录的程序重新写入时仍可能舍入大整数，切换版本前应停止旧程序写入并备份账本。

每次定时模型回合的原始任务提示后附独立 `<cron-run-context>` 段，包含调度器选择的槽位（Unix 秒和 UTC 时间）、进入模型派发前的轮次开始时刻（Unix 秒和 UTC 时间），以及任务配置中的时区字符串。恢复 pending 时沿用同一个槽位；仅当任务版本化策略的原槽位证据与 pending 一致时，另附原定时间和补跑理由。其余槽位的原定时间来源未知，不冒称为用户最初设置的时刻；按用户请求的时间依据解释。任务提示正文仍保持独立，运行上下文按 XML 数据转义。跨日派发路径包含固定时钟回归用例。

## 流式和结束语义

模型内容以事件流进入 Agent loop。单次工具结果可以晚于其他并行工具结果到达，但并入模型历史时遵守 Agent loop 为调用设置的顺序。取消、预算停止、模型流失败、工具拒绝和正常完成属于不同终态。

调用方需要同时观察事件流与执行任务的错误/取消状态，不能假设没有终态消息就代表“仍在工作”。每个入口应在结束时完成事件流、关闭监听器、持久化最后状态并释放运行时资源。

在 Code Mode 中，嵌套工具可以要求停止当前脚本。[调用队列](../../crates/kiana-codemode/src/runtime/execution/queue.rs)在派工前和工具返回后都检查取消信号。即使监听任务尚未运行，也不会把普通回复交给脚本继续执行，排队的下一项也会停下。已发生的外部操作仍需核查。被中止的脚本保留先前输出，未提交的 `store()` 更新不会写入会话。可用[调度测试](../../crates/kiana-codemode/tests/execution/cancellation.rs)和[会话测试](../../crates/kiana-session/tests/external_permission.rs)复核这些行为。

## 关闭和恢复

- CLI 收到正常退出、用户取消或底层失败后都要调用 session/runtime 的清理路径。
- 工具和 agent task 使用 `CancellationToken` 等明确取消信号。进程结束不能补造成功结果。
- 持久化失败需对用户显式报错，避免把只在内存里的更改显示为已保存。
- 恢复遵循会话格式和 Work 运行检查点。无法证明副作用是否发生时，保留不确定状态并要求查证。

改动某入口时同时检查其 bootstrap、interactive/noninteractive 分发和 `dispose` 路径。
