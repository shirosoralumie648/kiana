# 旧桌面 GUI 计划审计：WP22 / WP23 / feature-gap 24

- 审计日期：2026-11-27
- 审计对象：`/tmp/kplan/plan/WP22-desktop-mvp.md`（1015 行）、`/tmp/kplan/plan/WP23-desktop-v1.md`（368 行）、`/tmp/kplan/feature-gap/24-desktop-gui.md`（588 行）
- 对照基线：`/tmp/kplan/work-design/00-OVERVIEW.md` 及 `modules/02`、`03`、`04`、`05`、`07`、`11`、`12`、`13`、`15`、`16`、`17`、`19`、`24`、`27`、`28`
- 证据规则：本审计只引用实际打开并读过的文件。`reference_project` 下的引用均标到 `path:line`；没有实际打开的文件不列，不编造标题、行号、数字或论文来源。

## 结论先行

三份旧计划不是“工程质量差”，而是**产品模型过期，交互质量被当成附属品**。

它们的强项集中在宿主协议、sidecar 生命周期、打包、文件系统 jail、checkpoint 安全、settings 分层、updater 签名和 CI 门禁；这些工程细节比多数同类方案扎实，值得保留。

但在 Work 交互层，旧计划的共同毛病是：

1. 把 Work 当作 `WorkGraph` 的可视化对象，而不是 Work 账本、PM 决策、回执、事实版本和验收事实的组合；
2. 把“完成”当作 agent 自述的结果，UI 仍提供 `accept` / `reject` / `verify` 按钮，没有验收门、三态、Unknown、适用版本和证据定位；
3. 把审批当作一次性 `permission_card`，没有 Approval Center 的请求、队列、单次 token、绑定摘要、策略指纹、他端已决和自动复核；
4. 只有“会话侧栏 + 对话 + 右坞”，没有多 Work 组合、焦点、收件箱、ReturnView、交接包、注意力预算和通知确认；
5. 交互设计大多只有一句 AC 或直接推迟到 v2：空态、错误态、断线态、窄窗口、键位冲突、屏幕阅读器、色盲、国际化、长 transcript、大 diff、多端一致、离线重连、故障测试都没有系统设计。

所以用户说“做得很一般”，在 Work 交互上是准确的；但不应把宿主协议、sidecar、文件安全、打包与更新这些工程资产一起推倒。

本审计采用新设计的四权分离作为判定标准：

1. 会话不等于 Work；
2. 决策不等于执行；
3. 事实不等于对话或检索结果；
4. 提交不等于验收。

旧计划在四条上都没有明确立场，默认“会话里显示的”就是“用户需要知道的”，“agent 说完成”就是“完成”。

---

## 1. 旧计划的结构与每个 WP / AC 的一句话概述

### 1.1 WP22：桌面端 Tauri 2 MVP

结构：

1. 目标与范围（交付物、明确不做、固定落点、宿主协议 v0、环境前提、硬约束落法）；
2. 现状证据（桌面零基础、可复用宿主协议、缺口、审批链路、会话事件、Work 账本、设置、构建、参考项目可用性）；
3. 可抄来源表；
4. 验收条件：公共约定 + A 至 H 共 34 条 AC；
5. 任务切片 S1 至 S10；
6. 依赖与开放问题。

一句话定位：**用 Tauri 2 把现有会话式 coding agent 包成可安装桌面应用，并加一个只读 WorkGraph 视图。**

| 编号 | 一句话概述 |
|---|---|
| WP22-AC01 | `permission_card` 请求的 wire 字节逐字节稳定，字段齐全。 |
| WP22-AC02 | 审批卡的取值解析矩阵覆盖 8 种情况并全部 fail-closed。 |
| WP22-AC03 | 开关关闭时保留旧 select 流程，金样零差异。 |
| WP22-AC04 | 审批超时与取消由宿主兜底，pending 不泄漏。 |
| WP22-AC05 | 默认审批卡 helper 的 6 条 fail-closed 断言且不泄漏 secret。 |
| WP22-AC06 | 命令表从 33 条增至 36 条，`ALL` 保持字典序，旧 33 条不变。 |
| WP22-AC07 | 畸形、重复、非字符串 id 的响应被静默消费，不广播、不崩溃。 |
| WP22-AC08 | 权限模式 roundtrip、读回一致、不写盘。 |
| WP22-AC09 | 非法值、关闭、bypass、读回失败分别返回稳定错误前缀。 |
| WP22-AC10 | 通过 `get_state` 做就绪握手，16KiB stderr 诊断，缺失可执行文件报 `E_HOST_NOT_FOUND`。 |
| WP22-AC11 | 崩溃后按 250/500/1000ms 重启最多 3 次，正常停止不重启。 |
| WP22-AC12 | 停止幂等、无孤儿进程、日志 8MiB×3 轮转并清洗 secret。 |
| WP22-AC13 | 会话扫描遵循 `list_all_in` 语义，排序、跳过计数、路径转义正确。 |
| WP22-AC14 | 恢复会话幂等，能处理外部追加与无 header 的非法会话。 |
| WP22-AC15 | 流式事件状态机输出与 golden expected-state 一致。 |
| WP22-AC16 | 中止保留部分文本；SIGKILL 后重启可恢复同一会话。 |
| WP22-AC17 | steer、follow_up、clear_queue 的队列语义正确。 |
| WP22-AC18 | 模型切换 roundtrip，未知 id 报错。 |
| WP22-AC19 | 思考级别对非法值钳制为 off。 |
| WP22-AC20 | 五种工具卡 + 未知工具兜底，且不注入内容。 |
| WP22-AC21 | 审批卡三按钮、Escape 等同 reject、dangerous 默认聚焦 reject、首个决定生效、TTL 600000ms。 |
| WP22-AC22 | 连接 banner 覆盖 starting/ready/restarting/failed 并可打开日志。 |
| WP22-AC23 | `work.graph` 规范字节、空集和未启用错误 `E_WORK_DISABLED`。 |
| WP22-AC24 | 以 `parentSessionId` 投影工作区，保留 `skippedSessions`，不跟随符号链接。 |
| WP22-AC25 | UI 与 IPC 不暴露任何 Work 写入口，只读扫描通过。 |
| WP22-AC26 | `desktop.json` v1 的 v0 迁移、回滚、未知字段、版本拒绝与原子写。 |
| WP22-AC27 | `--smoke` 在 `tauri::Builder` 之前执行，可无 UI 冒烟。 |
| WP22-AC28 | 8 条 IPC 命令均为 String→String，不记录 secret，`host_respond_ui` 有校验。 |
| WP22-AC29 | CI 不把 tauri 拉进根 workspace，根 metadata 金样不变。 |
| WP22-AC30 | 三平台产物包含 sidecar，缺失 sidecar 时构建失败。 |
| WP22-AC31 | 门禁、文档、许可证与 NOTICE 全绿。 |
| WP22-AC32 | 万条消息虚拟滚动：DOM 行 ≤34、总 DOM <3000、10k/1k 挂载耗时比 <3、单帧最长任务 <50ms。 |
| WP22-AC33 | 停止在 2 秒内落定，否则显式返回 `E_CANCEL_TIMEOUT` 并锁住输入区。 |
| WP22-AC34 | 用户消息“应答即落盘”，重启后恰好一份。 |

切片 S1 至 S10 分别覆盖：命令表与畸形响应、权限模式命令、审批卡、sidecar 与 HostLink、Tauri 壳与 IPC、会话与流式前端、停止与恢复及队列、工具卡与审批 UI、Work 只读视图、打包与文档；估时合计约 18 人日。

开放问题 9 项：前端依赖需 npm registry（离线会阻塞后续切片）、macOS/Windows 构建机归属、`permission_card` 归属、权限模式是否跨启动持久化、`work.graph` 命名与归属、Work 视图刷新时机、`args` 中 secret 与截图脱敏、会话侧栏的未读/运行中状态、headless 冒烟的门禁位置。

### 1.2 WP23：桌面端 v1

结构：

1. 目标与范围（能力、明确不做）；
2. 现状证据；
3. 可抄来源；
4. 验收条件：协议 v2、Work 写操作、checkpoint diff/回滚、文件树与编辑器、PTY、设置页、自动更新、端到端，共 33 条 AC；
5. Definition of Done；
6. 任务切片 S1 至 S31（S1–S30 每片 2 天，S31 文档/复核 1 天）；
7. 依赖与 15 条开放问题。

一句话定位：**在 WP22 的会话外壳上补齐 Work 写操作、checkpoint、编辑器、终端、设置、更新，并把协议升级到带 seq/replay 的 v2。**

| 编号 | 一句话概述 |
|---|---|
| WP23-AC01 | v1/v2 版本协商，v3 返回 `unsupported_version` 并关闭连接，旧客户端仍按 v1 工作。 |
| WP23-AC02 | seq 严格 +1、15 秒心跳、队列 4096/滞后 1024 时发 `resyncRequired`，不静默丢事件。 |
| WP23-AC03 | `hello {lastSeq}` 后 `events.replay` 不重不漏；窗口外或缺口则返回 `session.snapshot` + resync。 |
| WP23-AC04 | sidecar 与 daemon 两路事件 JSON 值完全一致，经 `kiana-json` 固定字节，删除 `app.rs:2767` 的裸 `serde_json`。 |
| WP23-AC05 | 稳定错误码、8MiB 分帧、headless 审批默认拒绝、`ui_timeout`，旧 33 命令行为不变。 |
| WP23-AC06 | `work.list/get/runs/graph` 空集不报错，返回 `WorkHeader`，旧 `WorkRecord` 可加载。 |
| WP23-AC07 | `work.create` 以 `clientRequestId` 幂等，重启后重放同 id 仍返回原 Work。 |
| WP23-AC08 | `work.use` 设 active 并写自定义条目，`work.clear` 只清 active，legacy 关闭后拒绝创建。 |
| WP23-AC09 | `work.submit/verify/accept/reject` 映射旧 API，force accept 必须给 reason，非法迁移报错，成功写审计。 |
| WP23-AC10 | `work.close/archive/fork` 与非法迁移处理，fork 生成新 Work 并写验证条目。 |
| WP23-AC11 | `work.event` 实时、重连按 lastSeq 补齐；host 被杀后该 Work 呈 `needs_manual_reconciliation` 并显示对账横幅。 |
| WP23-AC12 | `checkpoint.list` 倒序、空列表、损坏元数据不 panic、旧 version 1 可读。 |
| WP23-AC13 | `checkpoint.diff` 返回名称状态，路径越界、符号链接逃逸、2000 文件/8MiB 限额。 |
| WP23-AC14 | 文本 diff 内容 golden，二进制/CRLF/超 2MiB/无换行标记处理正确。 |
| WP23-AC15 | `checkpoint.restore` 只恢复指定路径，用户手改文件被跳过，未确认只返回预览。 |
| WP23-AC16 | 恢复失败用 `RestoreTransaction` 回滚，嵌套仓库报错，旧 checkpoint 元数据可迁移。 |
| WP23-AC17 | `fs.list/fs.read` 工作区 jail，忽略 `.git/node_modules/target`，大文件 base64。 |
| WP23-AC18 | `fs.write` 以 `expectedSha256` 检测冲突，temp+rename 原子写，保留权限位，写审计，失败无残留。 |
| WP23-AC19 | CodeMirror 默认只读、脏标记、保存带哈希、外部冲突可重载或覆盖、超 2MiB 只读。 |
| WP23-AC20 | 万文件树首屏截断、渲染节点不超过 200、每 workdir 一个 watcher、单文件失效。 |
| WP23-AC21 | `kiana-pty` 移植并通过 echo/resize/terminate/Windows 条件编译测试。 |
| WP23-AC22 | terminal 创建/输入 base64/输出带 seq/1MB 背压不丢字节/未知 id/启动超时/kill 幂等。 |
| WP23-AC23 | 终端 cwd jail、ReadOnly 权限、2 秒内清理无孤儿、id 释放与复用。 |
| WP23-AC24 | MCP CRUD 仅 Global/Project 可写，Extension 只读，列表只回 envKeys。 |
| WP23-AC25 | 项目未信任时 `trust_required`，外部改动 `config_changed`，删除运行中服务器先停止，旧配置兼容。 |
| WP23-AC26 | 记忆列表、搜索、删除并重建 `MEMORY.md` 索引，项目 scope 受信任门限制。 |
| WP23-AC27 | 扩展启停仅 Global/Project，启用是并集，外部编辑产生 `external_change` 诊断且不覆盖。 |
| WP23-AC28 | `settings.get` 返回 value/origin/locked，覆盖 9 个 `ConfigLayerSource`，不提供 Local 写入。 |
| WP23-AC29 | 更新策略按 channel/version/URL allowlist 校验，非法 manifest/宿主版本返回稳定错误。 |
| WP23-AC30 | 签名错误、公钥不匹配、内容篡改均拒绝安装，缺签名报 `signature_missing`。 |
| WP23-AC31 | 安装失败回滚，当前版本仍可启动，无半成品，可重试。 |
| WP23-AC32 | 发布流水线产出三平台产物与 `latest.json`，无 secret 时明确失败而不是产出未签名包。 |
| WP23-AC33 | 桌面 v1 全链路 E2E：新建 Work、运行、submit、verify、accept、终端、编辑、diff、回滚、MCP、更新检查。 |

DoD 要求 AC01 至 AC33 全部通过并在 PR 附执行命令与结果；切片 S1 至 S31（S1–S30 每片 2 天，S31 1 天）。开放问题 15 条，集中在 pnpm 假设、协议 owner、更新通道、签名证书、编辑器默认只读、终端审计、WebKitGTK 回退、`kiana-pty` 是否进 workspace 等。

### 1.3 feature-gap/24：桌面端 GUI 方案

结构：

1. 参照产品对比（DeepSeek Harness Desktop、Claude Code Desktop、Codex、OpenCode、Goose、Zed/ACP、Kiana 现状）；
2. DeepSeek Harness 详写（版本、进程通信、界面、可借鉴/不照搬、结论）；
3. Kiana 现有接口盘点、17 条缺口、可复用接口；
4. 技术选型（推荐 Tauri 2.12.7，附 Electron/egui/iced/Slint/gpui 对比）；
5. 架构（同进程/ sidecar / daemon 三选项、协议方法表、v2 envelope、审批 roundtrip、取消、配置读写、重连、背压、ASCII 图、关键时序）；
6. 界面与功能清单（布局、37 项功能与人日、Work/Agent 卖点）；
7. 设置页结构、写入冲突、密钥、沙箱、JSONC；
8. MVP / v1 / v2 范围与验收；
9. 风险与 10 件必须确认的事。

一句话定位：**一份比 WP22/WP23 更完整的产品与架构调研，已经点到“Work 是一等对象”和“证据/验证三态”，但落地方案仍建立在旧 WorkGraph、accept/reject、子 agent 树和一次性审批卡上。**

17 条缺口（每条一句话）：

| # | 缺口一句话 |
|---|---|
| 1 | `RpcClient` 不能发 `extension_ui_response`，GUI 无法回答审批或对话框。 |
| 2 | `RpcUiContext` 未覆盖 `permission_card`，桌面审批退化成下拉框。 |
| 3 | UI 只有 9 个标准方法，自定义组件、主题选择不可用。 |
| 4 | `dialog` 没有默认超时，客户端不答会挂住审批链。 |
| 5 | 没有 `sessions.list`，侧栏列不出历史会话。 |
| 6 | Work 只有 6 个字符串分发命令，没有 typed create/list/get/runs/graph。 |
| 7 | Work 事件不在 wire 上，状态只能轮询。 |
| 8 | 后台任务没有命令或事件，面板做不出来。 |
| 9 | 没有配置、认证、MCP、记忆、快捷键命令，直接改文件会与 SettingsManager 竞争。 |
| 10 | checkpoint 没有 diff/restore RPC。 |
| 11 | daemon 只读且事件 schema 分叉，`app.rs:2767` 绕过 `kiana-json` 投影。 |
| 12 | RPC 没有 seq/replay/snapshot，断线会丢事件。 |
| 13 | `RpcSessionState` 字段太薄，计划、Work、后台、审批摘要都要额外请求。 |
| 14 | `custom()` 返回 `Box<dyn Any>`，扩展自定义 UI 无法跨进程序列化。 |
| 15 | 没有 GUI crate 与打包流水线。 |
| 16 | 多客户端写同一会话的语义未定义，GUI 与 TUI 同写会损坏会话。 |
| 17 | RPC 主题/header/footer 是 no-op，TUI 与 GUI 主题无法共用。 |

分阶段验收（旧计划自己的“AC”，保留阶段内编号）：

| 编号 | 一句话概述 |
|---|---|
| MVP-1 | 启动→选工作区→列会话→恢复→发 prompt，能看到流式文本/thinking/工具卡，10k 消息滚动不卡死。 |
| MVP-2 | 审批卡显示 tool/target/cwd/reason/alwaysScopes/dangerous，三选一生效并进入 transcript，TTL/断连失败关闭，迟到决定不改状态。 |
| MVP-3 | 停止后 2 秒内收到 `agent_settled` 或明确的 `cancel_timeout`，无孤儿工具，UI 解锁。 |
| MVP-4 | 杀掉 host 后 UI 存活，能重启并恢复会话，不重复消息、不丢最后一条用户消息。 |
| MVP-5 | Work 列表/详情与 `work.get` 一致，生命周期徽章正确，只读且不提供写按钮。 |
| MVP-6 | 改默认模型/密钥/权限模式后，重启 TUI 看到同一配置，密钥不出现在日志/transcript。 |
| MVP-7 | 新增命令有 golden fixture，`serialize_event_line` 字节稳定，`RpcCommandType::ALL` 测试通过。 |
| MVP-8 | Ubuntu 22.04/24.04 能装 deb 并启动，macOS/Windows 开发构建可运行，已知问题列在 README。 |
| v1-1 | Work 全生命周期在 GUI 可操作，每步有审计，GUI 状态与 `work.get` 一致，force accept 无 reason 被拒。 |
| v1-2 | diff 显示每个 turn 的变更与跳过原因；单文件/全部恢复后 `git status` 符合预期，用户 `.git` 未被改写，失败可回滚。 |
| v1-3 | 杀 host/断网后从 `lastSeq` 重放无丢失/重复，gap 时 snapshot + 对账，未决审批重发。 |
| v1-4 | 设置每个键显示 origin，managed 锁定只读，手改文件后提示重载，TUI/GUI 共享键一致。 |
| v1-5 | 扩展的 9 个标准 UI 方法 + `permission_card` 可用，自定义组件降级为声明式/不支持提示，不执行任意 JS。 |
| v1-6 | 终端能跑测试、交互式命令，输出进入会话审计，权限/沙箱与主 agent 一致。 |
| v1-7 | 签名更新：签名错误被拒，可回滚，更新失败不损坏安装。 |
| v1-8 | 性能基线：10k 消息滚动流畅，renderer 内存目标 <300MB（以实测为准），host 崩溃不丢已落盘 Work。 |
| v2-1 | 远程连接经过认证/加密，断线可重放，多客户端不互相覆盖，单写者冲突有明确错误。 |
| v2-2 | 插件面板只能渲染声明式组件，越权访问被拒，插件权限清单可见。 |
| v2-3 | 共享审阅有访问控制与审计，撤销分享生效。 |
| v2-4 | 安全评审覆盖威胁模型、密钥处理、本地端口、依赖供应链、签名链路，无高危未决项。 |

### 1.4 三份文档的关系

WP22 是“能跑起来的会话桌面 MVP”，WP23 是“补齐写操作与工作台”，feature-gap 24 是“为什么做、选什么技术、缺口在哪里”的总方案。三者的工程细节互相补充，但 Work 产品模型是同一套旧模型，因此本文第 2 节的替换表对三份文档同时适用。

---

## 2. 基于旧 Work 模型的地方与替换表

先说明一个设计文档内部的冲突：`00-OVERVIEW.md` 的 P0-4 已裁定 Work 生命周期改为 Active / Paused / Closed / Abandoned，Accepted 是“某一次提交的验收事实”，不是 Work 的终态；同一 Work 可以有新的 `submission_seq`，旧 `VerificationRecord` 转为历史；只有目标定义变更或所有权拆分才 fork。但 `modules/02` D5 仍把 Accepted/Rejected 写成 Work 级终态，`modules/16` D5 的 “Passed→Accepted / Failed→Rejected” 也需要按这一裁定理解为“提交的验收结论”。**本审计以 00-OVERVIEW P0-4 为准，02 D5 与相关措辞需要后续修订。**

下表逐条列出旧计划中的旧模型锚点。

| # | 旧计划中的锚点 | 旧假设与问题 | 新对象 / 决策 | 桌面端应改成 |
|---|---|---|---|---|
| 1 | WP22-AC23/AC24（`work.graph`、`parentSessionId`、`skippedSessions`）；WP23-AC06/AC11；feature-gap 24 的 Work 图和子 agent 树 | Work 是 `WorkGraphSet` 的图节点，图是权威；运行树按会话投影 | Work 账本与 `WorkHeader` 是唯一权威（02）；顶层 Run 唯一、Worker 是子 Run（02/07）；Plan 是不可变版本化 DAG（06）；组合关系、资源声明、冲突状态在 28；可见性按 principal/tenant/visibility 过滤（24 D1/D5） | Work 列表从账本读；图只做派生可视化并带 watermark；禁止用 `parentSessionId` 决定归属；`skippedSessions` 只作为损坏记录诊断，不是正常业务数据 |
| 2 | WP22-AC23/AC24；WP23-AC06；feature-gap 24 “子 agent 视图”第 20 项 | 子 agent 是一棵树，UI 显示树、状态、消息、耗时即可 | Sub-PM 是一层子 Work（depth=1，role=SubPm），有类型化 DelegationEnvelope、预算切片、权限收窄、计划级回执（07 D1/D6/D10/D11）；PM 只有 `SpawnSubPm` 等 10 个动作（05 D2/D3） | 主视图显示 TeamDecision、派发理由、每个子 Work 的目标/预算/回执/验收，而不是原始 agent 树；worker 完整 transcript 不作为默认信息架构 |
| 3 | WP23-AC09 `work.verify`、`work.accept`、`work.reject`；feature-gap 24 第 21 项 Work 操作；WorkVerdict accepted/rejected/unverified | 用户或 UI 直接 verify/accept/reject；agent 自述等于验证 | 回执与验证分离：runtime 产生 EvidenceRecord，模型只写回执并引用 evidence_id，模型自写摘要无效（15 D1/D2）；验收门是 Accepted/Rejected 的唯一写者（16 D5/D7）；PM 只能 `SubmitForAcceptance`（05 D2）；Unverified 不等同通过 | 不提供无证据的 Accept 按钮；显示 Submitted/Unverified 与逐条 criterion 三态；用户只能走显式 override（16 D11）或关闭 Work（Closed，不是伪 Accepted）；accept/reject 的事实带 `AcceptanceKey` |
| 4 | WP22/WP23 的 `accept` / `reject` 按钮；feature-gap 24 “审批轨迹 AllowOnce/AllowAlways/Reject” | 审批、验收、决定是同一层按钮 | Approval Center 只消费 PermissionEngine 的 Ask，产出 ApprovalRequest 和单次 ApprovalToken（19 D1）；审批通过不等于验收通过（19 D13）；验收是 AcceptanceReview 注意力项（04 D13） | 审批与验收分开两个入口、两套状态、两套审计；审批卡不能出现“接受成果”；验收页不能出现“允许执行” |
| 5 | WP22-AC01/02/05/21；WP23-AC09；feature-gap 24 第 2、5 项 | `permission_card` 请求 + 三按钮 + 600000ms TTL 就是审批 | ApprovalRequest 绑定 approvalId/workUid/runId/toolCallId/principal/tool fingerprint/args digest/resource scope/policyHash/policySeq（19 D5）；队列状态 Pending→ApprovedPendingExecution→Executing→Executed/Failed/OutcomeUnknown，或 Denied/Expired/Invalidated（19 D6）；TTL 默认 10 分钟且持久化（19 D7） | 审批中心页 + 内联卡；显示完整可执行 payload、diff/路径/网络目标/可逆性/规则/摘要前缀；他端已决、过期、失效、冲突各有状态；记住规则必须预览精确规则 |
| 6 | WP22-AC21 的 Escape=reject、dangerous 默认 reject；WP23 审批无键盘设计 | 一个 Escape 决定，无键盘层、无焦点保护、无持久授权语义 | 首个决定生效、decisionSeq 单调、冲突不覆盖（19 D6）；持久授权只允许精确命令/argv/前缀，不能 `prog *`（19 D3/D4）；自动复核三态且不能越过 Deny/HumanOnly/不可逆（19 D8） | 默认焦点按“最安全可执行项”，不是永远 reject；Escape 只在审批获得焦点时生效；持久授权不能用习惯性 Escape 产生；自动复核结果显示为“系统建议，不是人工决定” |
| 7 | WP22-AC23/AC24；WP23-AC11 的 `needs_manual_reconciliation` 横幅 | 一个生命周期字段加一个横幅就足够表达恢复 | `WorkHeader` 带 run_seq、expected_revision、expected_epoch、writer_id、lease（02 D4/D6）；恢复总序见 00-OVERVIEW 模块 20，冻结与对账由 02/16 承担；迟到结果只能归档为历史，不能覆盖当前（02 D4，03 D4） | 状态区拆成“生命周期 / 当前提交验收 / 当前 Run / 预算 / 注意力”五栏；`NeedsManualReconciliation` 显示冻结原因、可执行恢复动作和“不会自动重放副作用” |
| 8 | WP23-AC06 的 `WorkHeader`（id/objective/lifecycle/updatedAt/runCount）；feature-gap 24 的 WorkLifecycle 列表 | Work 只有会话视角，无 principal/tenant/visibility/owner epoch | `work_records` v2 增加 tenant_id、owner_principal_id、created_by_principal_id、visibility、owner_epoch、identity_event_seq（24 D1）；Work 属于一个 tenant；跨 principal 需要 transfer 或显式 import/claim（24 D1/D2） | 列表由服务端按 principal × tenant × visibility 过滤；未授权一律 NotFound，不显示“存在但无权限”；详情显示 owner/tenant/visibility 与 transfer 历史 |
| 9 | WP23-AC07 `work.create` 只用 `clientRequestId` 幂等 | 创建 Work 等于建一条会话记录 | `work_uid` 幂等、GoalContract 冻结目标与验收标准（01/02）；创建时可以没有 Run（零 Run Work 合法，30 天无 Run 只提示不删除，02 D5）；验收标准、预算、Verifier 预算在创建时确定 | 新建 Work 表单必须包含目标、硬约束、可机械判定的验收标准、预算上限、默认单 Worker；不接受“只写一句 objective”；创建结果显示 goal contract 版本与 acceptance criteria hash |
| 10 | WP23-AC09/AC10 `work.close/archive/fork/recover`；feature-gap 24 第 21 项 | close/fork 是普通按钮；fork 用来继续被拒绝或已接受的 Work | 生命周期 Active/Paused/Closed/Abandoned（overview P0-4）；继续同一 Work 用新的 `submission_seq`，不 fork；只有目标定义变更或所有权拆分才 fork（overview P0-4）；close 不是 fake accept（16 D5）；transfer 有固定顺序与审计（24 D4） | 关闭对话框明确写“Closed 不是 Accepted”；fork 入口要求选择“目标变更/所有权拆分”并说明原因；归档保留证据与验收历史，不删除 |
| 11 | WP23-AC03 的 `session.snapshot` 字段（sessions、activeWorkId、workHeaders、latestCheckpoint、terminals、settingsFingerprint） | 快照是会话中心，Work 只是字段 | 焦点是 `FocusMarkerV2`，有多端 lease、origin、seq（03 D8）；前台视图是 `ForegroundSnapshot` + `ForegroundDelta`；收件箱是 `InboxItem` 投影（03 D5/D8，04 D7）；通知有 ack watermark（27 D3）；预算有独立快照（11） | 快照按 principal/tenant 返回：焦点、lease、候选 Work、收件箱计数、Work 视图、验收 epoch、预算、通知 ack watermark；客户端 gap 时整体 refetch，而不是“补半截” |
| 12 | WP22-AC13/AC14 会话列表与恢复；WP22-AC15 会话流式状态机 | 会话是产品主对象，Work 是附属 | 会话只是与同一助手的对话；Work 是跨会话的持久对象；焦点是唯一“当前对话对象”（03 D1/D4/D6）；用户只能通过命令/UI 候选点击写焦点（03 D6），模型只能建议 | 侧栏以 Work 优先，会话为次；顶部固定焦点 chip；没有焦点时显示 RepairRequired 选择卡，不自动选最近 Work（03 D9）；迟到回执进收件箱，不切焦点 |
| 13 | WP22-AC21 与 feature-gap 24 的“审批轨迹”只进会话时间线 | 审批历史是 transcript 的一部分 | 审批事实 append-only，pending 是 fold（19 D7）；决定者、设备、策略摘要、token 绑定、执行结果都进入审计（19 D5/D6/D11）；通知是 outbox（27） | 审计页可按 Work/Run/approvalId 过滤；审批轨迹显示“谁、在哪台设备、依据哪条规则、批准了哪个摘要”；与 transcript 分开但可跳转 |
| 14 | WP23-AC26 记忆页（列表/搜索/删除/重建索引） | 记忆是用户直接编辑的文件 | 记忆只产出候选，必须显式批准才写入（17 D2/D4/D5）；有来源、作用域、置信度、冲突让位事实账本（17 D6）；有投毒防御、跨 Work 污染红线、注入预算（17 D9/D10/D11） | 记忆中心改为“候选收件箱”：候选、来源、建议作用域、冲突、批准/拒绝/稍后；已有记忆可查看/纠正/删除并审计；不做“模型自动写入”开关 |
| 15 | WP22 状态栏 token/费用；feature-gap 24 第 36 项“成本/用量分析” | 预算只是事后统计 | 整数 micro-USD 硬门（11 D1）；预算树共享池 + 祖先硬上限（11 D2）；reserve→inflight→settle 单写者幂等（11 D3）；派发前最坏包络、p50/p90 预测（11 D5）；验收预算封存（11 D8）、烧预算熔断（11 D9） | 预算面板显示 Work/子 Work/祖先三层，已用/已预留/在途/可用，硬停点，预计剩余；预算耗尽显示 StopWithGaps 或 Escalate 的选择，不静默继续 |
| 16 | feature-gap 24 第 27 项通知/托盘；WP22-AC22 连接 banner | 通知就是 toast，失败就失败 | NotificationRecord 是唯一投递权威；Accepted/Sent/Delivered/Seen 四态；Seen 只能由 Kiana 内的明确用户动作产生（27 D1/D3）；同事务 outbox（27 D2）；通知失败不阻塞 Work（27 D1） | 通知中心显示投递等级与限定措辞（“已发出（终端不保证显示）”“已交给邮件服务”“已读/已处理”）；审批与验收通知可深链；静默时段、免打扰、按 Work 静音；ack watermark 多端同步 |
| 17 | feature-gap 24 第 18 项计划/todo 面板（`SessionPlanState`） | 计划是 todo 列表 | 计划是不可变版本化 DAG，PlanDelta 以 `graph_rev` CAS（06）；计划审批绑定 `plan_revision` + `steps_digest`，任何改动使旧批准失效（04 D13）；计划审批卡显示已澄清/未知/默认假设/验收标准/预算 | 计划面板显示版本、步骤 DAG、每步依赖与验收；改动计划生成新 revision 并要求重新审批；todo 不再是独立状态源 |
| 18 | feature-gap 24 第 19 项后台任务面板；第 20 项子 agent 视图 | 后台任务和子 agent 是两套面板，靠事件桥 | 后台工作是 Run/Worker 的生命周期；Sub-PM 是子 Work；迟到结果进收件箱（03 D4）；中断/接管有固定包络（04 D6/D11） | 统一为“团队与执行”页：PM 动作、子 Work、Run、等待原因、预算、最后回执；面板不重复造状态 |
| 19 | WP23-AC33 全链路 E2E：create→run→submit→verify→accept（force） | E2E 以 accept 为成功终点 | 新 E2E 应以“用户目标→PM 决策→派发→回执→验收三态”为主链；验收门可能给出 Passed/Failed/Unverified；Unverified 不能被 UI 伪装成完成（16 D5）；晚期回执不能覆盖（02 D4） | E2E 至少三条：正常通过、Unverified 停留、Worker 失败后 PM 重规划；再加 SIGKILL、预算耗尽、审批过期、事实陈旧、返回旧 Work 的收件箱用例 |
| 20 | feature-gap 24 第 16 项“多客户端写同一会话语义未定义”；WP23-AC03 仅做 replay | 多端只做只读 attach，写冲突未定义 | 焦点单写者 lease，带 origin + seq，非 lease 客户端只读（03 D8）；attention claim lease 60s/20s/epoch fencing（04 D10）；审批首决定生效、冲突显示（19 D6）；通知去重与焦点锁（27） | 非 lease 端显示“只读，由设备 X 持有焦点”；写按钮禁用；焦点请求需要接管确认；审批在他端已决显示“已在其他端处理”，不覆盖 |
| 21 | feature-gap 24 卖点“Work 一等对象、证据与验证三态、审批轨迹、Run 隔离、跨端接力、渐进披露” | 卖点方向正确，但证据对象仍用 `WorkEvidence`/`WorkVerification`/`WorkVerdict` 旧结构，且验收仍是按钮 | 回执 `kiana.receipt.v1`（15 D2）；证据内容寻址 + locator algebra（15 D3/D4）；验收 `AcceptanceKey` + `VerificationRecord` + 三态（16 D5/D7）；跨端接力用账本与收件箱，不用导出导入 | 保留卖点文案方向；把“证据/验证/验收”拆成三块可视化：证据定位与状态、criterion 覆盖、验收结论与适用版本；不显示“已接受”除非验收门写入 |
| 22 | WP22-AC25 只读扫描、feature-gap 24 第 6/7 项 Work 命令与事件缺口 | 只读 Work 视图就够；事件可轮询 | 新协议必须让 Work 状态从账本投影，禁止 UI 自行推断；事件带 ledger seq，late result 归档；UI 不乐观更新（overview WP21 的消费约束） | Work 读写都走同一 host 协议；UI 只消费事件/快照，不从本地 state 推测验收；断线后先 snapshot 再 delta |
| 23 | feature-gap 24 第 11/12 项 daemon schema 分叉、无 seq/replay；WP23-AC04 的 wire 统一 | 修 daemon 投影 + v2 envelope 就够 | 事件以账本 seq 为唯一序列；所有 wire JSON 走 `kiana-json`；协议 v3 需要覆盖回执、证据、审批、注意力、通知、预算、CompileReport，而不只是会话事件 | 删除任何裸 `serde_json` 投影；为新增对象定义 typed 事件与 golden；客户端按 seq 应用，gap 时 snapshot；不把“会话事件”当 Work 事件 |
| 24 | feature-gap 24 第 35 项与 v2 范围：主题/i18n/无障碍推迟到 v2 | 交互质量可以后补 | 可达性、i18n、窄窗口、键位是基础契约，不是主题美化；新模块 03/04/19/27 的文案与状态本身要求可访问、可翻译、可审计 | 在 MVP 就定义语义结构、焦点顺序、live region、错误码与文案模板、locale 探测、伪本地化测试；主题可后置，但对比度与状态不只靠颜色必须前置 |
| 25 | 三份计划都没有 PM 决策展示；只有 WorkGraph/状态徽章 | PM 是黑盒，用户只看到 agent 输出 | SituationPacket S0-S6 固定版式（05 D1）；10 个 PM 动作 + 确定性短路阶梯（05 D2）；默认单 Worker，并行/Sub-PM 需 7 个条件（05 D3）；降级阶梯可见（05 D9） | Work 详情首屏显示“当前情境：目标/验收/计划前沿/Current 事实/开放问题/最近回执/预算/决策问题”；显示 PM 选了哪个动作、触发哪条阶梯、剩余轮次/派发/重规划；原始 packet 可展开 |
| 26 | 三份计划都没有回执对象；只有 `result` 文本与 `WorkVerification` | 结论就是一段文本，证据是附件 | 回执=结论+证据定位+适用版本+未知项+隐式决策+usage+criterion 覆盖（15 D2）；模型不能伪造 evidence id；Unverified 只能触发补证/重派/升级（05 D5） | 回执卡固定四段：结论、证据定位、适用版本、未知项；每条 claim 可 drill-down 到 evidence；证据缺失显示“无法核实”，依赖结论自动标 unverified；回执不能复制 worker 原文冒充结论 |
| 27 | 三份计划都没有事实版本/陈旧展示；`work.get` 只有结果 | 事实是对话内容，检索即可 | 独立事实账本，Observation/Claim/Decision 分层（13 D2）；双时间轴、Current/Historical/Unknown 三态、软失效（13 D3）；RevisionRef 包含未提交改动/配置/环境/工具链（13 D4）；迟到回执不能成为当前证据（05 D8） | 事实/claim 显示状态与适用版本；工作区变更后相关证据标历史或未知；顶部显示“当前视图基于 revision X”；陈旧事实不得静默当作当前；Unknown 是一等显示 |
| 28 | 三份计划都没有收件箱/ReturnView；焦点只有 activeWorkId | 用户会自己找到哪个 Work 需要他 | 收件箱是持久事件的纯函数投影，合并键 `(work_uid, kind, subject_key)`，按义务强度排序（04 D7）；ReturnView 零模型调用、确定性排序，展示目标/状态/开放义务/等待你/最近结论+适用版本/未读回执/陈旧事实（03 D5）；迟到结果不切焦点（03 D4） | 全局收件箱 + 每个 Work 的 ReturnView；卡片按“安全/不可逆 > 阻塞计划/验收 > 阻塞澄清 > 非阻塞时限 > 主动建议 > 摘要”排序；阻塞项永不被折叠掉；点击回到 Work 时展示 ReturnView，不自动注入上下文 |
| 29 | 三份计划都没有交接包；只有“跨端接力”卖点 | 跨端靠导出导入或看 transcript | 交接包固定 schema：严重度/状态、摘要、已完成、未完成、风险、下一步、未知、证据、假设、do_nothing、source_version、receiver_synthesis（04 D6）；一分钟视图五段；接管/交回需用户选择继续/改向/关闭并给一行理由 | 接管/交回对话框先渲染一分钟视图；跨端/换人必须带 source_version；无交接包不允许接管；接管后默认只读直到交回（04 D11） |
| 30 | 三份计划都没有 CompileReport；feature-gap 24 只把 `RpcSessionState` 加字段 | 上下文编译是内部实现，UI 不需要知道 | 唯一编译路径 + 每请求 attestation，失败即零请求（12 D1）；scope 优先、压缩后重投影、四态（12 D2）；L0-L3 分级压缩（12 D3）；缓存与依赖失效（12 D10）；编译报告与可观测性（12 D12） | 状态栏显示编译状态（revision/fingerprint/压缩级别/截断/缓存命中/失败原因）；失败时明确“未发送模型请求”；Work 详情可展开最近一次 CompileReport；不得让 UI 在编译失败时仍显示“思考中” |

---

## 3. 交互设计弱点

### 3.1 信息架构：以会话为中心，而不是以 Work 为中心

旧计划的主结构是“标题栏 + 会话/Work 侧栏 + 对话区 + 右坞 + 状态栏”。Work 是侧栏的一个分段、右坞的一个标签页；对话永远是主视图。feature-gap 24 甚至明确建议“默认 Simple 模式（聊天 + 审批），打开 Work 模式才显示看板/图/证据”。

问题不在“默认简单”，而在**默认视图没有告诉用户他在和哪个 Work 说话、这个 Work 是否需要他、现在能不能信**：

- 没有 `FocusMarkerV2` 的可见锚点。用户切换会话后，无法确定当前输入会落到哪个 Work；旧计划只有一个 `activeWorkId`，没有 origin/lease/seq，也没有“焦点已失效”状态。
- 没有 ReturnView。用户回到一个旧 Work 时，看到的是 conversation，而不是“目标、状态、开放义务、等待你、最近结论及其适用版本、未读回执、陈旧事实”的确定性摘要。
- 没有全局收件箱。多个 Work 的失败、等待审批、等待验收、需要澄清散落在各自会话里，用户只能逐个点开。
- 没有 PM 决策面板。用户看不到“为什么现在派发/为什么停/为什么重规划”，只看到模型输出。
- 没有预算与编译状态。用户不知道这次 Work 还能花多少、上下文是否被压缩/截断、为何没有发出请求。
- Work 详情把“生命周期”当作一个徽章，无法同时表达“Work 仍 Active、最近提交 Unverified、当前 Run 正在等待审批、预算接近硬顶”这四个正交事实。

建议的信息架构是三主面 + 一设置：

1. **Portfolio / Work 列表**：按 principal × tenant × visibility 过滤；显示生命周期、最近提交验收、注意力计数、预算、关系（阻塞/合并候选/未知）、最后活动；支持 pin/分组/截止时间（28 D1）。
2. **Work 详情**：顶部是 SituationPacket 摘要与 PM 最近决策；中部是计划 DAG、Run/子 Work、回执与证据、事实与陈旧、验收；右栏是按需展开的证据 drill-down，只读，不回写时间线（03 D7）。
3. **Conversation**：焦点绑定的对话；顶部 ReturnView；输入区显示焦点 chip；收件箱入口；切换 Work 必须显式。
4. **Settings**：仍是整页 modal（旧计划的这一点是对的）。

状态栏应显示：焦点 workUid、run_seq、当前提交验收状态、预算、编译状态、连接/只读状态。不要让 UI 用“accepted”一个词概括所有维度。

### 3.2 空态、错误态、断线态：只有连接 banner 和空数组

旧计划中最完整的“异常 UI”是 WP22-AC22 的 ConnectionBanner（starting/ready/restarting/failed + 打开日志），以及 WP23-AC06 的“空 store 返回空数组而不是错误”。这远远不够。

缺失的状态至少包括：

- **Work**：零 Run 的合法 Work（显示“未开始”，30 天无 Run 只提示 stale，不自动删除，02 D5）；不存在 vs 未授权（统一 NotFound，24 D5）；Closed/Archived/Abandoned 的区分；等待验收但 Unverified；NeedsManualReconciliation 冻结；预算耗尽；PM 冻结；降级中。
- **验收**：Submitted、Unverified、unverified TTL 到期后的 `stale_unverified`（仍不是 Rejected，16 D5）；Blocked 作为 Unverified 的原因子类；用户 override 与验收门结论的区分。
- **证据**：Available / Moved / Stale / Missing（03 D7）；无法核实时文案必须是“无法核实”，不能显示绿色勾。
- **事实**：Current / Historical / Unknown；工作区 revision 变化后的失效；外部 URL/API 的 TTL 与 `content_digest` 缺失。
- **审批**：Pending、ApprovedPendingExecution、Executing、Executed、Failed、OutcomeUnknown、Denied、Expired、Invalidated、Conflict、TooLate；他端已决；策略指纹变化导致旧 token 失效（19 D6/D12）。
- **注意力/通知**：silence 的 declined/timed_out/no_responder/expired 四态（04 D5）；通知 Accepted/Sent/Seen 的限定措辞（27 D1）；渠道 parked/失败；静默时段。
- **焦点**：None / Applied / Required（候选列表）/ RepairRequired（reason + observed）；dangling focus 不得自动选最近 Work（03 D9）。
- **上下文**：编译失败即零请求；压缩/截断；trust label；缓存失效；模型能力不匹配（12 D12，26）。
- **连接/离线**：宿主进程、host 协议、模型 provider、工具/MCP、通知渠道、更新服务是不同连接；一个 banner 不能表达全部。

建议为每个对象定义显式的 UI 状态机，并规定“禁止文案”：未验收不得写“完成”；通知未 ack 不得写“已读”；证据 Missing 不得显示“已验证”；预算未知不得显示“0”。空态要区分“确实没有”与“暂无权限/加载失败/离线”，并提供可执行动作（创建 Work、选择焦点、重连、修复焦点、等待审批）。

### 3.3 窄终端 / 小窗口

WP22-AC32 只测 10k 消息的虚拟滚动和 DOM 上限；WP23-AC20 只测文件树渲染 200 节点。旧计划没有桌面窗口的最小尺寸、断点、面板折叠优先级、窄宽审批卡、窄宽 diff、终端 resize 与 DPI 缩放设计。

具体风险：

- 三栏布局（侧栏 + 对话 + 右坞）在 1024px 甚至 800px 宽度下，对话区被挤到不可读；右坞的 Work/证据表格横向溢出。
- 审批卡必须显示完整命令、路径、网络目标、diff、规则和授权预览（19 D10）。窄宽时不能用省略号代替可审查内容，否则用户是在“盲批”。正确做法是纵向滚动或全屏 sheet，保证全部 payload 可达。
- diff 在窄宽时不能强行并排；应退化为统一 diff，或隐藏 gutter 只保留内容，避免 gutter 吃掉全部宽度；大文件仍需跳过并解释原因。
- 终端需要真实 `cols/rows` 与 resize（WP23-AC22 已测 resize），但 UI 还要处理面板折叠、字体缩放、CJK 全角、ANSI/bidi/零宽字符清洗（19 D10）。
- CJK 与 emoji 的宽度、换行、截断必须在窄宽下测试；不能只用英文 fixture。
- 多显示器/125%、150% 缩放、Linux WebKitGTK 字体差异会改变布局；旧计划没有测试矩阵。

建议定义响应式层级：≥1440px 三栏；1024–1439px 两栏（右坞变抽屉）；<1024px 单栏 + sheet；最小窗口建议 960×600，终端/编辑器最小尺寸单独定义。AC 应包含 136px 窄侧栏、360px 短高度、200% 缩放、CJK 长路径、审批全 payload 可滚动可达。

### 3.4 键位冲突

旧计划的键位设计只有两条：审批卡 Escape 等同 reject；发送 Cmd/Ctrl+Enter。没有键位注册表、上下文、冲突检测、用户重绑定、IME 保护或模态保护。

真实的冲突面：

- Escape 同时可能表示“拒绝审批”“关闭面板”“取消 Run”“退出全屏”“清空搜索”“关闭对话框”。必须按焦点作用域限定；审批未获得焦点时 Escape 不能拒绝。对持久授权，习惯性 Escape 更不能产生“记住”决定（qwen 的 ToolApproval 就把 Escape 分为“关闭但不记录决定”与“默认拒绝”两种语义）。
- 审批卡内数字键/Enter/Space 与终端、CodeMirror、命令面板冲突；终端必须捕获大部分按键，但审批覆盖层必须优先。
- IME 组合期间（中文输入）不能触发单字母快捷键；`aria-modal` 对话框打开时全局快捷键应让位。
- 用户自定义键位与内置键位冲突时，需要确定性优先级和可视化冲突提示；不能默默覆盖。
- Cmd/Ctrl+K、Cmd/Ctrl+P、Cmd/Ctrl+W、Cmd/Ctrl+N 在 macOS/Windows/Linux 的语义不同；键盘布局（AZERTY 等）也有差异。

建议引入键位层：`global` → `work` → `approval` → `editor` → `terminal`，带 `when` 条件、用户层优先、加载时唯一性校验和冲突诊断；Esc 的语义按层定义；审批卡默认聚焦安全项但不抢正在输入的焦点；所有单键快捷键在 IME 组合与可编辑目标中禁用；提供“查看快捷键/冲突”设置页。

### 3.5 可达性（屏幕阅读器、色盲、键盘）

旧计划把主题/i18n/无障碍放在 P2/v2（feature-gap 24 第 35 项、v2 范围），只在 WP22-AC21 写了“dangerous 默认聚焦 reject”。这对一个需要用户批准命令、审阅证据、判断验收的桌面应用是不够的。

具体缺口：

- 审批卡没有 `role=alertdialog` / `aria-labelledby` / `aria-describedby`；屏幕阅读器用户可能只听到工具名，听不到完整参数、路径、风险与授权范围。
- 流式文本、回执到达、收件箱计数、审批状态变化没有 live region。哪些用 polite、哪些用 assertive 必须定义；审批与安全事件用 assertive，进度与摘要用 polite。
- 焦点管理：审批出现时抢焦点会打断正在输入的用户；不抢焦点又可能让键盘用户错过。正确做法是“安全默认 + 可预测焦点 + 不劫持可编辑目标”，并在审批成为最上层时提供可听见的到达提示。
- 状态大量使用颜色：验收三态（Passed/Failed/Unverified）、事实三态（Current/Historical/Unknown）、证据四态（Available/Moved/Stale/Missing）、审批风险等级。色盲用户无法区分；必须同时使用文字、图标形状、纹理或位置。
- 虚拟滚动会破坏屏幕阅读器的“共 N 项、第 M 项”语义；需要 `aria-setsize/aria-posinset`、范围播报和“跳到未读/审批”的键盘路径。
- 终端、diff、文件树、拖拽分隔条、右键菜单都缺少键盘可达性与焦点环。
- 对比度、减少动效、字体缩放、200% 缩放没有验收标准；`prefers-reduced-motion` 不是可选装饰。

建议把可达性写成 MVP 契约：语义结构、焦点顺序、live region 分级、状态不只靠颜色、键盘完成“审批/验收/切换 Work/打开收件箱”四条主路径、axe 自动检查 + 人工屏幕阅读器脚本（NVDA/Orca/VoiceOver，具体环境需在 CI 外执行并记录）。颜色盲测试至少覆盖红绿色弱与蓝黄色弱。

### 3.6 国际化

旧计划基本没有 i18n：feature-gap 24 把“外观/语言”放进设置表，但实现推到 v2；WP22/WP23 的 AC 全是中文/英文硬编码；没有 locale 探测、回退、复数、RTL、日期/数字格式化、错误码与文案模板。

桌面端一旦要出海，至少需要：

- locale 解析顺序：显式配置 → 环境变量 → 系统语言 → 回退 `en`；中文要区分 `zh-CN` / `zh-TW` / `zh-Hant`；区域别名要归一化。
- 类型化 key、懒加载词典、复数规则、`Intl.ListFormat`、日期/时长/货币格式；RTL 的 `dir` 与布局镜像。
- 协议里只传稳定错误码与参数，不传本地化字符串；UI 用“code + 模板 + params”渲染。审批、验收、证据状态尤其不能把英文句子当协议字段。
- `kiana-json` 的数字格式是磁盘/协议稳定性要求，不是 UI 显示格式；UI 必须用 `Intl.NumberFormat`，否则会显示 `1e+21` 或错误的小数位。两者要明确分层。
- 安全文案（批准/拒绝/记住规则/覆盖/删除）不能机器翻译后直接上线；需要文案审查与截图回归。
- 伪本地化（加长 30%、变音符号）应作为布局测试；CJK 断行、标点挤压、长英文单词、RTL 混排都要有 fixture。
- 跨窗口语言切换要原子：locale 与词典成对提交，不能出现“语言变了但复数规则还是旧的”（opencode 的 i18n machine 就是这个思路）。

### 3.7 性能（长 transcript、大 diff、大量事件）

旧计划的性能 AC 有好的起点：WP22-AC32 的 10k 消息/约 34 行 DOM/50ms 帧；WP23-AC14 的单文件 2MiB 跳过；WP23-AC20 的文件树 200 节点；WP23-AC22 的 1MB 终端背压。但仍有明显缺口：

- 流式 token 高频追加没有预算。只测“静态 10k 消息”不等于测“每秒几十次 append + 自动跟随 + 代码高亮”。
- 事件没有合并/节流 AC。feature-gap 24 提到 `message_update` 16–33ms 合并，但没有变成可测验收；Work 事件、收件箱、通知、终端输出也需要各自的合并策略。
- 虚拟滚动的测量缓存、动态高度、resize、搜索跳转、sticky prompt、未读锚点没有设计。只规定 DOM 行数，不能保证滚动位置稳定和屏幕阅读器正确。
- 大 diff 的语法高亮、并排/统一切换、渲染缓存、窄宽退化没有 AC；每次重挂载重新高亮会卡顿。
- 证据/回执/事实列表会随 Work 增长，旧计划没有分页/watermark/虚拟化；收件箱也可能很长。
- 内存上限只写“<300MB（以实测为准）”，不是可执行门禁；没有启动时间、首屏时间、审批卡渲染时间、快照解析时间、重连 replay 时间的预算。
- 10 万级事件、8MiB 单行、2MiB diff、10k 文件树、1MB 终端突发应组合测试；只测单项会漏掉叠加退化。
- 主线程上的 JSON 解析/序列化、语法高亮、diff 计算、图片解码都可能阻塞输入；需要明确哪些在 host、哪些在 worker、哪些增量应用。

建议性能 AC 分层：输入延迟 p95、帧预算、内存峰值、启动到 ready、审批卡全 payload 首帧、10k/100k 事件 replay、2MiB diff、10k 文件树、终端吞吐、重连恢复时间；并加入持续基准，而不是一次性人工测试。

### 3.8 多端一致性

feature-gap 24 第 16 项已经指出“多客户端写同一会话语义未定义”，但只给了“host 单写者 + lockfile，其他 attach 只读”的方向；WP23 只做同机多客户端只读；v2 才考虑远程。新设计要求多端是一等能力（24），仅“只读 attach”不够。

缺失的一致性设计：

- 焦点 lease：谁持有当前会话焦点、origin 设备、seq、过期时间；非 lease 端只读；lease 转移需要确认；dangling focus 不能自动选最近 Work。
- read-your-writes：用户在本端确认后，下一次读取必须看到自己的写入；需要 ack 水位，而不是乐观 UI。
- 事件快照/增量：`ForegroundSnapshot` + `ForegroundDelta`，gap 时 refetch；不能用半截 replay 拼状态。
- 审批并发：两个端同时点批准/拒绝，首个 decisionSeq 生效，第二个显示 Conflict，不覆盖；执行租约与结果去重。
- 注意力应答：claim lease 60s、20s 心跳、epoch fencing；过期回答显示 StaleClaim，不覆盖新回答。
- 通知：同一事件在多端只提示一次（焦点锁/去重），但“已读”是用户 ack 水位，不是某端打开窗口就算已读。
- 验收：一个 Work 一个验收控制器，epoch/ submission_seq/ criteria_hash/artifact_digest CAS；旧终端的迟到结论 append-only，不能覆盖新结论。
- 权限：principal/tenant/visibility 在服务端过滤；UI 的能力标志只用于隐藏按钮，服务端每次写都复核。

旧计划的“多窗口”只是 attach 只读，没有这些状态；UI 也没有“他端已操作/只读/冲突/过期”的表达。建议在 MVP 就做单机多窗口的 lease 与冲突显示，v1 做跨设备；不要等到 v2 再补语义。

### 3.9 离线 / 重连

WP22-AC11 只覆盖 sidecar 崩溃重启；WP23-AC02/03/11 覆盖 seq/心跳/replay/snapshot/对账。这些是必要基础，但不是完整的离线体验。

缺失：

- 离线读模式：UI 必须明确“只读且可能过期”，不能允许写；V1 不做离线写、不自动合并、不做 CRDT（03 D8）。
- 每种资源的离线状态：Portfolio 列表、Work 详情、收件箱、审批、终端、编辑器、通知渠道、更新服务状态不同；一个“断线”banner 不够。
- 重连时不能重放副作用：审批决定、终端输入、文件写、Work 操作都必须有幂等键与结果查询；不能“重发一次”。
- 审批 TTL 是持久 deadline，离线期间过期就是 Expired；不能恢复后自动批准（19 D7）。
- 终端进程可能在 host 存活时继续运行；UI 断线后恢复需要 output seq 补齐或明确截断；不能假装字节连续。
- 焦点 lease 在离线期间可能过期；恢复后必须重新申请/确认，不能继续写。
- 通知 ack 水位、未读回执、收件箱折叠在离线/重连后要一致。
- 更新检查、模型 provider、MCP/OAuth 的失败是不同错误面，不应都落在“连接失败”。

建议为每个面定义“在线/只读离线/恢复中/失败”四态与可执行动作，并明确“离线期间产生的本地草稿”如何处理：编辑器草稿可本地保留但保存时必须冲突检测；审批不能离线决定；终端输入不能离线排队重放；聊天草稿可保留但不自动发送。

### 3.10 测试方法缺失

旧计划的 AC 大多是可机器判定的命令/协议测试，这是优点；但测试方法仍有系统性缺口：

- 大量 AC 在测实现细节（wire 字节、命令表、DOM 行数），没有测用户可观察结果（能否判断哪个 Work 需要我、能否发现 Unverified、能否在冲突中不覆盖）。
- UI 测试以 Vitest/jsdom 为主，测不到布局、焦点、IME、真实 WebView、屏幕阅读器、缩放、CJK 宽度。
- E2E 只有一条 happy path（WP23-AC33），且以 accept 为终点；没有 Unverified、PM 重规划、预算耗尽、审批过期、事实陈旧、他端已决、离线重连、SIGKILL 分支。
- 没有故障注入矩阵：host 在每个状态被 kill、磁盘满、只读文件系统、权限拒绝、时钟跳变、TTL 边界、seq gap/overlap、重复/迟到/乱序响应、慢消费者、PTY 孤儿、进程组逃逸。
- 没有多端并发测试：两个客户端同时审批、同时切焦点、lease 过期、通知去重、read-your-writes。
- 没有可达性测试：axe 自动检查、键盘遍历、焦点顺序、live region 播报、对比度、色盲模拟、屏幕阅读器人工脚本。
- 没有 i18n 测试：伪本地化、RTL、复数、日期/数字格式、错误码模板。
- 没有视觉回归治理：截图基线属于哪个 OS/WebView/缩放/主题；更新基线的审批流程；字体差异如何容忍。
- 没有性能回归门禁：一次性跑 10k 消息不等于持续基准；没有 p95、内存峰值、启动时间、replay 时间的阈值。
- 没有验收语义测试：Unverified 不被当作通过、旧 acceptance epoch 的 verdict 被拒绝、迟到回执不覆盖、证据缺失导致依赖结论 unverified、预算耗尽 PM 选 StopWithGaps。
- 没有测试数据版本化：fixture 与旧 `work_records`/checkpoint/settings 的迁移需要版本化与回滚测试。

建议测试金字塔：

1. 纯函数/状态机测试（焦点、审批、收件箱、连接、回执校验、验收 CAS）；
2. 协议 golden + 属性测试（seq 单调、幂等、JSON 字节稳定、id 唯一）；
3. 组件测试（a11y 角色、键盘、IME、窄宽、CJK、错误态）；
4. 多端并发/故障注入测试；
5. 真实 Tauri E2E（xvfb + tauri-driver），覆盖 happy path 与至少 5 条失败路径；
6. 人工可用性/屏幕阅读器/文案审查。

---

## 4. 本地参考项目中更好的做法

以下行号均来自本次审计实际打开并读取的文件。`reference_project` 的根目录是 `/home/ctyun/code/kiana/reference_project/`，下表路径均相对该根目录。

| 主题 | 参考位置（实际打开） | 可抄做法 | 对应旧计划缺口 |
|---|---|---|---|
| 收件箱的信息架构与状态 | `opencode/packages/app/src/shell/titlebar/inbox-list.stories.tsx:51-96`、`:135-184`、`:231`、`:320-342` | 按 needsAttention/recent/archived 分段并显示计数；空态、从未运行、密集、窄侧栏、短高度、加载、仅归档都有 story；`aria-live="polite"` 播报动作结果；折叠“显示更多”保留可访问状态 | 旧计划没有收件箱，更没有按义务强度分组、空态/窄宽/加载 story |
| 审批请求的并发与迟到响应 | `opencode/packages/app/src/session/requests/permission-machine.ts:1-9`、`:25`、`:55-100` | 用 attempt 防止上一轮迟到失败/超时移动新一轮；`replied` 是终态；`permission.replied` 明确“来自本端或其他客户端”；回复超时 15s、保留 256 条；回复中/已回复按钮禁用 | WP22-AC21 只写“首个决定生效”，没有他端、迟到、重复、回复中状态；15s 是 UI 回复超时，不是审批 TTL，需与 19 D7 的 10 分钟 TTL 分层 |
| 审批卡完整 payload 与选项顺序 | `opencode/packages/app/src/session/requests/session-permission-dock.tsx:48-67`、`:86-105` | 拒绝/始终允许/仅一次按钮；完整参数与资源列表；注释明确“滚动而不是截断，因为用户要批准这些参数，全部必须可达”；按钮在响应中禁用 | 旧计划只说三按钮，没有“不可截断”的验收；窄宽时容易退化成盲批 |
| 自动复核的重试与栅栏 | `opencode/packages/app/src/session/requests/auto-approve-machine.ts:1-13`、`:14-35` | 自动复核重试 2 次、1s 延迟、15s 回复超时、30s 清扫；runId + attempt 防止取消/已解决的旧循环影响新循环 | 旧计划完全没有自动复核；19 D8 需要三态复核与熔断，可借鉴其栅栏与超时分层 |
| 澄清问题的草稿与迟到回复 | `opencode/packages/app/src/session/requests/question-machine.ts:4`、`:8-28`、`:222`、`:248-282` | 30s 超时；QuestionSpec/Draft/CacheSnapshot；dock 消失前发出的回复仍然结算；失败/超时保留草稿；busy/tab/draft 状态 | 旧计划没有“澄清”与“审批”的区分；新设计 04 D13/AttentionKind 需要 Clarification 独立类型，且草稿不能丢 |
| 乐观提示的 admission 与重连 | `opencode/packages/app/src/session/handoff-machine.ts:4-10`、`:19-41`、`:160`、`:193-222` | held/sending/awaiting-echo/syncing 状态；1s echo、30s send、10s sync 超时；attempt 栅栏；断线时等待重连，重连后立即 sync；不把未确认的本地状态当服务器状态 | 旧计划 WP22-AC34 只做“应答即落盘”，没有 admission echo、断线等待、重连同步；多端 read-your-writes 需要这层 |
| 键位优先级、IME、模态保护 | `opencode/packages/app/src/shell/commands/keymap.ts:14-24`、`:60-67`、`:72-123`、`:210-225` | 组合键 `mod+k mod+c`；捕获阶段；文本输入中的单键绑定不拦截；Escape 清空、Backspace 弹出序列；global + focus layer，`when` 优先、用户自定义优先、拒绝后交给下一层/焦点元素；IME 组合与 `aria-modal` 对话框打开时丢弃按键 | 旧计划只有 Escape 与 Cmd/Ctrl+Enter；没有键位冲突、IME、模态保护、用户重绑定 |
| 审批键盘焦点与安全默认 | `qwen-code/packages/web-shell/client/components/messages/ToolApproval.tsx:47-61`、`:150-175`、`:178-212`、`:520-620` | 审批出现时只在最上层拉焦点；split view 可设 `keyboardActive=false`，不抢另一窗格；Escape 可配置为“拒绝”或“仅关闭不记录”；安全默认按选项类型计算，持久允许不落在默认；拒绝选项排序靠前；键盘事件作用域限于面板；输入中的用户不被劫持 | 旧计划 AC21 只写“dangerous 默认 reject”，没有选项排序、焦点作用域、被覆盖窗格、Escape 语义配置 |
| 目标/计划审批的可读结构 | `qwen-code/packages/web-shell/client/components/messages/GoalApprovalContent.tsx:9-104` | overview/full 两个页签；按 Outcome、Done when、Must not、Budget、On block、Context 分段；能提示“将替换已有目标”；全文保留；控制字符清洗 | 旧计划没有 PlanApproval；04 D13 要求显示已澄清/未知/默认/验收/预算，可借用其分段与全文可达 |
| 澄清与审批的区分 | `qwen-code/packages/web-shell/client/utils/askUserPermission.ts:21-73` | 识别 AskUserQuestion 与普通工具审批；语言中性的问题快照，畸形条目跳过而不是抛错 | 旧计划只有一种 `permission_card`；新设计有 Clarification、PlanApproval、AcceptanceReview、PermissionRef、TakeoverRequest 等多种注意力 |
| 长 transcript 的虚拟化与锚点 | `qwen-code/packages/web-shell/client/components/MessageList.tsx:2431-2470`、`:4760-4815` | 30px 跟随底部阈值、160px 加载旧历史阈值、30 帧锚点等待、200 条启用虚拟化阈值；`anchorTo:'end'`、动态测量、`shouldAdjustVirtualScrollPositionOnItemSizeChange`、搜索跳转、旧历史锚点恢复 | 旧计划 AC32 只测行数/帧时间；没有跟随、锚点、搜索跳转、动态高度、resize |
| 流式 transcript 的增量与缓存 | `ClaudeCode/src/components/VirtualMessageList.tsx:15`、`:32-38`、`:72-76`、`:134-145`、`:308-324`、`:339`、`:382-420`、`:858-867` | HEADROOM、sticky prompt 缓存、高度缓存失效、按消息对象 WeakMap（append-only 消息不会变）、流式期间增量 keys、未测量默认可见、搜索两阶段跳转、顶/底 spacer | 旧计划没有消息对象缓存、sticky prompt、搜索跳转、流式测量策略 |
| 大 diff 的渲染缓存与窄宽退化 | `ClaudeCode/src/components/StructuredDiff.tsx:23-41`、`:54-58`、`:68-76`、`:87-90` | 模块级 WeakMap 避免重挂载重复高亮；窄终端若 gutter 吃掉全部宽度则跳过 split；预切 gutter/content；按宽度缓存最多 4 个变体，防止 resize 累积 | 旧计划 AC14 只测 diff 内容 golden，没有渲染性能与窄宽策略 |
| 减少动效与跟随行为 | `opencode/packages/app/src/session/timeline/virtualizer.tsx:49`、`:110-111`、`:156-167`、`:222-253`、`:1185`、`:1200` | `prefersReducedMotion`；follow 决定锚定；活动项与锚点加入 range；36px 状态车道；减少动效时用 `auto` 而非 smooth；CSS `motion-reduce` | 旧计划没有减少动效、跟随/用户上滚意图、状态车道 |
| 提示的渐进披露与快捷键提示 | `ClaudeCode/src/components/CtrlOToExpand.tsx:21-48` | 用统一 shortcut 显示函数；在子 agent 或虚拟列表中隐藏提示，避免提示刷屏 | 旧计划没有快捷键提示与“在合适层级隐藏提示”的设计 |
| 更新器的并发保护与 kill switch | `ClaudeCode/src/components/AutoUpdater.tsx:42-50`、`:61-77`、`:81-120` | 30 分钟检查；`isUpdatingRef` 防并发安装；服务端 `maxVersion` kill switch；当前版本高于上限则跳过；区分 development/npm-local/npm-global/native 安装方式 | WP23 有签名/回滚，但没有 kill switch、并发安装防护、安装方式识别；旧计划 AC29 只做版本/通道/URL |
| 桌面 handoff 的版本门与 flush | `ClaudeCode/src/components/DesktopHandoff.tsx:21`、`:71-99`、`:110-134`、`:136-160`、`:186-191` | checking/prompt-download/flushing/opening/success/error 状态；检查安装与版本；跳深链前 flush session storage；错误页任意键关闭；成功 500ms 后优雅退出 | 旧计划“跨端接力”只有卖点；04 D6 需要交接包与接管确认，CLI→桌面 handoff 还需版本门、flush、失败可见 |
| 协议 envelope 与序列化范围 | `codex/codex-rs/app-server-protocol/src/protocol/common.rs:132-208`、`:214-300`；`src/rpc.rs:1-80` | `ClientRequestSerializationScope` 区分 Global/Thread/ThreadPath/CommandExecProcess/Process/FuzzyFileSearchSession/FsWatch/McpOauth；宏生成 request enum、`request_id`、serde tag `method`、camelCase、`id()`、`method_name()`、`serialization_scope()`、TryFrom；明确“不是严格 JSON-RPC 2.0”；RequestId 支持 String/Integer | 旧计划 v2 envelope 只有 v/id/method/params，没有序列化范围、request id 类型、notification/response 错误结构；新协议还要携带 Work/审批/回执对象 |
| 协议 schema 导出与实验能力门 | `codex/codex-rs/app-server-protocol/src/export.rs:1-60`；`src/experimental_api.rs:4-31` | 生成 TypeScript 头 “GENERATED CODE! DO NOT MODIFY BY HAND!”；schemars 导出 JSON/TS schema；实验方法列表；`experimental_required_message` 明确“需要 experimentalApi capability” | 旧计划没有 schema 生成/实验能力门；多端 SDK 与协议演进需要 |
| TUI 键位上下文与冲突 | `codex/codex-rs/tui/src/keymap.rs:1-130` | 模块文档明确优先级 `context -> global fallback -> defaults`；解析 canonical key spec；唯一性保证“同一焦点路径下一个键不能触发多个动作”；可读的用户错误与配置路径；RuntimeKeymap 覆盖 app/chat/composer/editor/vim/list/agents/approval | 旧计划键位只有两条；桌面端应借用“上下文 + 全局 + 默认 + 唯一性校验”的模型 |
| 通知的焦点锁与去重 | `opencode/packages/app/src/shell/notifications/coordinator.ts:9`、`:16-75`、`:78-132`；`focus-lock-machine.ts:32-72` | Web Locks 共享焦点锁：只有聚焦窗口显示提示，系统通知需要独占焦点锁；按 `${kind}:${eventID}` 去重；localStorage 保留最近 500 条；状态 unfocused/requesting/held/disposed；无人想要的授权必须释放 | 旧计划通知只是 toast；27 D1/D3 需要“同一事件多端只提示一次 + Seen 只由用户 ack” |
| 离线报告的重试与恢复 | `opencode/packages/app/src/shell/notifications/machine.ts:60`、`:150-215` | 离线时放弃的报告在连接恢复后重试一次；重连时不重复旧 attempt；未读水位与 legacy 迁移 | 旧计划没有通知渠道离线/重试；也没有“失败不阻塞 Work” |
| 每个服务器的收件箱重试 | `opencode/packages/app/src/shell/titlebar/inbox-branch-machine.ts:1-12`、`:19-49` | 批量 4、15s 加载超时、1s/4s 退避、重试 2 次；每服务器 connected 集合；failed 表示“重试耗尽，等待服务器重连” | 旧计划只有一个 Work 列表；多工作区/多服务器时没有按源重试与失败态 |
| 错误页与恢复动作 | `opencode/packages/app/src/shell/errors/machine.ts:3-5`、`:21-46` | 错误动作 30s 超时、致命记录 2s；idle/checking/installing/exporting/failed/disposed；一次只允许一个动作；可恢复崩溃页 | 旧计划只有连接 banner 和日志；Work/证据/验收/预算错误需要不同恢复动作 |
| i18n 的 RTL 与跨窗口同步 | `opencode/packages/app/src/runtime/i18n/language.tsx:40-46`、`:70-87`、`:96-127`；`machine.ts:3`、`:8-13`、`:30-40` | RTL locale 集合与 Direction；rich template、`Intl.ListFormat`；typed keys、懒加载词典；10s 加载超时；“locale 与词典永远是已提交的一对”，语言、复数规则、`lang/dir`、存储选择一起切换；跨窗口 `locale.synced` | 旧计划 i18n 推后；新 UI 需要 locale/词典原子切换、RTL、复数与跨窗口一致 |
| 中文 locale 归一化与回退 | `goose/ui/desktop/src/i18n/index.ts:1-80` | 配置/环境 → `navigator.languages` → `en` 回退；`zh/zh-CN/zh-Hans*/zh-SG/zh-MY → zh-CN`，`zh-Hant*/zh-TW/zh-HK/zh-MO → zh-TW`；17 个 locale；`normalizeLocaleTag` 处理下划线、`@rg`、区域；react-intl | 旧计划没有 locale 探测与中文变体；中文产品至少要先做对这一层 |

---

## 5. 值得保留的部分

### 5.1 产品与技术选型

- **Tauri 2 + 独立 `desktop/` workspace**：这是正确的方向；根 workspace 不引入 tauri 依赖（WP22-AC29），并保持 32+1 crate 的边界。保留，但要把 Tauri 版本、构建矩阵与 WebKitGTK 回退方案写成可执行 ADR。
- **修正 WP23 DoD 与硬约束的冲突**：WP23 DoD 第 2 条要求 `desktop/src-tauri` 以 `kiana-desktop` 加入根 workspace members，这与 WP22-AC29、feature-gap 24 的独立 `desktop/` 方案以及“tauri 依赖不进根 workspace”的硬约束冲突。应改为 `cargo nextest run --manifest-path desktop/src-tauri/Cargo.toml` 或独立 workspace 门禁，根 workspace 的 `cargo metadata` 中不出现 tauri。
- **`kiana-desktop-core` 纯 Rust、`Send` HostLink**：把 `!Send` 的 `AgentSession` 留在 host 进程，UI 只拿 channel/typed events，符合 LocalSet 硬约束。保留，并补 compile-fail 测试防止 session 进入 Tauri State。
- **sidecar 生命周期**：进程组/Job Object、45 秒就绪、250/500/1000ms 三次重启、8MiB×3 日志、stderr secret 清洗、幂等停止、无孤儿。保留；补“重启期间 Work 状态如何显示”“crash loop 后如何导出诊断”。
- **三平台打包与 CI 门禁**：macOS arm64 `.app/.dmg`、Windows x64 NSIS、Ubuntu deb，sidecar 入包，缺失即失败，NOTICE/许可证检查。保留。
- **`--smoke` 在 `tauri::Builder` 之前**：保留，能把“无 UI 启动/协议握手”纳入 CI。

### 5.2 协议与宿主

- **协议 v2 envelope**：`v/id/method/params`、`seq/type/event`、`hello {lastSeq}`、`events.replay`、`session.snapshot`、`resyncRequired`、稳定错误码（WP23-AC01 至 AC05）。保留，并扩展为 Work v3：回执、证据、审批、注意力、通知、预算、CompileReport 都要 typed。
- **8MiB 分帧、LF-only、超长行 `line_too_large` 且连接保持**：保留；配合 kiana-json 字节稳定与 golden fixture。
- **`kiana-json` 纪律**：所有落盘/协议/模型 JSON 走 `stringify`/`format_js_number`/`sort_js_keys`；删除裸 `serde_json` 投影（WP23-AC04 的 `app.rs:2767`）。这是不可谈判的约束。
- **恢复与对账**：seq/心跳/replay/snapshot、`needs_manual_reconciliation` 横幅、无自动重放副作用。保留，但要把“恢复”从会话级扩展到 Work 级，并明确验收 epoch/提交序号。

### 5.3 文件、checkpoint、终端

- **文件系统 jail**：`..`、绝对路径、符号链接逃逸、`.git/node_modules/target` 忽略、2MiB 只读、二进制 base64（WP23-AC17）。保留。
- **`fs.write` 的 `expectedSha256`、temp+rename、权限位保留、审计、失败无残留**（WP23-AC18）。保留，并补“写后触发 WorkspaceRevision/证据失效”的链路。
- **checkpoint 的 list/diff/restore 安全**：路径安全、符号链接逃逸、2000 文件/8MiB 限额、二进制/CRLF/无换行、`RestoreTransaction` 回滚、用户手改保护、旧 metadata 兼容（WP23-AC12 至 AC16）。保留为“变更审阅与恢复引擎”；但它是证据/版本的一个来源，不能直接当验收结论。
- **`kiana-pty`**：移植 codex 的 PTY 测试（echo/resize/terminate/Windows cfg）、base64 输入、输出 seq、1MB 背压不丢、启动超时、kill 幂等、cwd jail、2 秒清理（WP23-AC21 至 AC23）。保留；注意根 workspace 依赖与附录 A 同步。

### 5.4 设置、MCP、记忆、更新

- **SettingsManager 单一写者、9 层来源、origin/locked/fingerprint**（WP23-AC28）：保留。GUI 只做配置编辑器，不做第二套存储。
- **MCP CRUD 的 scope 限制、trust_required、config_changed、运行中服务器先停止、env 只回 key 不回值**（WP23-AC24/25）：保留；破坏性 MCP 操作要走 Approval Center，不是普通设置保存。
- **扩展启停的 union 语义与外部编辑诊断**（WP23-AC27）：保留。
- **更新器的 channel/version/URL allowlist、签名失败拒绝、安装失败回滚、`latest.json` 无 secret 失败**（WP23-AC29 至 AC32）：保留；补 kill switch、并发安装防护、安装方式识别与 Linux deb/AppImage 分发策略。
- **记忆页的 list/search/delete/索引重建/审计**：作为“已有记忆的管理”保留；但新写入必须改为 17 的候选审批，不能直接让模型落盘。

### 5.5 交互与测试

- **布局骨架**：标题栏、侧栏、对话区、右坞、状态栏的划分本身合理；保留骨架，重排信息架构为 Portfolio / Work 详情 / Conversation。
- **内联审批卡放在触发它的工具调用下方**：保留；但要换成 Approval Center 的状态与完整 payload，并加他端/过期/冲突显示。
- **渐进披露**：保留“默认简单、Work 模式展开”的方向；但默认也必须显示焦点、ReturnView 摘要、收件箱入口与验收状态，否则“简单”会变成“看不见风险”。
- **深色/浅色、命令面板、托盘、关窗隐藏后台继续**：保留；补“关窗后 Work 继续 + 完成/审批通知 + 重新打开时的 ReturnView”。
- **可机器判定的 AC、golden fixture、nextest/Vitest/tauri-driver + xvfb、PR 附执行证据**：保留，并扩展到状态机、a11y、i18n、故障注入、多端并发。
- **feature-gap 24 的 17 条接口缺口清单**：保留为 backlog 与回归清单；其中第 1/2/4/6/7/9/10/11/12/13/16 条仍然有效，但解决方案要按新对象重写（审批中心、Work 账本、回执、证据、焦点、预算、通知）。
- **DeepSeek Harness 的“关窗隐藏、后台继续”产品直觉**：保留；不要照搬其传输、版本与域名口径（feature-gap 24 已标注待确认）。

### 5.6 必须降级或重命名的部分

- 旧 WP24 “Work 产品化”的 `/work` 只读面板、`kiana work` CLI、离线验收永远 unverifiable 等前提，按 overview 的裁定降级/重命名为“Work v1 只读消费者”，不要与 RPC/协议冲突。
- `WorkGraph` 作为权威、`accept/reject` 按钮、子 agent 运行树作为主视图、`permission_card` 作为审批中心、`checkpoint` 作为验收证据、记忆文件直接编辑，这六项都应降级为“派生视图/局部能力”，不再承担产品语义。
- 主题/i18n/无障碍不能再放到 v2 末尾；视觉主题可以后置，但语义结构、焦点、对比度、状态不只靠颜色、locale 探测与错误码文案必须进入 MVP 契约。

---

## 6. 一句话总结

旧桌面计划把“会话式 coding agent 的壳”做得相当扎实，但 Work 模式的产品对象几乎全部缺位：没有 PM 决策、回执、事实陈旧、验收三态、收件箱/ReturnView、交接包、预算、记忆候选审批、Sub-PM 树和 CompileReport；交互质量又被推迟到 v2。正确的做法不是重写宿主协议和打包，而是保留 sidecar/协议/文件安全/设置/更新这些工程资产，把 UI 的信息架构与状态模型换到 Work 账本、回执、验收门、焦点与收件箱之上。
