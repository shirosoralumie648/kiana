# 架构导览

> 这是面向新人的当前架构讲解，不是实现规范。移植期的模块映射与历史验收见[架构记录](ARCHITECTURE.md)及[旧单元规格索引](spec/README.md)。

---

## 1. 系统形状

Kiana 是以 Work 为中心的编程代理平台。用户从终端、VS Code 集成终端或外部客户端交付任务。代理循环调用
模型，执行模型请求的工具并把结果带回下一轮。会话承载交互与当前焦点，Work 有自己的标识、
运行记录、提交和验收。同一会话可以切换 Work。

- 多厂商模型协议（Anthropic、OpenAI、Google、Bedrock、兼容端点……）；
- 工具（读写文件、搜索、执行命令、MCP、代码沙箱）；
- 会话持久化、上下文压缩、导出；
- Kiana 终端工作台、VS Code 集成终端，以及 print、JSONL、RPC、ACP 等客户端入口；
- 用户扩展（TS/JS 插件）与内建扩展；
- 远端执行环境与可恢复的长任务（durable）；
- 配置、认证、模型目录、信任决策、遥测。

根 workspace 的 30 个 crate 按依赖方向分层。`desktop/` 提供 VS Code 扩展入口，分别在
集成终端启动 Agent 与 Work。Agent 直接在工作目录里执行，Work 可以管理独立的个人工作台。
使用云端或自托管地址时，终端先连接[账号管家](../17-account-pm.md)。执行设备负责登记目录、
项目权限和模型配置。手机和桌面浏览器使用云端的同一份工单和审批记录。
终端、daemon 与宿主 v3 控制面共用 `kiana-session::WorkEngine` 处理 Work 操作、集群、工作流
和角色授权书。

### 七项原生能力

| 能力 | 实现入口 |
|---|---|
| TS/JS 扩展 | `kiana-ext-api` 定义工具、命令与事件接口，`kiana-extensions` 负责加载与 QuickJS 桥接。 |
| WASM PTC | `kiana-codemode` 运行 WASM 中的 QuickJS 脚本，模型可用一段脚本批量调用经宿主桥开放的工具。 |
| 三语言无头 SDK | Rust、TypeScript、Python 复用 `kiana-protocol` 的 `stream-json` 控制协议。宿主在初始化时声明工具，并响应 `call_host_tool`。 |
| ACP | `kiana --acp` 和 `kiana-host --protocol acp` 使用 `kiana-server` 会话适配器服务 ACP 客户端。 |
| SSH `--remote` | CLI 用 `kiana-tools::remote` 连接 SSH，在目标机启动 `kiana-env` 处理工作区文件和 shell 工具请求。 |
| Cloud Mesh Sync | `kiana-protocol::mesh_sync` 定义共享策略、连接帧、relay 帧和状态。CLI 连接入口使用 `kiana-server::mesh_client`，Rust SDK 与桌面桥接复用协议类型。 |
| 工具授权与上游网关 | `kiana-policy` 执行可配置的 Cedar 策略和 OAP 工具护照检查。模型传输用 `kiana-ai::api::upstream_gateway::UpstreamGatewayPool` 选择端点及判断故障转移。 |

---

## 2. 分层与依赖方向

```text
L14  kiana-evals
L13  kiana-coding-agent
L12  kiana-host
L11  kiana-server
L10  kiana-session  kiana-selectors  组装可运行的 AgentSession
L9   kiana-resources
L8   kiana-extensions  扩展运行时与内建扩展
L7   kiana-tools
L6   kiana-desktop-core  kiana-ext-api
L5   kiana-config
L4   kiana-policy  kiana-session-core  kiana-tui
L3   kiana-agent-core  kiana-core  kiana-test-support
L2   kiana-ai  kiana-memory  kiana-pm-core  kiana-sdk
L1   kiana-codemode  kiana-env  kiana-lsp  kiana-mcp  kiana-protocol  kiana-telemetry
L0   kiana-json  kiana-sandbox
```

上图按当前 `Cargo.toml` 中常规的 workspace 依赖最长路径分层。依赖只能向下。
`kiana-memory` 依赖 L0 的 `kiana-json` 与 L1 的 `kiana-protocol`。完整的边表见[架构参考](ARCHITECTURE.md) §2.2。

> 2026-11-07 历史校验记录：扫描当时 32 个 crate 的 `Cargo.toml` 依赖键，按当时分层检查
> **没有**一条边指向更高的层。该统计包含 dev/build 依赖，因此比运行期依赖图更严格。

几个容易困惑的点：

- **`kiana-core` 位于 L3**。它包含路径、配置、子进程、Git、HTTP dispatcher 等
  基础设施，直接依赖 `kiana-ai` 和 `kiana-json`。
- **`kiana-ext-api` 位于中层**，因为它定义的扩展 API 类型需要引用消息、配置、主题等
  下层的类型；`kiana-extensions` 才是运行时。
- **`kiana-core::storage`** 提供会话和 Work 使用的文档事务、工作流检查点，以及 cron 的 JSON 记录存储。
- **`kiana-env` 是独立二进制**，通过 `kiana-json` 编码帧，可以被单独部署到远端机器。
- **`kiana-policy` 与 `kiana-memory`** 分别负责权限审批和 hooks 派发，以及跨会话记忆的存储、
  召回和整合。`kiana-memory` 依赖 `kiana-json` 和 `kiana-protocol`，由 `kiana-session` 调用。
  责任边界见[安全与协议](../07-safety-and-protocol.md)和[数据、会话与记忆](../08-data-and-memory.md)。
- **`kiana-desktop-core`** 是 Kiana IDE 的 Node-API 模块所用的宿主进程管理与事件恢复库。`kiana-host` 为外部客户端提供本地 HTTP、WP21 v3 stdio 与 ACP 接入。VS Code 扩展通过集成终端启动 CLI。

---

## 3. 运行时模型

### 3.1 单线程 + LocalSet

主程序（`crates/kiana-coding-agent/src/main.rs`）创建 **current-thread** Tokio 运行时，
在 `LocalSet` 上调用 `kiana_coding_agent::main`。启动编排从 `kiana_tui::theme` 安装主题 JSON 校验器。

为什么必须单线程：扩展运行时基于 rquickjs，JS 值与宿主对象是 `!Send`；部分会话状态
也按单线程设计（与 TS 的事件循环一致）。因此：

- 用 `spawn_local` 而不是 `tokio::spawn` 启动 `!Send` 任务；
- `kiana-extensions`、`kiana-tui` 的部分公开 API 接受 `!Send` future；
- 需要真正并行的重活（HTTP、文件 IO、图片处理）交给 tokio 的多线程运行时或专用线程池，
  通过通道把结果送回单线程。

### 3.2 事件流

模型输出不是一次性返回，而是通过 `AssistantMessageEventStream`（`kiana-ai`）逐块推送。
代理层（`kiana-agent-core`）消费它并产生 `AgentEvent`；前端订阅 `AgentEvent` 渲染。
关键语义：

- `push` 同步入队，`end` 提交最终结果并唤醒所有等待者；
- `result()` 可重复读取；未 `end` 时永远 pending；
- 终态事件（如 `agent_end`）决定何时提交结果；
- 取消通过 `CancellationToken` 向下传递，流不会自动合成“取消”事件，调用方要区分
  “流结束”和“任务失败/取消”。

### 3.3 错误模型

- `AiError`、`McpError` 等公开错误用类型、类别或错误码表达分支。
- 跨进程和 JSON 错误遵循公开协议及测试中的字段契约。用户可见文案随产品需求演进。
- 库代码优先使用具体错误类型，内部错误可用 `thiserror`。
- 取消不是普通错误：多数层用专门的 `Abort` 分支或 `CancellationToken`，
  上层按错误名字/类型判断。

---

## 4. 核心数据模型

### 4.1 消息

- `AgentMessage`（`kiana-agent-core`）：代理内部消息，可包含 UI 专用/自定义消息；
- `Message`（`kiana-ai`）：只发给模型的三类：`user`、`assistant`、`toolResult`；
- 两者之间由 `convert_to_llm` 转换；转换前还可有 `transform_context` 做裁剪/注入。

消息内容由 **content block** 组成：文本、图片、思考块、工具调用、工具结果等。
工具调用与结果通过 `toolCallId` 关联；并行工具调用时，事件结束顺序与消息顺序可能不同，
事件与消息各自的顺序由当前代理循环及其测试约定。

### 4.2 工具

工具（`kiana-tools`）的协议大致是：

1. 模型返回 `toolCall`（名称 + JSON 参数）；
2. 代理做 prepare/validate（JSON Schema 校验、参数归一化）；
3. 执行工具，期间可多次推送进度更新；
4. 结果转为 `toolResult` 消息，进入下一轮。

内建扩展（`kiana-extensions::builtins`）用扩展 API 实现同一协议，因此 MCP、codemode、
tool-search 与普通工具在代理层看起来一致。

### 4.3 会话与持久化

`AgentSession`（`kiana-session`）是业务门面；[`SessionManager`](../../../crates/kiana-session-core/src/session_manager/mod.rs)
负责把消息与元数据写成 JSONL。写入必须遵守 JS 的键序与数字格式（见 §6.1）。
读取时按记录类型恢复，并通过会话格式版本和迁移链处理旧数据。

上下文过长时，`kiana-session-core::compaction` 生成摘要并替换旧消息；分支会话用分支摘要保留语义。
导出（`kiana-session-core::export`）把会话渲染为 HTML，包含 ANSI 转 HTML 与工具结果渲染。
Work 的状态变更由 `kiana-session::WorkEngine` 处理，基础文档事务由 `kiana-core::storage` 提供。

---

## 5. 可执行目标与主程序模式

| 二进制 | 说明 |
|---|---|
| `kiana` | 主程序；常规启动打开终端，`--mode` 接受 `text`、`json`、`rpc`、`acp` |
| `kiana-rpc` | RPC 模式的开发目标及安装入口，也可运行 `kiana rpc` |
| `kiana-host` | 本地 HTTP sidecar、WP21 v3 stdio 与 ACP 的开发目标及安装入口，也可运行 `kiana host` |
| `kiana-env` | 远端执行守护进程，使用 `kiana-json` 编解码帧协议 |
| `kiana-ai` | OAuth 认证配置 CLI |
| `kiana-evals` | 评测运行器，支持 Docker 和原生任务套件 |
| `kiana-context-trial` | 管家上下文与 Work 隔离的本地对照实验 |

根 workspace 还包含设置 JSON Schema 生成工具 `kiana-settings-schema` 和记忆并发测试辅助
进程 `memory_test_helper`。

主程序按输入和协议选择终端或无界面入口。

- **interactive**：默认在一个进程里运行原生终端。常规交互会话可以在 Agent（`agent_tui`）与 Work（`app/work_tui`）标签间切换。Agent 对话通过进程内 RPC 收发会话、工具与审批事件。需要验证会话兼容性时，可用 `KIANA_TERMINAL_CLIENT=external` 启用单独安装的 Codex 客户端。 [入口分派](../../../crates/kiana-coding-agent/src/app/modes/interactive.rs) · [终端 RPC](../../../crates/kiana-coding-agent/src/terminal_ui/rpc.rs) · [兼容客户端分包](../13-release-and-compatibility.md#开发分支的分包格式)
- **text**：`-p` 进入单次执行，`kiana-server` 将最终文本写入 stdout。
- **json**：`--mode json` 逐行输出 JSON 事件，由 `kiana-server` 处理。
- **rpc**：`--mode rpc` 使用 JSON-RPC 风格的行协议，由 `kiana-server` 处理。
- **acp**：`--mode acp` 或 `--acp` 启用 ACP stdio。CLI 和 `kiana host` 复用 `kiana-server` 的 ACP 实现。

---

## 6. 跨切面约定（最容易踩坑的地方）

### 6.1 JavaScript 语义

这些序列化和文本规则保证持久化、协议及用户扩展的行为稳定。

- **数字**：一律用 `kiana_json::format_js_number`（`1e+21`、`1e-7`、`-0`→`"0"`、
  `NaN`/`Infinity`→`null`）；
- **对象键序**：`serde_json` 开启 `preserve_order`（插入序），再用
  `kiana_json::sort_js_keys` 复刻 JS 的整数键优先规则；
- **字符串**：长度/切片/截断按 UTF-16 code unit，不能按 Rust 的 `char`；
- **相等**：深比较用 `kiana_json::deep_equal`，不要用 `Value` 的 `==`。

### 6.2 层与锁

- 跨 `await` 持锁必须显式允许并注释原因；优先 `tokio::sync::Mutex`，
  短纯内存临界区用 `std::sync::Mutex`；
- 单线程 crate 内的 `Rc/RefCell` 不是线程安全问题，但要注意重入与借用冲突；
- 事件流的等待者用 `oneshot`/`watch`，锁只保护队列与状态，不跨 `await` 持锁。

### 6.3 平台与 feature

- `kiana-tui` 的 native 后端按平台 feature 选择（`x11`/`darwin`/`win32`，由默认启用的 `native`
  聚合），无后端时返回 `Unavailable`；
- `kiana-codemode` 默认启用 `wasm`；`kiana-extensions` 默认启用 `runtime` + `locale-data`；
- 会话和 Work 的文档事务使用 `kiana-core` 的 JSONL 存储，提交默认同步磁盘。

### 6.4 明确不移植的边界

- 浏览器/Workers 专用能力不实现。

这些不是“待办”，而是有意的产品边界；修改前先看[架构参考](ARCHITECTURE.md) §8。

---

## 7. 关键设计决策（以及为什么）

1. **按运行时依赖划分 crate**。根工作区包含 30 个 crate，层级及边以 [架构 §2](ARCHITECTURE.md#2-crate-依赖图) 为准。
2. **新增 `kiana-json`**：把 JS 语义集中到一处，避免每个 crate 各写一份数字/键序逻辑。
3. **扩展运行时用 rquickjs + 手写 Promise 协议**：单线程、显式 Drop 关闭，避免
   `!Send` 与线程亲和问题（设计定稿见 `docs/wiki/reference/spec/design-extension-runtime.md`）。
4. **存储与执行分层**。`kiana-core::storage` 提供文档事务及工作流检查点，`kiana-session` 承担 Work 生命周期。
5. **Bedrock** 使用原生 SigV4 签名和 event-stream 解码，并通过模型适配层提供流事件。
6. **Photon 用原生 `photon-rs`**：与 TS 的 wasm 构建同源，JPEG 逐字节一致、PNG 允许末位差异。
7. **模型目录数据 vendored**：构建不依赖 Node；`KIANA_MODEL_DATA_DIR` 仍可覆盖。
8. **不内置上游域名**：所有自建服务由 `KIANA_API_BASE_URL` 配置，未配置时相关功能
   明确停用，而不是回退到外部站点。

---

## 8. 修改指南：改哪里

| 想做的事 | 先看 | 注意 |
|---|---|---|
| 改模型协议/新增 provider | `kiana-ai/src/api/`、`providers/catalog.rs` | 事件顺序、错误码、JSON 键序 |
| 改代理循环/工具执行 | `kiana-agent-core/src/agent_loop.rs` | 事件顺序、并行批次语义、取消 |
| 改会话落盘 | `kiana-session-core/src/session_manager/` | JSONL 键序、原子写入、兼容旧文件 |
| 改系统提示/技能 | `kiana-resources` | 资源发现顺序、模板变量 |
| 改 TUI | `kiana-coding-agent/src/{agent_tui,app/work_tui,terminal_ui}/`、`kiana-tui`、`kiana-selectors` | 单线程、终端能力、ANSI/OSC |
| 改扩展 API | `kiana-ext-api`（唯一权威） | 先改契约再改运行时与内建扩展 |
| 改配置/认证 | `kiana-config` | 存储格式、迁移、信任边界 |
| 改持久化 | `kiana-core/src/storage/`、`kiana-session/src/durable_store.rs` | 可恢复性、事务边界、落盘格式 |
| 改远端执行 | `kiana-env` + `kiana-tools::remote` | 帧协议版本、错误码、SSH 安全 |

---

## 9. 原生产品契约与移植历史

Kiana 的行为以原生产品规格、公开协议、持久化升级规则和当前测试为准。
旧移植规范与 `TS 源` 注释可以帮助追溯实现来源。研究数据格式变更时，先核对版本、迁移和回滚路径。 [ADR-015](../decisions/ADR-015-KIANA-NATIVE-PI-EXIT.md) · [ADR-016](../decisions/ADR-016-PORT-COMPLETE-OWN-PRODUCT.md)
