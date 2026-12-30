# 扩展、外部协议与 SDK

| 页面字段 | 内容 |
| --- | --- |
| 页面范围 | 扩展 API 与运行时、MCP、受限 Codemode、LSP、headless 协议和各语言 SDK |
| 负责维护者 | 扩展契约由 `kiana-ext-api` 维护者负责；扩展运行时、MCP、LSP 和 SDK 分别由 `kiana-extensions`、`kiana-mcp`、`kiana-lsp`、`kiana-sdk` 与 `sdks/` 维护者负责 |
| 最后核对 | 2026-12-27，核对 Python/TypeScript SDK 打包产物与发布配置 |
| 权威性 | 类型与行为以 crate 源码、`protocol/` schema、SDK 源码和 CI 契约为准；本页说明模块边界与调用路径 |

## 接口分层

Kiana 有几种不同的外部接口。它们解决不同问题，版本也分别管理。

| 接口 | 目的 | 所有者 | 传输与契约 |
| --- | --- | --- | --- |
| 扩展 API | 在 Agent 会话中注册工具、命令、provider、事件处理器及 UI 扩展 | `kiana-ext-api`、`kiana-extensions` | 进程内 JS API 与 Rust 类型 |
| MCP | 连接外部工具服务并管理其工具、资源、提示和认证 | `kiana-mcp` 与内建 MCP 扩展 | stdio、Streamable HTTP 与内存传输 |
| LSP | 调用用户配置的语言服务器，取得诊断、符号、编辑等语言能力 | `kiana-lsp`，由 `kiana-tools` 和 `kiana-session` 接入 | 子进程 stdio 上的 LSP/JSON-RPC |
| Headless SDK | 由应用程序启动和控制 Kiana 会话 | `kiana-protocol`、`kiana-server`、`kiana-sdk` | `stream-json` JSONL，使用进程标准输入输出 |
| IDE 本机协议 | 为 IDE/本机客户端提供受控的本地会话和 Work 接口 | `kiana-host`、`kiana-server`、`kiana-session` | 版本化本机 HTTP、stdio/ACP 与 `protocol/` 中定义的 schema |

`stream-json` headless 协议和 `protocol/manifest.json` 描述的本机 IDE Work 协议是两套契约。扩展事件也不是这两种线上协议之一。修改时先找到真正的生产者和消费者，再决定需要更新哪个版本、schema 和适配器。

扩展嵌套工具的更新队列满时，已接收的更新先于回调释放执行；超出队列容量的更新可丢弃。

## 扩展从声明到执行

扩展在 `agent_end` 或 `agent_before_settle` 回调中通过 `sendUserMessage` 指定插话或追问时，会话在决定是否继续前按发送顺序处理这些输入。若草稿使上下文只剩系统消息，追问留在队列中。取消本轮时停止投递尚未入队的输入（#845）。

扩展在 `before_agent_start` 中用 `sendMessage` 发送 `triggerTurn: false` 的说明时，除显式指定 `deliverAs: nextTurn` 的消息外，说明在首次请求前写入会话，随历史进入请求一次。写入失败时通过 `send_message` 报错并停止本轮请求。用户补充和触发新一轮的消息仍须等待交接（#1178、#1101）。

```text
扩展文件与内建扩展
    → kiana-resources 发现并加载
    → kiana-extensions 创建 JS 运行时并安装宿主 API
    → kiana-ext-api 提供唯一的公开类型契约
    → ExtensionRunner 派发事件、调用工具与宿主回调
    → kiana-session / Agent loop 消费结果
```

- `crates/kiana-ext-api/src/` 定义扩展作者可见的事件、工具类型、上下文、UI 回调和能力清单。这里是 Rust workspace 内扩展契约的单一类型定义位置；实现 crate 应依赖并重用这些类型。
- `crates/kiana-extensions/src/loader/` 负责扩展发现、模块解析、TypeScript 去类型、扩展加载状态和注册。`runner/` 将会话事件送到 handler，并将扩展响应转换为宿主结果。`wrapper.rs` 将扩展工具转换为 Agent loop 可调度的工具。
- `ExtensionHost` / `Generation` 在入口线程上创建和持有运行时代际。运行时带有内存、栈与 deadline 限制，JS 句柄只允许在创建它的线程使用。重载先完整建立并检查新一代，再替换旧代。
- 运行时 feature 由 `crates/kiana-extensions/Cargo.toml` 管理。当前默认的 `tui` feature 会启用 `runtime`、`locale-data` 和 `webassembly`。修改 feature 时同时检查精简构建和实际运行入口，不能仅凭某个 feature 名称推断发行二进制包含了哪些能力。
- 扩展能力清单用于限制宿主 API。对可能产生副作用的操作，仍要经过会话策略、权限和执行边界。扩展注册工具不等于获得绕过授权的权限。

### 维护时检查

1. 新增 API 时先在 `kiana-ext-api` 定义字段、序列化名称、错误和能力要求，再由运行时实现它。
2. 新事件要同步增加 producer、dispatch、handler 返回值处理和消费方，不要只加一个可序列化类型。
3. 修改 UI 扩展 API 时检查当前界面桥接实际支持的组件和回调。公开类型存在并不能证明所有 TUI 客户端都展示了该能力。
4. 修改扩展解析、JS 语义或运行时依赖时，核对受支持模块、超时/取消、重载失败和项目资源信任行为。

## MCP 与 Codemode

`kiana-mcp` 实现 MCP 消息类型、JSON-RPC 客户端、stdio 和 Streamable HTTP 传输、连接生命周期及 OAuth 相关流程。内建 MCP 扩展负责将连接的工具、资源与提示接入 Kiana 会话。子进程传输使用沙箱策略；工具的调用仍遵循 Kiana 的权限决策。MCP 服务器可能是外部进程或远程服务，因此连接失败、认证失败、服务器错误和工具拒绝需分别保留。

Codemode 是由模型提交短 JavaScript 程序以组合多个工具调用的执行入口。`kiana-codemode` 处理程序解析、工具声明、宿主/VM 消息和执行终态；`kiana-extensions` 的内建 Codemode 工具完成模型可见声明与会话工具的接线。默认 VM 基于嵌入式 QuickJS WASM，由 Wasmtime 托管。工具副作用仍发生在宿主，须继续使用宿主所授予的工具与权限。

具体 API 字段、MCP OAuth 兼容和 Codemode VM 语义较细，见 Wiki 的兼容规格目录及对应 crate 契约测试。修改时要同步更新协议夹具和公开 schema。

## LSP

`kiana-lsp` 管理按文件类型和项目标记匹配的外部语言服务器进程，维护文档版本、请求、诊断、进度和工作区编辑计划。`kiana-session` 为工作区管理可复用的 manager，`kiana-tools` 将操作呈现给 Agent。调用方负责工具权限及是否应用编辑计划，语言服务器返回建议不代表文件已经修改。

LSP 配置指定命令、参数、环境、文件匹配规则、项目根标记及启动、请求和关闭的超时。服务器未匹配、进程启动失败、请求取消或超时都应作为明确错误处理。工作区编辑需要校验路径和文档版本，防止把过时诊断中的位置直接用于当前文件。

旧版 `kiana-coding-agent::sdk_widgets` 及其组件再导出已移除；终端界面由原生 Agent 和 Work 维护。独立的 `kiana-tui` 共用控件仍保留。详见 [ADR-022](decisions/ADR-022-LEGACY-WIDGETS.md)。

## RPC 普通问答

旧版 RPC 的普通提问默认关闭。能够安全展示问题并接收回答的客户端可先发送 `{"type":"question.capability","enabled":true}`，等成功响应后接收 `extension_ui_request` 的 `ask_user` 消息，并用对应 `id` 发送 `extension_ui_response`；`value` 是按问题顺序排列的答案数组，元素为 `{"selectedIndices":[0],"other":null}`。阻塞问题不含 `pending`，可延后回答的问题含 `pending: true`；取消用 `cancelled: true`，服务端取消时发送 `extension_ui_closed`。客户端发送 `enabled: false`、断开或切换会话会使在途提问失效。开启表示同意问题正文和选项发送到该连接，应只在可信客户端使用。该能力不开放结构化权限卡、计划审批或 Work 审批，回答也不授予操作权限。未协商的旧客户端不收到这些提问。此接口属于旧版 RPC JSONL，不属于下述 `stream-json` 三语言 SDK。

## Headless 协议与 SDK

`kiana-protocol` 声明 headless JSONL 的初始化、输入、事件、权限请求和终局结果，并可生成带版本的 JSON Schema 与 TypeScript 声明。`kiana-server` 的 print/headless 服务与 `kiana-coding-agent` CLI 构成服务端。Rust SDK、Python SDK 与 TypeScript SDK 均启动本地 `kiana` 可执行文件，通过其标准输入输出交换 `stream-json` 消息。

| SDK | 当前包位置 | 运行要求与维护边界 |
| --- | --- | --- |
| Rust | `crates/kiana-sdk/` | 本地 workspace crate；客户端、会话、回调、结果类型和内存测试传输 |
| Python | `sdks/python/` | Python 3.10+，标准库实现；`pyproject.toml` 定义发行包元数据 |
| TypeScript | `sdks/typescript/` | Node.js 22+，零运行时依赖；`package-lock.json` 锁定包版本和开发依赖 |

从标签源码接入项目时，按[三语言 SDK 安装和示例](user/headless.md#三语言-sdk)操作。TypeScript 的 `npm pack` 会编译源码，CI 会在新项目里从生成的压缩包导入客户端。

Python 和 TypeScript 同一查询同时只允许一个事件读取者，第二个读取调用在消费事件前抛出 `KianaSdkError`；读取结束后可再次读取或取缓存结果。保留迭代器提前退出时应显式关闭它，释放读取资格。Rust 借用规则限制同一查询并发读取。超时和取消仍中断当前轮次。

三个 SDK 共用协议能力，但语言包装、取消方式和错误类型不完全相同。新增字段或事件时，先在 `kiana-protocol` 更新协议和 schema，再更新所有 SDK 的解码、语义错误与测试夹具。结果终态、退出码、权限拒绝、取消和超时必须保持可区分。

`protocol/manifest.json`、`protocol/*.schema.json` 和 `protocol/schema.d.ts` 是面向机器的协议产物，属于版本契约，不是 Wiki 中的手写副本。`protocol/fixtures/` 用于稳定样本。生成产物变化时应由协议源生成并复核差异。

## 公开接口的兼容规则

- JSON 字段名称、枚举标签、事件次序和缺省值可能被调用方依赖。除非协议明确允许，新增字段要兼容旧客户端，删除或重命名字段需要提高兼容版本或提供迁移窗口。
- 初始化应协商双方支持的协议范围。超出服务器支持范围时要返回结构化错误，不能静默降级为另一个协议。
- 更新 SDK 时保持可取消的会话关闭、权限回调以及语义错误行为一致。SDK 是本地进程客户端，不替代 Kiana 的权限模型。
- `protocol/manifest.json` 中的 `schema_version`、`transport_version` 与 release manifest 的 `compatibility` 条目由代码生成/发布流程共同约束，改动需检查二者一致性。
- 更新公开契约后应检查 Rust crate 的协议测试、Python/TypeScript SDK 测试，以及真实二进制 SDK 验收路径。覆盖范围见[验证矩阵](12-validation.md)。

## SDK 包发布

`release.yml` 的 `publish-pypi` 与 `publish-npm` 任务在 GitHub Release 发布成功之后并行执行，把 Python SDK 的 `kiana-sdk` 发到 PyPI、TypeScript SDK 的 `@kiana/sdk` 发到 npm。两个任务沿用 `packages` 的发布条件（`needs.prepare.outputs.publish == 'true'` 且 `needs.release.result == 'success'`）；`release/v*` 分支的候选运行不发布。

首次配置：在 GitHub 的 `release` 环境里设置 Secrets `PYPI_TOKEN`（PyPI 的 API token；项目名 `kiana-sdk`，第一次上传会创建项目）和 `NPM_TOKEN`（有发布权限的 npm automation 或 granular token）。npm 的 `@kiana` scope 必须已经存在并属于该 token 对应的账号或组织；如果 npm 个人用户名不是 `kiana`，要先创建组织 `kiana` 或调整包名。凭证只经环境变量传入，不写进仓库文件或日志；npm 的 `.npmrc` 只在 runner 的临时目录生成，内容展开自 `NODE_AUTH_TOKEN`，用完即删。

`PYPI_TOKEN` 或 `NPM_TOKEN` 为空时，`scripts/release_sdks.py plan` 打印“未配置 PYPI_TOKEN，跳过 PyPI 发布”或“未配置 NPM_TOKEN，跳过 npm 发布”并成功退出，后面的步骤按 `steps.plan.outputs.publish == 'true'` 跳过，对应的发布任务仍为成功，不影响 Release。

上传前 `scripts/release_sdks.py` 断言 `sdks/python/pyproject.toml` 的 `project.version`、`sdks/typescript/package.json` 的 `version`、`sdks/typescript/package-lock.json` 的 `version` 和 `packages[""].version` 都等于 `release.version(tag)` 得到的基础版本（`v0.1.0-rc.2` 也是 `0.1.0`）；不一致直接失败、不上传。它还会核对构建产物：Python 的 sdist/wheel 不得含 `tests/`、`__pycache__`、`.pyc`、`node_modules`、`.env`、`.npmrc` 或 `build/`、`dist/`，wheel 必须带 `kiana_sdk/py.typed`；npm 包只允许 `dist/**`、`README.md`、`LICENSE`、`package.json`。

本地核对：在临时副本里跑 `python3 -m build`（Python SDK）和 `cd sdks/typescript && npm ci && npm pack --dry-run`（TypeScript SDK），确认产物不含测试、临时文件、`node_modules` 或 `.npmrc`。

## 主要源文件

| 所有权 | 入口 |
| --- | --- |
| 扩展公开契约 | `crates/kiana-ext-api/src/lib.rs`、`types.rs`、`events.rs`、`tool_types.rs` |
| 扩展运行时 | `crates/kiana-extensions/src/lib.rs`、`host_runtime.rs`、`loader/`、`runner/` |
| MCP | `crates/kiana-mcp/src/lib.rs`、`client/`、`oauth/`；`crates/kiana-extensions/src/builtins/mcp/` |
| Codemode | `crates/kiana-codemode/src/lib.rs`、`runtime/`；`crates/kiana-extensions/src/builtins/codemode/` |
| LSP | `crates/kiana-lsp/src/lib.rs`、`config.rs`、`manager.rs`；接线位于 `crates/kiana-tools/src/lsp.rs` |
| Headless 协议 | `crates/kiana-protocol/src/`、`crates/kiana-server/src/headless_stream.rs`、`protocol/` |
| SDK | `crates/kiana-sdk/src/`、`sdks/python/`、`sdks/typescript/` |
| 本机 Host/IDE 协议 | `crates/kiana-host/src/`、`crates/kiana-server/src/daemon/`、`protocol/ide-local-v1.schema.json` |
