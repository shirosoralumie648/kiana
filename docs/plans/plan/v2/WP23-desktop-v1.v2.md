# WP23 桌面端 v2：Work 前台、决策与验收、审批中心、协议 v2 快照/增量、检查点/文件/终端、设置与更新

> 状态：v2 重写（2026-11-27）。本文件替代 `/tmp/kplan/plan/WP23-desktop-v1.md`，不修改原文件；读者无需阅读旧版即可实施。
> 上游依据：`/tmp/kplan/work-design/00-OVERVIEW.md` 与 `modules/01..31`（下称「模块 N」）；`/tmp/kplan/wf-ui/ui-contract.md`（下称「契约」）；`/tmp/kplan/wf-ui/audit-desktop.md`（下称「审计」）；`/tmp/kplan/wf-ui/code-tui-host.md`（下称「宿主现状」）；`/tmp/kplan/feature-gap/24-desktop-gui.md`（下称「桌面调研」）。
> 代码基线：分支 `integration-hardening`（2026-11-27 工作树）。`path:line` 均来自当前工作树；参考项目路径相对 `/home/ctyun/code/kiana/reference_project/`。
> 引用纪律：只引用实际打开或检索到的来源；产品版本只作选型输入（Tauri 2.12.7，2026-11-18 发布，来源 crates.io，桌面调研核对）；无法核实处标 [未核实]。
> 语言：全文简体中文；协议字段、枚举与代码标识保持英文原样。

## v2 变更说明

### 删除（不再实施）

| # | 删除内容 | 理由与依据 |
|---|---|---|
| D1 | 以「WorkGraph 子代理运行树 + accept/reject 按钮」为中心的 Work 面板 | 审计 §2 条目 #1/#2；模块 31 D2/D3/D10；契约 R1/R2/R3。Work 的权威是账本（模块 02），验收只能由独立验收门写（模块 16），审批不等于验收。 |
| D2 | `permission_card` 三选一即「审批中心」 | 审计 §2 #4；模块 31 D9；契约 R76–R83。改为审批中心：16 字段 `ApprovalBinding`、9 态、`decisionSeq` CAS、服务端 TTL 10 分钟、批量只允许 Reject、默认焦点在 Deny。 |
| D3 | 以会话侧栏为主的信息架构与「一个会话一个 Work」的默认布局 | 审计 §3.1；模块 31 D1/D2。改为五路由 `/work`、`/work/:uid`、`/inbox`、`/approvals`、`/settings`；默认打开最近焦点 Work；切换 Work 只切焦点与 Lens，不新建会话。 |
| D4 | 旧 DoD「`desktop/src-tauri` 以 `kiana-desktop` 加入根 workspace members」 | 审计 §5.1 与工程硬约束「tauri 依赖不进根 workspace」。改为独立 workspace + `--manifest-path` 门禁 + 断言根 `cargo metadata` 无 tauri。 |
| D5 | 「v1 不做 i18n、无障碍专项、托盘、系统通知、多窗口」 | 审计 §3.2/§3.3；模块 31 D7/D11。a11y 与 i18n 是基础契约，从 S1 建 message catalog；托盘/迷你窗/系统通知属 S15。 |
| D6 | v1 承诺跨机多设备同步 | 00-OVERVIEW P0-8 与 INV-12；模块 31 D6。v1 只做同机多客户端；跨机通过显式 import/reference，写进 release note，不写成已承诺能力。 |
| D7 | daemon 写通道、GUI 直连 daemon 作为数据面 | 桌面调研缺口 #11；旧版非目标保留。daemon 仍只读 GET/SSE/WS；所有写走 sidecar。 |
| D8 | 用 `/work` 文本命令或裸 `finish_work_verification` 完成任务 | 模块 31 §11.1；契约 R73。桌面只经 `work.command` 中 `acceptance.*` 的闭集值（不是顶层 `acceptance.*` 方法）；宿主不暴露裸 finish；代码里现有旁路见 `crates/kiana-rpc-print/src/rpc_mode.rs:333`、`:1501` 与 `crates/kiana-session/src/panel_commands.rs:284`。 |

### 替换（保留工程资产，换产品语义）

| # | 旧做法 → 新做法 | 理由与依据 |
|---|---|---|
| R1 | 「Work 列表 + 状态字段」→ 四层并列：L1 Run 终态、L2 `ReceiptStatus`、L3 `Verdict`+`GateOutcome`、L4 Work 结算 | 契约 §1.1 与 R1/R2；模块 31 D10。缺任一层显示「未产生」，不推定为通过；Work 面板不再出现单一「完成」。 |
| R2 | 「accept/reject 两键」→ 验收五动作（全部经 `work.command`）：`submit`/`prove`/`replan`/`close_or_reconcile`/`accept_unverified` | 模块 31 D10；契约 R65–R75 与 §2.5。`accept_unverified` 仅用户可发且二次确认；`tested_sha != accepted_sha` 必须显示。 |
| R3 | 「approve/deny 卡片」→ `approval.decide`（AllowOnce/AllowAlways(scope)/Reject(reason)）+ `decisionSeq` CAS + 过期态 | 模块 31 D9；契约 §2.6。编辑参数、撤销、FullAccess、等待、重启证明、自动审查、违规查看各自有界。 |
| R4 | 「轮询 Work 状态」→ `ForegroundSnapshot` + `ForegroundDelta` + `watermark_seq` | 模块 31 D6；契约 §4.5；模块 03 L360-369。`delta.from_seq` 必须等于本地 `last_seq`，否则重取快照，不做本地补洞。 |
| R5 | 「时间线只显示消息」→ 单时间线渲染 15 类对象的只读投影 | 模块 31 D3/D3.1；契约 §1。每类对象有唯一展示组件，密度用 prop 控制，禁止同一对象两套卡片。 |
| R6 | 「聊天里贴回执文本」→ 回执四段：结论 `ConclusionKind` + 证据定位 `EvidenceChip` + 适用版本 + 未知项 | 模块 31 D3；模块 15 D3；契约 R65。证据句柄四态 Available/Moved/Stale/Missing 显式。 |
| R7 | 「事实即文本」→ 事实三态 Current/Historical/Unknown + `needs_review` + 独立过期行指向受影响决策 | 模块 31 D3/D10；模块 13 D6；契约 R55–R58。Historical 只在显式请求时展示；Unknown 不冒充失败。 |
| R8 | 「通知只有内联状态」→ `AttentionKind` 8 类 + `DeliveryLevel` 四档 + 收件箱 + 通知三态 | 模块 31 D4；模块 27 D9；模块 04。收件箱 `read` 与 `ack` 分离；通知 Seen/Dismissed/Acted first-wins；外部渠道只 Open。 |
| R9 | 「快捷键沿 TUI 动作名」→ 桌面五层键位 global→work→approval→editor→terminal | 审计 §3.2；模块 31 D5。IME composition 期间不触发；`aria-modal` 打开时底层快捷键失效；⌘K 用服务端候选，⌘1..9 只用本地 recent。 |
| R10 | 「设置页直接读写文件」→ `SettingsManager` 单写者 + scope Global\|Project + 9 层 `ConfigLayerSource` 诊断 + fingerprint 冲突 | 模块 31 D13；WP01/S5–S8 已落地（`crates/kiana-config/src/settings/mod.rs:1162`、`:1348`、`layers.rs:70`）。GUI 只是编辑器，冲突时重载不覆盖。 |
| R11 | 「文件树直接读写」→ 工作区 jail + `expectedSha256` + temp/rename 原子替换 + 权限位 + 审计 | 旧 WP23 工程资产保留；`execution_policy.rs:456` OUTSIDE_WORKSPACE、`:471` PROTECTED_PATH；现有 `write.rs` 非原子，禁止复用。 |
| R12 | 「diff 只显示文本」→ 名称状态 + 统一 diff + 跳过原因 + 2MiB 上限 + `RestoreTransaction` 回滚 | 模块 31 D12；旧 WP14 资产保留。二进制、大文件、符号链接给出跳过原因而不是空白。 |
| R13 | 「PTY 只在前端」→ host 侧 `kiana-pty`（portable-pty 0.9.0），字节序/背压/清理，取消用 `CancellationToken` | 审计 §5；旧 WP23 非目标修正。前端 xterm.js 只渲染，不持有进程。 |
| R14 | 「updater 只装包」→ 签名校验、降级拒绝、安装失败回滚、kill switch、`latest.json` | 旧 WP23 资产保留并补负测。 |
| R15 | 「一条手工 E2E」→ 六层测试 + 三条 E2E 路径 + 可降级判定 | 模块 31 §12.2；审计 §3.4。tauri-driver/WebKitWebDriver 标 [未核实]，S1 spike 决定，不可用则协议回放 + 组件测试 + 手工清单。 |
| R16 | 「Sub-PM 树按 run 树显示」→ Sub-PM = depth 1 子 Work，节点标 `kind`（child Work vs child Run） | 00-OVERVIEW INV-07；模块 07 D6；模块 31 D3。`contract_id` 是唯一关联键，校验器拒绝双重表示。 |
| R17 | 「交接只有一句话」→ `HandoffPacket` 固定五段一分钟视图 | 模块 04 D6；模块 31 D3。 |
| R18 | 「记忆页」→ 记忆候选审批（人审、不静默写）+ 条目 list/search/delete | 模块 17；契约 §2.7。 |
| R19 | 「预算只在状态栏」→ 预算树 `effective_remaining` + alert/blocked + TopUp/AcceptPartial/Wait | 模块 11 D12；模块 31 D3。 |
| R20 | 「错误只有 toast」→ 结构化 `UiError {state, reason, message_key, message_args, doc_url, trace_id, retry_after_ms, suggested_action}` | 模块 31 D8；契约 §4.2。可选字段缺失不推断成功；`actions[]`/`severity` 只作客户端按 `message_key` 渲染的派生，不是协议字段。 |

### 新增（旧版完全没有或只是占位）

| # | 新增内容 | 依据 |
|---|---|---|
| A1 | `ForegroundSnapshot`/`ForegroundDelta` + 统一信封（`schema_version`/`kind`/`work_uid`/`contract_hash`/`revision`/`owner_epoch`/`seq`/`origin`/`ids[]`/`invalidates[]`/`evidence_refs[]`）+ 五类前台事件（逐字为 `focus_changed`/`entry_appended`/`inbox_added`/`inbox_read`/`receipt_status_changed`，不新增第六类） | 模块 03；契约 §4.1/§4.2；模块 31 §8.2；WP21 §6.5。 |
| A2 | 焦点模型 `FocusMarkerV2`/`FocusResolution`（None/Applied/Required/RepairRequired）+ `focus_epoch` CAS + `ReturnView` | 模块 03 D8；模块 31 D5/D8；契约 §1.2。 |
| A3 | 独立审批中心 `/approvals` + `ApprovalBinding` 16 字段 + 9 状态 | 模块 19；模块 31 D9；契约 R76–R83。 |
| A4 | 决策卡与计划/合同面板：`graph_rev`+`graph_hash` CAS、`ClarificationRequest`（1–3 问、2–4 选项、`default_action`）、force-accept `max_revisions=8` | 模块 06 D8/D16；模块 31 D3.2；契约 R13–R20。 |
| A5 | 收件箱 `/inbox` + `InboxItem`（read≠ack、`dedup_key`）+ ReturnView + 批量 ack | 模块 03 D8；模块 31 D8；契约 §1.2。 |
| A6 | 交接包五段一分钟视图（状态/严重度、摘要、待办、风险、下一步）+ 生成/接手/转交 | 模块 04 D6；模块 31 D3。 |
| A7 | 治理 Lens 只读子页：Profile、工作区、集成、记忆、恢复、审计、模型、连接器、调度、Portfolio；无读模型处显示「未接入」 | 模块 31 D3/§11.2 S4；契约 §4.4。 |
| A8 | 迷你窗 640×168（Alt+Space）+ 托盘（不含批准）+ 系统通知（Open-only） | 模块 31 D7；模块 27 D7；契约 R94。 |
| A9 | 同机多客户端：`SessionWriterLease`、焦点租约、审批首决定生效、ack 水位 | 模块 24；模块 31 D6；00-OVERVIEW INV-12。 |
| A10 | CompileReport 调试视图（仅元数据，不含正文） | 模块 12 D12；契约 R52；模块 31 D14。 |
| A11 | 记忆候选审批队列（`MemoryProposal` 人审，不静默写） | 模块 17；契约 §2.7。 |
| A12 | 预算动作：TopUpTemporary/Permanent、AcceptPartial、Wait；释放 reservation 在 WP21 无命令，v1 未接入（显示但不可点） | 模块 11 D12；契约 §2.4；WP21 §6.8。 |
| A13 | 事实过期与失效影响集视图（`InvalidationReport` → 受影响决策/回执） | 模块 13 D6；契约 R55–R58；模块 31 D10。 |
| A14 | 诊断导出与 `traceId` 贯穿；sidecar 日志脱敏轮转 | 模块 31 D8/D14。 |
| A15 | 深链 `kiana://` 五态 `LinkResolution`（Valid/Superseded/Expired/Forbidden/NotFound），只预选不切焦点 | 模块 27 D7；模块 31 D7；契约 R94。 |
| A16 | 桌面独立 workspace 与 cargo 门禁（根 workspace 无 tauri） | 审计 §5.1；工程硬约束。 |

### 不变（沿用旧版并保留的工程资产）

协议 v2 的 seq/replay/snapshot/resync 方向；host 进程模型与 sidecar 单写者；fs jail（`path_utils.rs:96-113`、`FileMutationQueue`、`ExecutionPolicy`）；checkpoint list/diff/restore 与 `RestoreTransaction`；`kiana-pty` 移植（portable-pty 0.9.0）；`SettingsManager` 单写者与 9 层配置来源；MCP CRUD（scope 仅 Global/Project）；updater 签名/回滚/`latest.json`；三平台发布流水线与 CI 门禁。以上在 v2 中只改产品呈现，不重写底层机制。

## 目标与范围

### 产品目标

桌面端不是「给 TUI 套一个壳」，而是 Kiana Work 模式的主前台。它必须同时满足四组权威拆分（00-OVERVIEW「一页结论」，模块 02/03/05/07/15/16）：

1. **会话 ≠ Work**：用户始终看到同一个助手的单一时间线；Work 是稳定身份、跨天、跨重启的账本对象。切换 Work 只切焦点与 Lens，不新建会话、不复制对话。
2. **决策 ≠ 执行**：PM 只做封闭动作集内的决策；桌面把决策呈现为可审计的 `DecisionCard`，把执行呈现为 Run/Worker/回执，二者不混为「聊天里的一句话」。
3. **事实 ≠ 对话/检索**：事实带来源、版本与三态；过期事实在时间线上显式出现，并指向受影响决策，不能悄悄消失。
4. **提交 ≠ 验收**：回执最多到 Submitted；桌面永远并列显示 Run/Receipt/Verdict+Gate/Work 四层；`Accepted` 是验收事实，不是 Work 终态；`UserAcceptedUnverified` 必须二次确认。

差异化的可证伪主张（00-OVERVIEW）：在同一模型、同一仓库快照、同一验收、同一权限与预算下，桌面端「目标→决策→派工→回执→三态验收」全链路应能在不打开 TUI 的情况下完成（模块 31 §12.1：≥90%）；若做不到，问题优先修交互与协议，而不是加面板。

### v1 交付范围（十二个工作项）

| 编号 | 工作项 | 关键结果 |
|---|---|---|
| W1 | 宿主与协议 v2 | `kiana-host` sidecar（根 workspace 第 33 成员，无 tauri）、stdio JSONL、握手/令牌/进程组/单写者、manifest 驱动的类型化命令白名单、稳定错误码、8MiB 分帧、`kiana-json` 字节稳定 |
| W2 | 前台快照与增量 | `ForegroundSnapshot`/`ForegroundDelta`、`watermark_seq`、缺口重取、五类事件（`focus_changed`/`entry_appended`/`inbox_added`/`inbox_read`/`receipt_status_changed`）、`host://status` 与断线恢复 |
| W3 | Work 读模型与四层状态 | Work 列表/详情/Run/图、15 类对象矩阵、四层并列与缺失态、Lens 八页 |
| W4 | Work 写操作与决策 | `work.command` 白名单（wire 名）、计划/合同 CAS、澄清、`run.pause`/`run.resume`、幂等键、held/unknown |
| W5 | 独立验收 | `work.command` 的 `acceptance.submit/prove/replan/close_or_reconcile/accept_unverified`、三态 + `GateOutcome`、TTL、`AcceptanceKey` 透传、禁止裸 finish |
| W6 | 审批中心 | 队列按 deadline 排序、16 字段绑定、9 态、`decisionSeq` CAS、批量只 Reject、默认 Deny、TTL 服务端绝对时间 |
| W7 | 收件箱、注意力、通知、焦点 | read≠ack、ReturnView、`AttentionKind`/`DeliveryLevel`、ack 三态、`focus.use` 租约、⌘K/⌘1..9、深链预选 |
| W8 | 高级对象 | 交接包五段、Sub-PM 树与 child Work/Run 标记、事实过期、记忆候选审批、预算动作、CompileReport、诊断导出 |
| W9 | 同机多端一致性 | 双客户端竞态、审批/验收单赢家、焦点租约、离线只读、重连不重放 |
| W10 | 工程能力 | checkpoint 列表/diff/恢复、fs jail 与原子写、文件树与 CodeMirror、PTY、设置页（MCP/记忆/扩展）、自动更新 |
| W11 | 桌面外壳 | 主窗单实例、迷你窗、托盘、系统通知（Open-only）、深链五态、per-window capability |
| W12 | 质量与发布 | a11y、i18n、性能预算、安全负测、三条 E2E、签名与回滚、文档与 CI |

### 明确不做（v1 非目标）

- 不做跨机同步、团队协作/RBAC、租户管理 UI；不做远程主机接入、移动端、浏览器版作为主形态（daemon 观察端保持只读）。
- 不做插件市场、扩展安装/卸载、声明式扩展 UI；MCP OAuth 不在本包（只做配置与重载）。
- 不做多客户端并发编辑同一文件、三方 merge、编辑器 LSP/补全语义/多光标；编辑器只做单文件读写 + 冲突检测 + 语法高亮 + diff 查看。
- 不做自动批准、审批自动降级、从系统通知或托盘直接批准；审批动作只在主窗内完成。
- 不做 Work 的自动创建、自动接受、自动关闭；PM 只能 submit，验收只能由 gate 写。
- 不重建模型预算/调度/事实图/验收门的核心算法；桌面只消费其读模型与命令面。
- 不做「把 TUI 组件搬进 WebView」；共享的是协议、view model 与语义，不是渲染实现。
- 不搬运参考项目的图标、截图、文案、字体资产；只抄结构与逻辑，文案自行撰写。

### 工程硬约束（不可协商，AC34 逐条核对）

1. 主程序单线程 `tokio::task::LocalSet`；宿主复用 `RpcServer`（`crates/kiana-rpc-print/src/rpc_mode.rs:623`）的 `new_current_thread` + `LocalSet` 循环，不另起第二个 JSONL 循环；`Rc`/`RefCell`/`spawn_local` 是设计使然。
2. 取消一律 `CancellationToken`，沿调用链显式传递；不用轮询或超时替代取消语义（终端 kill、审批等待、宿主关停同）。
3. 落盘/协议/模型 JSON 一律走 `kiana-json`（`stringify`、`format_js_number`、`sort_js_keys`）；禁止裸 `serde_json` 写协议流（现有 daemon 旁路 `crates/kiana-coding-agent/src/app.rs:2767` 属要修的例外）。
4. 不升级任何依赖版本；新增外部依赖必须精确 pin 并同步 `ARCHITECTURE.md` 附录 A。根 workspace 本包只新增一项外部 pin：`portable-pty 0.9.0`（仅 `kiana-pty` 使用）；`similar` 已 pin `3.2.1`，不升级、不重复登记。`tauri 2`、CodeMirror 6、xterm.js 属 `desktop/` 独立 workspace，登记在 `desktop/Cargo.toml`/`package.json`，不进根附录 A。
5. **tauri 依赖不进根 workspace**：`desktop/` 是独立 workspace；`desktop/src-tauri` 不作为根 `Cargo.toml` 的 member；根 workspace 只新增 `kiana-host`、`kiana-desktop-core`、`kiana-pty` 三个无 tauri 的 crate（32→35，见下节）。
6. 已落盘数据（checkpoint metadata、MCP、settings、session）变更必须版本化、可迁移、可回滚；未知版本 fail-closed。

### crate 落点与依赖预算（根 workspace 32 → 35）

WP22 已把 `kiana-host`、`kiana-desktop-core` 定为第 33/34 个成员；本包只再增 `kiana-pty`。最终成员数 **35**。三个新 crate 的职责、依赖与边界如下；S1 必须在 `ARCHITECTURE.md` §5 末尾新增「自研 crate（无 TS 源）」小节，按文件树与职责登记（不套用 §5 的 TS 文件映射规则），并在附录 A 增加三个 path 条目与 `portable-pty 0.9.0` 一项外部 pin、更新计数。

| # | crate | 职责（只做这些） | 直接依赖（新增边） | 明确不做 |
|---|---|---|---|---|
| 33 | `kiana-host` | sidecar 二进制：握手/令牌、stdin/stdout JSONL 与 8MiB 分帧、统一信封、manifest 白名单分发、生命周期/退避、租约与能力校验、`kiana-json` 输出 | `kiana-rpc-print`、`kiana-session-core`、`kiana-json`、`serde`、`serde_json`、tokio、tokio-util；工程命令适配层按 W10 引 `kiana-session`、`kiana-tools`、`kiana-sandbox`、`kiana-config`、`kiana-mcp`/`kiana-builtin-extensions`、`kiana-memory`、`kiana-pty`；全部为 workspace 已 pin 的既有依赖或本表已登记的 kiana-* | 不实现 fs/终端/设置/MCP/记忆/checkpoint 的算法或落盘；不引 tauri；不引 `portable-pty`（只有 `kiana-pty` 引）；不新增 workspace 之外的第三方依赖 |
| 34 | `kiana-desktop-core` | Send 客户端库：`HostLink`、sidecar 监管、协议类型/schema 校验、delta 应用、`UiError` 映射、幂等键生成 | `kiana-session-core`、`kiana-json`、`serde`、`serde_json`、`thiserror`、tokio | 不引 tauri；不渲染；不复制 `work_protocol` 类型；不持有权威状态 |
| 35 | `kiana-pty` | PTY 服务：`portable-pty 0.9.0` 封装、`create/input/resize/kill`、背压、`CancellationToken`、进程组清理 | `portable-pty =0.9.0`、`thiserror`、tokio、tokio-util、`tracing` | 不引 tauri；不做终端 UI（xterm.js 在 renderer）；不落完整输出，只审计元数据 |

- **极简边界**：`kiana-host` 的库代码只做协议、分发、生命周期与租约；工程方法实现在既有 crate 或 `kiana-pty`，`src/commands/*` 只做参数/窗口能力校验与转发。M31 `:935` 的「仅依赖 `kiana-rpc-print`/tokio」是 v0 只读骨架；v1 完整依赖以上表为准，S1 同步 M31 该行，避免把「极简协议宿主」误读成不能接工程命令。
- **PTY 复用边界**：`kiana-env/src/pty.rs` 已有 Unix PTY 实现，但它是 daemon 二进制内的私有模块（`crates/kiana-env/src/main.rs:79` 的 `mod pty;`，该 crate 无 lib target），非 Unix 平台返回 `ENOTSUP`（`pty.rs:46`），不能被桌面 host 以库方式复用；`kiana-pty` 需覆盖 Windows，故按 `portable-pty 0.9.0` 实现，不复制 `kiana-env` 的实现。进程组/清理语义可对照，但以 `kiana-pty` 的 `create/input/resize/kill` API 为准。
- **依赖白名单**：`kiana-host` 的 `Cargo.toml` 直接依赖只能来自上表；`cargo metadata` 断言其无 `tauri`、无 `portable-pty`、无上表之外的新第三方。`kiana-pty` 是唯一引 `portable-pty` 的 crate。脚本见 AC05/AC34。
- **工程能力归属**：checkpoint/diff 在 `kiana-session`，fs jail/原子写在 `kiana-tools`+`kiana-sandbox`，设置写者在 `kiana-config`，MCP 在 `kiana-mcp`/`kiana-builtin-extensions`，记忆在 `kiana-memory`；`kiana-host/src/commands/{fs,terminal,checkpoint,settings,mcp,memory}.rs` 只做协议→服务的薄适配与权限校验，W10 落点按此拆分。
- **拆分例外**：WP22 开放问题 5 若在 S0 把 `work_protocol` 拆成 `kiana-work-protocol`，成员数为 36；该决定须在 S0 记录并同步本表、`ARCHITECTURE.md` §5 与 AC05，本包默认不拆。
- **二进制目标**：本包至少新增 `kiana-host` 一个 bin；最终数以 `cargo metadata` 为准，不新增 daemon/CLI 入口。

## 依赖

### 计划链（硬顺序）

**WP21（控制面协议）→ WP15 / WP22（前台与桌面 MVP）→ WP23（本包）→ WP24（Work 产品化）。** WP23 不得在 WP21 冻结前另立协议；不得越过 WP22 的壳/宿主骨架先做业务面板；WP24 只能消费本包产出的命令面与 view model，不得反向改协议。

| 依赖 | 类型 | 本包需要它提供什么 | 缺失时的处置 |
|---|---|---|---|
| WP21 控制面协议 | 硬依赖 | 统一信封、`ForegroundSnapshot`/`Delta`、`seq`/watermark、`protocol/manifest.json` 的 `operations[]`（`operation_id → wire_command` + v1 状态）、错误码、`kiana-json` golden 规则 | S1 只实现最小 snapshot 子集并在 PR 显式登记 gap；不伪造字段，不前端拼凑；manifest 未登记的 wire 命令一律按未接入，不在客户端自造。 |
| ui-contract §2 操作目录 | 硬依赖 | 操作标签（作为 `operation_id` 文档锚点）与映射列 | §2 未增映射列前，本包「命令命名与 operation 映射」是唯一临时映射；S2 由 manifest 生成 fixture 后，经 WP21 把映射列回写契约，禁止客户端各自维护第二份。 |
| WP15 前台/对话与焦点 | 软依赖（仅参考） | TUI 交互与时间线呈现参考；`FocusMarkerV2`/`FocusResolution`/`ReturnView`/`InboxItem` 由模块 03/04 定义，wire 投影由 WP21 冻结 | 不阻塞协议与类型；按 WP21/模块 03/04 实现，缺读模型时显示「未接入」 |
| WP22 桌面 MVP | 硬依赖 | `desktop/`（Tauri 2 + React，独立 workspace）、`kiana-host` sidecar 骨架、stdio JSONL v1、审批卡片与启动/认证路径 | 若 WP22 目录命名不同（`apps/desktop` 等），本包路径整体映射，AC 编号与判定不变。 |
| WP24 Work 产品化 | 下游 | 消费本包 `work.command`/`detail.read`/`inbox.*`/`approval.decide`；不得改字段语义 | 本包先在协议中冻结命名，WP24 按此实施。 |

### 模块依赖（设计权威，非代码依赖）

| 模块 | 本包消费 | 不拥有（禁止在桌面重实现） |
|---|---|---|
| 01 目标契约 | 合同版本、`approved_hash`、变更影响集、ClarificationRequest | 合同的生成与判定 |
| 02 Work 账本 | `WorkHeaderV2`、lifecycle、submission_seq、`Accepted` 是验收事实 | Work 状态机与写者 |
| 03 对话/焦点 | 时间线投影、焦点、`ReturnView`、收件箱 | 时间线追加与去重 |
| 04 注意力 | `AttentionRequest`、claim TTL、handoff | 注意力分级判定 |
| 05 PM | `SituationPacket` S0–S6、10 动作、决策卡 | PM 决策本身 |
| 06 计划 | `PlanDocument`/`PlanGraph`、`graph_rev`/`graph_hash`、修订 diff | 计划版本写者 |
| 07 派工 | Sub-PM（depth 1 child Work）、`DelegationEnvelope`、`contract_id` | 派工准入与预算切片 |
| 10 调度 | occurrence/launch、`work.command{command:"run.pause"}`/`work.command{command:"run.resume"}`、4 栏并发显示 | 准入与租约 |
| 11 预算 | 预算树、`effective_remaining`、reserve 120s TTL、15% 验收预留 | 预算硬闸 |
| 12 上下文 | `CompileReport` 元数据、attestation 状态 | 编译路径 |
| 13 事实 | `FactVersion` 三态、失效影响集 | 事实账本 |
| 15 回执/证据 | 回执 12 字段、证据内容寻址、句柄四态 | 证据写入 |
| 16 验收 | `Verdict`、`GateOutcome`、`AcceptanceKey`、TTL、ReasonCode | 验收判定与写 Accepted |
| 17 记忆 | `MemoryProposal` 候选、条目作用域 | 抽取与准入 |
| 19 审批 | `ApprovalBinding` 16 字段、9 态、StandingGrant | 审批求值与执行 |
| 20 恢复 | `RecoveryReport`、死信、MarkExecuted 互斥 | 恢复动作执行 |
| 24 身份 | install principal、`WorkHeaderV2` 的 tenant/owner/visibility | 授权管线 |
| 27 通知 | `NotificationRecord`、ack、`LinkResolution` | 投递 |
| 30 TUI | 同一协议/同一 view model 的双端一致性基线 | TUI 渲染实现 |
| 31 桌面 | D1–D15 全部决策与 §7 组件树、§8 协议命令 | — |

### 代码落点与现状依赖

| 能力 | 现有代码 | 本包关系 |
|---|---|---|
| RPC 服务端与类型 | `crates/kiana-rpc-print/src/rpc_mode.rs:623`（`RpcServer`）、`:1207`（`handle_input_line`）、`:1268`（`handle_command`）；`rpc_types.rs:84`（`RpcCommandType` 33 变体）、`:159`（`ALL`）、`:262`（`RpcCommand`）、`:659`（`RpcSessionState`） | 复用 dispatch 结构；新增命令必须同步 `ALL`/`as_str`/`RpcCommand`/dispatch/`get_commands`/spec/tests |
| 事件流 | `event_feed.rs:44`（队列 4096）、`:48`（`MAX_AHEAD=1024`）、`:50`（15s 心跳）、`:244`（`EventFeed`）、`:356`（`publish`）、`:416`（`subscribe`） | 复用 seq/replay 思路；快照/增量是新层，不复用会话事件形状 |
| wire 投影 | `json_event.rs:135/153/244/259/270` | 强制共用；禁止 raw `serde_json` |
| Work 账本 | `crates/kiana-session/src/subagent/work_store.rs:741`（`WorkState`）、`:898`（`WorkLifecycle` 10 态）、`:980`（`WorkHeader`）；`work.rs:682`（`WorkStore` trait）、`:627`（`WorkEventKind`） | 读模型唯一数据源；`WorkLifecycle` 的 `Accepted` 须映射为验收事实而非终态 |
| Work API | `crates/kiana-session/src/agent_session/work_api.rs:9/64/77/93/115/153/357/460/497` | 写命令后端；`:115-141` 的裸 finish 不得暴露给客户端 |
| 面板命令 | `crates/kiana-session/src/panel_commands.rs:81`（`PANEL_COMMANDS`）、`:95-101`（`work` tui:false）、`:111`（用法）、`:143`（headless）、`:176`（execute_work） | 桌面不复用文本命令假设；另建类型化命令面 |
| 审批 | `crates/kiana-session/src/approval_broker.rs:145`（`ApprovalView`）、`:25-29`（custom entry）、`:218`（fold）；`session_admin.rs:87/100/116` | 数据模型可复用；9 态/CAS/TTL 需按模块 19 补齐 |
| 会话写者租约 | `crates/kiana-session-core/src/session_writer_lease.rs` | 跨进程单写者；第二进程 `Busy` |
| checkpoint | `crates/kiana-session/src/checkpoint/mod.rs:159`（metadata）、`:237`（Manager）、`:309`、`:346`、`:371`（restore）、`:942`（RestoreReport）、`:970`（RestoreTransaction）、`:1025`（RollbackReport） | 增加 list/diff/按路径恢复；无公开 diff 函数 |
| 文件与沙箱 | `crates/kiana-sandbox/src/execution_policy.rs:249/340/401/548`、`:456`/`:471`（错误码）；`path_utils.rs:96-113`；`crates/kiana-tools/src/read.rs:119/1154/1283/1336`、`ls.rs:106-113`、`truncate.rs:48`（50KB） | 复用 jail 语义；`write.rs:108-127` 非原子，禁止复用 |
| 设置 | `crates/kiana-config/src/settings/mod.rs:1162`、`:1348`、`:1373`、`:2770`、`:2783`；`layers.rs:70`（9 层） | 设置页唯一写者 |
| MCP/记忆 | `kiana-builtin-extensions/src/mcp/config.rs:99/111/566/607/676/708`；`kiana-memory/src/{config.rs,entry.rs,store.rs,service.rs}` | 设置页读写；不新增真源 |
| PTY 依赖 | `portable-pty 0.9.0`（参考 `reference_project/codex/codex-rs/Cargo.toml:468`） | 新 crate `kiana-pty`（第 35 成员）；`portable-pty 0.9.0` 为唯一新增外部 pin，仅该 crate 引用；`kiana-host` 不直接依赖；附录 A 登记 |

## 现状（证据，决定工期的不是 UI）

1. **没有桌面工程。** 仓库无 `desktop/`、无 Tauri 依赖、无 `kiana-host` crate；根 workspace 32 个 crate、5 个二进制目标；本包完成后 35 个成员（`kiana-host`、`kiana-desktop-core`、`kiana-pty`，见「crate 落点与依赖预算」）。桌面需从独立 workspace 与宿主 crate 开始（模块 31 §11.1）。
2. **事件是会话/Agent 中心的。** `WireEvent`（`event_feed.rs:234`）只有 `seq/channel/type/data`；`AgentSessionEvent`（`crates/kiana-session/src/agent_session/types.rs:154`）28 种全是 agent/message/tool/permission 语义；没有 work/approval/receipt/fact/budget/inbox/handoff/memory 事件。因此「实时 Work 面板」必须先有前台投影，不能靠解析聊天事件拼。
3. **work 命令面窄且不可发现。** `rpc_mode.rs:1392-1516` 只有 6 个 `work.*` 字符串分发命令（approvals/approve/deny/verify/accept/reject），不在 `RpcCommandType`、不在 spec、`get_commands`（`:1937`）不列；缺 list/create/get/runs/submit/close/fork/use/acceptance/budget/fact/inbox 等。新增命令必须同步 `ALL`/`as_str`/`RpcCommand`/dispatch/`get_commands`/spec/tests（宿主现状 §6.4、§8.5）。
4. **验收存在旁路。** `finish_work_verification` 可从 `rpc_mode.rs:333/:1501`、`panel_commands.rs:284` 直接写验收结果（实现 `work_api.rs:115-141`）。本包必须只暴露 gate 命令，并在宿主层拒绝该旁路（契约 R73、模块 31 §7.4）。
5. **审批只有会话内视图。** `ApprovalView`（`approval_broker.rs:145`）+ append-only custom entries（`:25-29`）+ `fold_approvals`（`:218`）；无跨客户端 `decisionSeq`、无 9 态、无审批中心所需的 Binding 字段。
6. **`/work` 是纯文本。** `PANEL_COMMANDS` 中 `work`、`restore` 均 `tui:false`（`panel_commands.rs:95-107`）；执行后把纯文本写聊天区。桌面需要独立命令面与入口。
7. **Work 生命周期与验收事实混在一起。** `WorkLifecycle`（`work_store.rs:898`）含 `Accepted`/`UserAcceptedUnverified` 等 10 态，`is_final` 把 `Accepted` 当终态；`WorkVerdict`（`subagent/verify.rs:88`）三态与 `WorkAcceptanceDecision`（`:110`）已存在。桌面必须按契约 R1/R2 把「验收事实」与「Work 结算」分层显示，不沿用 `is_final` 的单一「完成」。
8. **daemon 只读且事件投影分叉。** `daemon.rs:5-9` 只 GET；非 GET 405（`:147-149`）；`app.rs:2767` 用裸 `serde_json::to_value`，绕过 `to_json_event`/键序重排。桌面不接 daemon 写通道；daemon 投影统一是 AC02 的一部分。
9. **没有协议回放夹具、没有 Playwright/tauri-driver 配置、没有共享文案目录与 a11y 基线。** 测试金字塔与 i18n/a11y 必须从 S1 建，不能留到最后（模块 31 §12.2；审计 §3.3）。
10. **`render_core` 是实验层。** 只有乐观 pending-user 队列经 `KIANA_NEXT_RENDER_CORE` 接入；FrameWriter/TranscriptLedger/approval/modal 无生产调用点，不作为桌面依赖（宿主现状结论速览 #11）。

**结论。** 工作量主要在宿主协议、前台视图投影与双端一致性（S1–S5），UI 组件只消费 view model。任何「先做界面、后补协议」的顺序都会在写操作与验收处返工。

## 工作项

> 每项给出：目标、落点、不可让步的行为。AC 编号见「验收条件」。**命令名唯一权威是 WP21 `protocol/manifest.json` 的 `wire_command`**（`work.command` 的 `command` 值取闭集）；模块 31 §7.4 的 invoke 名只作用于渲染进程→Rust，不是 wire 名；模块 30/31 中出现的 `work.command(...)` 值（如 `contract.approve`）只作候选，WP21 登记后才算冻结。两者不一致时以 WP21 为准，并在 S2 修模块 31。

### 命令命名与 operation 映射（全工作项共用）

**规则（不可协商）**

1. `operation_id` 即契约 §2「操作」列的原标签，只作展示、文档锚点与 fixture 键；**不得**出现在 wire 请求、`method` 字段或客户端调用点。客户端源码引用 `operation_id` 的命中数必须为 0。
2. 唯一可引用的命令名是 WP21 manifest 的 `wire_command`；`work.command` 的 `command` 值只能取 WP21 §6.8 的封闭枚举。表外字符串、旧标签、模板拼接一律拒绝，不做别名。
3. 模块 31 §7.4 的 `work_command`/`approval_decide`/`inbox_read`/... 是 Tauri invoke 名，只在渲染进程→Rust 主进程内使用，不是 wire 名；Rust 侧负责翻译成 `wire_command`。
4. 映射以 `protocol/fixtures/operation_map.json` 入库（字段 `operation_id, wire_command, tauri_invoke, v1_status`），由 manifest 生成，禁止手改；WP21 未登记的命令不得进入 fixture。下表为便于阅读合并的行，fixture 必须按单个 `operation_id` 拆开，不得使用合并标签。客户端 AC11 断言其引用的 wire 命令集合与 fixture 中 `v1_status=in` 的集合相等。
5. 状态码只有三个：`in` = v1 接入；`out` = v1 未接入（不渲染可点按钮，误调返回 `E_NOT_IMPLEMENTED`，不得伪造成功）；`na` = v1 不适用（无入口、无命令，不调用）。
6. WP22 v0 的旧名（`acceptance.accept`、`acceptance.reject`、`run.set_control`、`memory_candidate.approve` 等）由 S2 折算到本表，**不进入 v1 代码**；旧名在 wire 上返回 `E_DEPRECATED_METHOD` + `replaced_by`。

**S2 门禁（WP21 维护者执行；本包只登记，不另造 manifest）**

- `contract.approve`、`contract.clarify` 当前不在 WP21 v2 的 `work.command` 闭集：本包按 `out` 登记；若 WP21 后续登记，再按门禁置 `in`，不得由客户端自造。
- 发布 `operations[]` 全量映射（每条含 `operation_id`、`wire_command`、`tauri_invoke`、`v1_status`、`scope`；至少覆盖下表 `in` 行），并给契约 §2 增加 `wire_command` 列；`operation_id` 与 `v1_status` 只用于映射/展示，不成为调用名。
- 以 `scope:"host"` 登记 W10 工程方法（`checkpoint.*`、`fs.*`、`terminal.*`、`mcp.*`、`memory.*`；`host.*` 归 Tauri IPC 监管，不登记 wire）；登记前这些命令一律 `E_NOT_IMPLEMENTED`。
- 只增方法、不改信封时不升 `schema_version`；凡改事件或信封字段，按 WP21 §6.13 升版。S2 门禁未过，S7/S13/S14 不得开工。

**A. 契约 §2 操作 → wire 命令**

| operation_id（契约 §2 标签） | wire_command（WP21） | Tauri invoke（M31） | v1 状态 | 说明 |
|---|---|---|---|---|
| 切换焦点 `/work use` | `focus.use` | `focus_use` | `in` | `expected_focus_epoch`；失败返回当前 owner |
| 清除焦点 `/work clear` | `focus.release` | — | `in` | 切换 Work/关窗时自动发，无独立按钮 |
| 创建 Work | — | — | `na` | v1 只打开已有 Work；新建走 WP24 |
| 收件箱读/ack | `inbox.read` / `inbox.ack` | `inbox_read` / `inbox_ack` | `in` | 读≠ack；`dedup_key` 去重 |
| 认领注意力 | `attention.claim` | `attention_claim` | `in` | claim 60s、心跳 20s |
| 回答注意力 | `attention.response` | `attention_response` | `in` | 过期 `E_STALE_CLAIM` |
| 稍后/静默 | `attention.timeout` | — | `out` | v1 不渲染；服务端默认动作兜底 |
| 转交 | — | — | `out` | 只读 `handoff.get`；写无 WP21 命令，按钮不渲染 |
| 回答澄清 | `work.command{command:"contract.clarify"}` | `work_command` | `out` | WP21 未登记；登记前不渲染按钮 |
| 批准合同 | `work.command{command:"contract.approve"}` | `work_command` | `out` | WP21 未登记；登记前不渲染按钮 |
| 发起变更 | — | — | `out` | v1 不做合同变更；WP24 |
| 批准计划 | `work.command{command:"plan.approve"}` | `work_command` | `in` | 带 `expected_graph_rev`+`graph_hash` |
| 拒绝计划 | `work.command{command:"plan.reject"}` | `work_command` | `in` | 记录原因 |
| 改目标 | `work.command{command:"plan.change_goal"}` | `work_command` | `in` | 新修订+重审批 |
| force-accept | `work.command{command:"plan.force_accept"}` | `work_command` | `in` | `max_revisions=8` |
| 子计划下钻/查看修订 diff | `detail.read`（`kind=plan_diff`） | `detail_read` | `in` | 只读，不推进水位 |
| pause/resume | `work.command{command:"run.pause"}` / `work.command{command:"run.resume"}` | `work_command` | `in` | 均只在安全点生效；工具执行中按钮置灰、不发送 |
| run_now | — | — | `na` | 桌面 v1 无调度入口 |
| accept/abandon（调度 occurrence） | — | — | `na` | 无 occurrence 视图 |
| Unknown 对账 | — | — | `out` | 恢复页只读；写未接入 |
| 提交验收 | `work.command{command:"acceptance.submit"}` | `work_command` | `in` | 禁止裸 `finish_work_verification` |
| 证明/补充证据 | `work.command{command:"acceptance.prove"}` | `work_command` | `in` | 只读验证，不改 verdict |
| 重规划 | `work.command{command:"acceptance.replan"}` | `work_command` | `in` | 需审批 |
| 关闭/人工对账 | `work.command{command:"acceptance.close_or_reconcile"}` | `work_command` | `in` | 三个命名空间分别入口 |
| 用户接受未验证 | `work.command{command:"acceptance.accept_unverified"}` | `work_command` | `in` | 仅用户+二次确认 |
| 证据导出/GC/读取 | `detail.read`（`kind=evidence`） | `detail_read` / `evidence_open` | 读 `in`；导出/GC `out` | 写无 WP21 命令 |
| TopUpTemporary/Permanent | `work.command{command:"budget.topup_temporary"}` / `work.command{command:"budget.topup_permanent"}` | `work_command` | `in` | 需确认 |
| AcceptPartial | `work.command{command:"budget.accept_partial"}` | `work_command` | `in` | 明示将导致 Unverified |
| Wait | `work.command{command:"budget.wait"}` | `work_command` | `in` | 稍后重试 |
| 取消 reservation | — | — | `out` | WP21 无命令 |
| context_expand | `work.command{command:"context.expand"}` | `work_command` | `out` | v1 只读 CompileReport |
| 重新编译上下文 | `work.command{command:"context.recompile"}` | `work_command` | `out` | v1 不提供 |
| 事实纠正/标记 | `work.command{command:"fact.correct"}` | `work_command` | `out` | v1 只读三态；按钮不渲染 |
| FactGrant 授予/撤销 | — | — | `out` | WP21 无 `fact.grant` |
| 候选审核（事实） | — | — | `out` | 事实候选不在 v1 |
| 提案批准（记忆） | `work.command{command:"memory.candidate.promote"}` | `work_command` | `in` | 人审，不静默写 |
| suppress 候选（记忆） | `work.command{command:"memory.candidate.discard"}` | `work_command` | `in` | 人审 |
| Annotate/ForceReRead/记忆 grant | — | — | `out` | WP21 无命令 |
| approve/deny | `approval.decide` | `approval_decide` | `in` | `decision_seq` CAS；首决定生效 |
| remember | `approval.decide`（`decision:"allow_always"`） | `approval_decide` | `in` | 成功后生成 StandingGrant |
| revoke grant | `approval.revoke_grant` | — | `out` | wire 有；M31 §7.4 无 invoke，v1 不显示 |
| edit args | — | — | `out` | 改参即失效；WP21 无命令 |
| wait | — | — | `na` | 本地等待显示，不发命令 |
| restart | — | — | `out` | 恢复九动作 v1 只读 |
| 应用恢复建议/MarkExecuted/Abandon/Restore/Replay/ClearDeadLetter | — | — | `out` | 恢复页只读；写未接入 |
| 出网审批/降密 | — | — | `out` | 审批中心 v1 只处理 `ApprovalRequest`；egress 未接入 |
| workspace bind/lease/merge/re-probe | — | — | `out` | 治理页显示「未接入」 |
| portfolio 查看/写 | `portfolio.list`（只读） | — | `out` | WP21 有读方法；M31 §7.4 无 invoke，v1 显示「未接入」 |
| connector install/reauth/approve/disconnect/revoke/reconcile | — | — | `out` | 治理页只读「未接入」 |
| 通知 ack Seen/Dismissed/Acted | `notify.ack` | `notify_ack` | `in` | first-wins；三值不互推 |

> 批量拒绝是 UI 组合动作，不是契约 §2 的单行操作：wire 固定 `approval.decide_batch`（WP21 §6.9），Tauri `approval_decide_batch`（S9 补 M31 §7.4），不进入 `operation_map`（该 fixture 只收 §2 `operation_id`），由 AC14 单独断言。

**B. 宿主工程方法（不属于契约 §2；S2 登记前按 `out`）**

| 能力 | wire_command（S2 提议，登记后冻结） | Tauri invoke | v1 状态 | 说明 |
|---|---|---|---|---|
| checkpoint 列表/diff/恢复 | `checkpoint.list` / `checkpoint.diff` / `checkpoint.restore` | `checkpoint_list` / `checkpoint_diff` / `checkpoint_restore` | `out` | WP21 v3 无；S2 `scope:"host"` 登记后转 `in` |
| 文件 list/read/write | `fs.list` / `fs.read` / `fs.write` | `fs_list` / `fs_read` / `fs_write` | `out` | 同上；jail 校验在 host 适配层 |
| 终端 create/input/resize/kill | `terminal.create` / `terminal.input` / `terminal.resize` / `terminal.kill` | `terminal_create` / `terminal_input` / `terminal_resize` / `terminal_kill` | `out` | 同上 |
| 设置读取/写入 | `config.get`（读）/ `config.set`（写） | `settings_describe` / `settings_apply` | `in` | WP21 已有；M31 §7.4 需补两个 invoke（S14） |
| MCP CRUD/reload | `mcp.list` / `mcp.create` / `mcp.update` / `mcp.delete` / `mcp.reload` | `mcp_list` / `mcp_create` / `mcp_update` / `mcp_delete` / `mcp_reload` | `out` | S2 登记后转 `in` |
| 记忆候选 list/审批 | `memory_candidates.list`（读）/ `work.command{memory.candidate.promote|discard}`（写） | `memory_candidates_list` / `memory_candidate_promote` / `memory_candidate_discard` | `out` | v3 无 `memory.list/search/delete`；S2 登记后转 `in` |
| 宿主状态/重启/日志/schema | —（Tauri IPC，非 wire 方法） | `host_status` / `host_restart` / `logs_tail` / `schema_get` | `in` | 主进程监管能力，不经 manifest/协议分发；不向宿主发 wire 命令 |

### W1 宿主与协议 v2

**目标**：交付 `kiana-host` sidecar（根 workspace 第 33 个成员，职责与依赖见「crate 落点与依赖预算」；协议宿主，工程命令只做薄适配）、`kiana-desktop-core`（第 34 个成员，Send 客户端库）与 `desktop/`（独立 workspace，Tauri 2 + React）。

**落点**：`crates/kiana-host/`（新，第 33）、`crates/kiana-desktop-core/`（新，第 34，WP22 骨架）、`desktop/`（新）、`crates/kiana-rpc-print/src/protocol_v2.rs`（新）、`rpc_types.rs`、`rpc_mode.rs`。

**行为**：
- 首行握手：`hello {protocol{min,max}, protocol_schema{min,max}, client{purpose, locale}, features[], token}`；`min > 3` → `E_PROTOCOL_VERSION` + `data{supported{min:3,max:3}}` 并在关闭前回一行可解析错误；缺 `protocol_schema` 或 `max < 3` → legacy 投影。
- 令牌每启动随机 32 字节，只经 stdin/继承环境变量传递；不进 argv、不进 renderer、不进 URL、不进日志。
- 进程组（Unix `setsid`，Windows Job Object + `CREATE_NO_WINDOW`）；正常退出发 `shutdown`，5s 未退终止整组；stderr 脱敏后轮转 8MiB×3。
- 复用 `RpcServer` 的 `new_current_thread` + `LocalSet`；关闭用 `CancellationToken`；同一会话文件由 `SessionWriterLease` 独占，第二进程 `Busy` 且零字节写入。
- 封闭命令白名单 + WP21 稳定错误码：`E_METHOD_NOT_FOUND`/`E_INVALID_PARAMS`/`E_CAPABILITY_DENIED`/`E_LINE_TOO_LONG`/`E_PROTOCOL_VERSION`/`E_CONFLICT`；`expired`/`read_only`/`not_writable`/`internal` 只作 `reason` 或日志分类，不新增协议码；单行 >8MiB 拒绝但连接保持。
- 所有协议行经 `kiana-json`；golden JSONL 固定 sha256；Rust 与 TS 用同一 fixture。
- 命令名只从 `protocol/manifest.json` 的 `operations[]` 读取：`operation_id` 仅作展示/文档锚点，`wire_command` 才是分发键；收到 `operation_id`、旧标签或表外字符串返回 `E_METHOD_NOT_FOUND`（旧名返回 `E_DEPRECATED_METHOD` + `replaced_by`），不猜、不做别名。
- manifest 未登记的命令（含 W10 的工程方法）在宿主返回 `E_NOT_IMPLEMENTED`，UI 显示「未接入」；S2 门禁通过后才能置 `in`。

### W2 前台快照、增量与四层状态

**目标**：客户端只靠 snapshot/delta 重建前台；没有本地补洞与本地权威。

**落点**：`crates/kiana-session-core` 的共享视图类型（唯一一次定义）、`crates/kiana-rpc-print/src/protocol_v2.rs`、`desktop/src/store/*`。

**行为**：
- `foreground.snapshot {schema_version, session_id, watermark_seq, focus, candidates, inbox_counts, work_views, incomplete}`；`focus` 是必填 `FocusResolution` 对象，无焦点用 `{"resolution":"none"}`（不得为 null）；`work_views` 的元素唯一类型是 `WorkForegroundView`（11 字段）；`ForegroundDelta {from_seq, to_seq, events[]}`；事件固定五类，逐字为 `focus_changed`、`entry_appended`、`inbox_added`、`inbox_read`、`receipt_status_changed`。审批、验收、事实的状态变化不是事件类型：经 `entry_appended` 引用 + 按需 `detail.read` 获取，不新增第六类；快照里的 approval/attention 字段只是只读投影。
- `delta.from_seq == last_seq` 才应用；缺口或 >500 事件或 >1MiB 时重取 snapshot，不本地补齐；未知 `kind` 忽略但前进 watermark；重复 seq 幂等丢弃。
- 四层状态由前端 selector 组合，不新增「完成」枚举：Run 终态（Success/Failed/TimedOut/Cancelled/Interrupted）、`ReceiptStatus`（Completed/Partial/Failed/Cancelled/Interrupted）、`Verdict`（Passed/Failed/Unverified）+`GateOutcome`（Accept/Reject/StaySubmitted/Superseded/NeedsManualReconciliation）、Work 结算；缺层显示「未产生」。
- 视图模型是只读投影（UI 内部聚合，不序列化）：`WorkbenchView {schema_version, as_of_seq, header, run_terminal, focus, timeline, acceptance, budget, pending}`；不新增权威字段。

### W3 Work 读模型与对象矩阵

**目标**：15 类高频对象在桌面均有唯一展示与入口；无后端的按钮不显示。

**落点**：`desktop/src/features/workbench/*`、`desktop/src/features/lens/*`、`detail.read` 白名单（wire）与 `detail_read`（Tauri invoke）。

**行为**：
- 15 类对象（模块 31 D3）：四层完成状态（组合投影）、PM 决策 `DecisionNode`、回执 `Receipt`、证据 `EvidenceManifest`、事实 `FactVersion`、验收 `Verdict/GateOutcome`、收件箱 `InboxItem`、`ReturnView`、交接包 `HandoffPacket`、审批卡 `ApprovalRequest`、记忆（候选 + `MemoryEntryV2`）、预算 `BudgetSnapshot`、上下文 `CompileReport`、Sub-PM 树、通知 `NotificationRecord`。
- D3.1 矩阵每行必须有「入口」或「未接入」登记；矩阵脚本从契约 §1 抽对象名比对，缺行即失败；存在无来源的可点按钮即失败。
- Lens 八页：Overview、Plan/Contract、Workers、Receipts、Facts/Context、Budget、Governance（只读子页）、Debug。
- 详情读取（wire `detail.read`，Tauri invoke `detail_read`）只回填对应实体，不推进 `last_seq`/watermark，不触发「已同步到」文案。

### W4 Work 写操作与决策

**目标**：所有写经 `work.command` 白名单；幂等、CAS、可见冲突。

**落点**：`crates/kiana-host/src/commands/work.rs`、`desktop/src/features/workbench/PlanContractPanel.tsx`、`desktop/src/protocol/*`。

**行为**：
- 前端写路径：invoke → Rust 校验窗口 label/参数/幂等键 → 补 `idempotency_key` → JSONL → 宿主 `accepted` → `pending=held` → delta `committed/failed`；2s 无响应显示 `unknown`，同 key 可重试或等待对账，**不自动重发**。
- `work.command` 的 v1 白名单严格取 WP21 闭集子集，wire 写法一律 `work.command{command:"<值>"}`：`plan.approve`/`plan.reject`/`plan.change_goal`/`plan.force_accept`（带 `expected_graph_rev`+`graph_hash`）、`run.pause`/`run.resume`、`acceptance.submit`/`acceptance.prove`/`acceptance.replan`/`acceptance.close_or_reconcile`/`acceptance.accept_unverified`、`budget.topup_temporary`/`budget.topup_permanent`/`budget.accept_partial`/`budget.wait`、`memory.candidate.promote`/`memory.candidate.discard`。其余闭集值（`run.cancel`/`run.steer`、`context.*`、`fact.correct`、`work.*`、`review.*`）v1 不暴露；闭集外的标签（`set_run_control`、`run_now`、`contract.approve`、`contract.clarify`、`memory proposal approve` 等）不发送、不匹配、不做别名。白名单外一律 `E_CAPABILITY_DENIED`；旧名返回 `E_DEPRECATED_METHOD` + `replaced_by`。
- 澄清：`ClarificationRequest` 1–3 问、每题 2–4 选项、`default_action` 必须可见；不得自动选默认。
- `conflict` 返回 `current`（当前 revision/graph/status），失败端不覆盖、不重试抢锁；`force-accept` 超过 `max_revisions=8` 只返回「当前合法修订 + degraded」，不执行未审批高风险变更。
- 验收写只经 `work.command` 的 `acceptance.*` 闭集值；读用 `acceptance.get`/`detail.read`；宿主不提供 `finish_work_verification` 命令；代码检索无桌面/host 调用点。

### W5 独立验收与三态呈现

**目标**：验收是独立对象，不是聊天里的「完成」；`Accepted` 是事实，不是 Work 终态。

**落点**：`desktop/src/features/workbench/AcceptanceBar.tsx`、`AcceptanceDetail.tsx`、`crates/kiana-host/src/commands/acceptance.rs`。

**行为**：
- 验收面板永不折叠成「完成」；`Verdict` 三值、`GateOutcome` 五值同时显示；`Unverified` 不得渲染为「通过」。
- 五动作（全部经 `work.command`）：提交（`command:"acceptance.submit"`）、补充证据（`command:"acceptance.prove"`）、重规划（`command:"acceptance.replan"`，需审批）、关闭/人工对账（`command:"acceptance.close_or_reconcile"`，需确认）、用户接受未验证（`command:"acceptance.accept_unverified"`，仅用户、二次确认、记录 user + 时间 + 原因）。
- `AcceptanceKey` 原样携带（标准/产物/测试源/环境/revision）；`tested_sha != accepted_sha` 显示为警示；TTL（7d/24h/72h 按模块 16）到期显示过期且无动作按钮。
- `NeedsManualReconciliation` 三个命名空间分别显示：Work 需人工对账、验收需人工对账、副作用需人工对账；禁止一个「对账」按钮处理全部（契约 M9）。
- `UserAcceptedUnverified` 在 Work 头部与验收区同时标注；不得进入 gate PASS 统计。

### W6 审批中心

**目标**：跨 Work/Run 的统一审批队列；默认拒绝；首决定生效。

**落点**：`desktop/src/features/approvals/*`、`crates/kiana-host/src/commands/approval.rs`。

**行为**：
- 队列按 `deadline_at` 升序；默认焦点在 Deny；卡片显示 16 字段绑定的可读子集（tool、目标命令/路径/URL、cwd、`decisionReason`、`alwaysScopes`、`dangerous`、`expiresAt`、work/run、profile、permissionMode、argsDigest、policyVersion）。
- 三选择：AllowOnce、AllowAlways(scope ∈ Session/Local/Project)、Reject(reason)；`decisionSeq` CAS，首决定生效，迟到返回 `E_CONFLICT{current}`，UI 明确显示「已被其他窗口处理/已过期」。
- TTL 10 分钟以服务端绝对时间校正；客户端倒计时只作显示；暂停/恢复 Work 分别走 `work.command{command:"run.pause"}` / `work.command{command:"run.resume"}`，不写成审批决定，且只在安全点生效。
- 批量只允许 Reject；经 `approval.decide_batch`（Tauri `approval_decide_batch`，M31 §7.4 在 S9 补登记；未登记前批量入口不渲染，可逐条拒绝），逐项展示结果与冲突，不允许批量 Allow。
- 审批请求 ≠ 验收：两块区域在 DOM 上独立，按钮不互推；审批通过不产生任何 Verdict/Gate。
- 危险操作（不可逆、涉密、FullAccess）强确认；`args` 只在 UI 显示，不写日志/不进 transcript/不进 telemetry。

### W7 收件箱、注意力、通知与焦点

**目标**：打断可预期；离开后能 60 秒内接回。

**落点**：`desktop/src/features/inbox/*`、`desktop/src/features/titlebar/*`、`crates/kiana-host/src/commands/{inbox,focus,attention,notify}.rs`。

**行为**：
- 收件箱 `InboxItem` 四类（Receipt/Failure/NeedsUser/Approval）；`inbox.read` 与 `inbox.ack` 分离（ack 不改变 read），ack 幂等（`dedup_key`）；未读只由 `inbox.read` 消除，本地忽略只存 prefs 不写回。
- `AttentionKind` 8 类、`AskClass` 7 类、`DeliveryLevel` Passive/Inbox/Active/Immediate；每客户端 ≤6 次/小时，每 Work ≥90s，blocking 审批不受节流；进度合并 30s/5min 且 ≤20 条。
- 通知 ack 三值 Seen/Dismissed/Acted first-wins，wire 为 `notify.ack`；外部渠道只允许 Open 到应用，深链只预选不切焦点；通知失败不阻塞 Work、不改状态。
- 焦点：`focus.use` 带 `expected_focus_epoch`，失败返回当前 owner；租约 TTL 10 分钟、60s 续期；`RepairRequired` 先修复不自动切；子 Work 永不进入候选。
- ⌘K 用服务端候选（可搜全部可切 Work）；⌘1..9 只用本地 `recent_focus`；`ReturnView` 首屏 p95 ≤1s。
- 认领注意力：`attention.claim` TTL 60s、心跳 20s；回答走 `attention.response`；过期可重认领；旧 epoch 返回 `E_STALE_CLAIM`；冲突回答拒绝。

### W8 高级对象：交接、Sub-PM、事实、记忆候选、预算、CompileReport

**目标**：把 Work 模式里最容易「看不见」的治理对象变成可读面。

**落点**：`desktop/src/features/lens/{Workers,FactsContext,Budget,Debug}.tsx`、`desktop/src/features/inbox/HandoffPanel.tsx`、`crates/kiana-host/src/commands/{handoff,memory,budget}.rs`。

**行为**：
- 交接包固定五段一分钟视图（状态/严重度、摘要、待办、风险、下一步），其余字段（done/not_done/unknowns/evidence/assumptions/do_nothing/source_version）可展开；v1 只读 `handoff.get`，生成/接手/转交无 WP21 命令，按钮不渲染（列表态仍显示 owner 与来源）。
- Sub-PM：depth 1 子 Work，节点标 `kind`（child Work vs child Run）；`contract_id` 唯一关联；子 Work 最高 Submitted；计划深度/派工数/同 Work Worker 数/调度并发四栏分列显示并标来源，不拼成单一「最大并行」。
- 事实：三态与 `needs_review`；过期事实在时间线独立行并指向受影响决策/回执；Historical 仅显式请求；Unknown 显式；v1 只读，`fact.correct`/`fact.grant` 未接入。
- 记忆候选：只显示候选与来源；v1 只接入批准（`work.command{command:"memory.candidate.promote"}`）与压制（`work.command{command:"memory.candidate.discard"}`）；Annotate/ForceReRead/grant 无 WP21 命令，按钮不渲染；列表/搜索/删除按 scope（工程方法见 W10）。
- 预算：树状祖先硬顶、`effective_remaining`、alert（0.5/0.8）、blocked；动作 `work.command{command:"budget.topup_temporary"}`/`"budget.topup_permanent"`（确认）、`"budget.accept_partial"`（明确导致 Unverified）、`"budget.wait"`；释放 reservation 无 WP21 命令，v1 未接入；不伪造「注意力预算」。
- CompileReport：只显示元数据（slots、掩码/裁剪计数、attestation 结果、版本号），不显示正文；缺少读模型显示「未接入」。

### W9 同机多端一致性与离线

**目标**：桌面与 TUI 可同时打开，不互相覆盖；断线不产生静默写。

**落点**：`crates/kiana-host/src/lifecycle.rs`、`desktop/src/store/connection.ts`、`desktop/src/features/connection/*`。

**行为**：
- 同一会话文件单写者（`SessionWriterLease`）；第二个写进程得到 `Busy` 并显示「该会话已被另一进程打开」，不回退第二套写路径；只读 attach 允许。
- 焦点租约、审批 `decisionSeq`、验收 CAS：并发只有单赢家，失败端显示 `current`。
- 离线：只读 banner「只读，最后同步 seq=N」；不排队写、不重放本地写；TTL 倒计时用服务端绝对时间；恢复后重取 snapshot 并标记「已重新同步」。
- 宿主崩溃：`Starting → Ready → Degraded → Restarting → Failed`；退避 250/500/1000ms ×3；重启后客户端只重取 snapshot，重发未决审批请求，不重放已决。
- 跨机：v1 不支持共享可写目录；导入/引用是显式操作；release note 声明边界（00-OVERVIEW INV-12）。

### W10 工程能力：checkpoint、文件、终端、设置、更新

**目标**：保留旧版最有价值的工程资产，按新前台重接。

**落点**：`crates/kiana-session/src/checkpoint/diff.rs`（新，list/diff 实现）、`crates/kiana-tools/src/fs_service.rs`（新，jail/原子写；语义仍用 `kiana-sandbox`）、`crates/kiana-pty/*`（新，第 35）、`crates/kiana-config/src/settings/*`（既有，唯一写者）、`crates/kiana-mcp`/`kiana-builtin-extensions`/`kiana-memory`（既有服务）、`crates/kiana-host/src/commands/{fs,terminal,checkpoint,settings,mcp,memory}.rs`（薄适配，只校验与转发）、`desktop/src/features/{files,terminal,settings}/*`、`desktop/src-tauri/src/{updater,update_policy}.rs`。

**行为**：
- checkpoint：`checkpoint.list`（私用 ref 历史）、`checkpoint.diff`（名称状态 + 统一 diff + 二进制/大文件/符号链接跳过原因；>2MiB 只给摘要）、`checkpoint.restore`（按路径或全部，默认跳过用户改动，`RestoreTransaction` 失败回滚，旧 metadata 可读）。
- 文件：`fs.list`/`fs.read`/`fs.write` 全程 jail；`expectedSha256` 冲突不覆盖本地缓冲；temp+rename 原子替换、保留权限位、入审计；文件树 10k 节点虚拟化；外部变更 watcher 只作失效提示，事件不权威。
- 编辑器：CodeMirror 6，默认只读、显式开启写；冲突横幅、diff 查看、语法高亮；不做 LSP/补全。
- PTY：host 侧 `kiana-pty`（portable-pty 0.9.0）；`terminal.create/input/resize/kill`；字节序与背压（10MB 随机流 sha256 一致）；kill/退出/崩溃无孤儿；`CancellationToken`；cwd 与权限门禁；只审计元数据不落完整输出。
- 设置：唯一写者 `SettingsManager`；scope Global|Project；来源/锁定/fingerprint/外部修改诊断；MCP CRUD/reload/校验（scope 仅 Global/Project）；记忆 list/search/delete；扩展启用/禁用；不新增配置真源。
- 更新：stable/beta 通道、签名校验失败拒绝、降级拒绝、安装失败回滚、kill switch、`latest.json` 校验；Linux 自更新范围按「开放问题 3」决定。
- 工程方法命名：`checkpoint.*`、`fs.*`、`terminal.*`、`mcp.*`、`memory.*`、`host.*` 不属于契约 §2，也不在 WP21 v3 现有方法表；S2 必须以 `scope:"host"` 登记（名字见映射表 B），登记前一律 `E_NOT_IMPLEMENTED`、UI 显示「未接入」。不得把它们塞进 `work.command` 或 `detail.read` 的 kind。设置读写用 WP21 已有的 `config.get`/`config.set`，不另造命令。

### W11 桌面外壳：窗口、迷你窗、托盘、深链

**目标**：桌面级生命周期正确；关窗不杀任务；迷你窗不持有连接。

**落点**：`desktop/src-tauri/src/{main,windows,tray,deep_link,capabilities}.rs`、`desktop/src/features/mini/*`。

**行为**：
- 主窗单实例；第二进程把 argv 交给首实例后退出；关闭按偏好隐藏或退出；托盘显示运行中 Work/后台任务数与收件箱计数，**不含批准动作**。
- 迷你窗 640×168（Alt+Space），无独立连接，转发到主进程；目标 Work 只读；主进程不可用时显示「未发送」并保留草稿；转发带 `idempotency_key`。
- 系统通知只 Open（不批准、不拒绝）；Open 只预选；失败不阻塞。
- 深链 `kiana://w/{uid}/r/{run_id}?...` 五态解析；Forbidden 不泄露标题/内容/存在性；外部 HTTPS 只读 ≤10min 且审批只在应用内完成。
- 每窗口独立 capability：`mini` 不能调 `approval_decide`/`work_command`，也不能调 fs/terminal/settings/mcp/memory 工程方法；`settings` 只有最小窗口与 store，且只能调设置读写。

### W12 质量与发布

**目标**：把 a11y/i18n/性能/安全/测试当成契约，不是收尾。

**落点**：`desktop/src/i18n/*`、`desktop/src/a11y/*`、`desktop/e2e/*`、`desktop/src-tauri/tests/*`、`.github/workflows/desktop-release.yml`、`docs/guide/desktop*.md`。

**行为**：
- a11y：`alertdialog` + `aria-modal`、焦点陷阱、live region 分级（assertive 仅 Immediate/blocking）、非颜色唯一、200% 缩放、键盘完成核心任务；axe-core 0 critical；手工 NVDA/Orca/VoiceOver 清单。
- i18n：locale 解析 config>env>system>en；zh 变体归一；协议只传 `message_key`+`message_args`，不传句子；伪本地化 +30%；缺键回退无空白；原子切换不重排关键布局。
- 性能：预算见 AC31；参考机夜间任务保留趋势，不在低配共享 CI 硬判。
- 安全：CSP、per-window capability 负测、token 不进 renderer/URL/日志、预览沙箱逃逸用例、深链 fuzz。
- 发布：三平台产物 + 签名/公证流程；无证书时只产「未签名内部测试」包并在 UI 标注。

## 验收条件

编号 `WP23-ACnn`，共 34 条。每条含**场景 / 验证 / 通过阈值**；验证必须是可执行测试（nextest 用例、insta 快照、协议 replay fixture、Playwright、E2E 脚本）或签字的人工清单。`tauri-driver` 与 `WebKitWebDriver` 的可用性为 [未核实]，相关 AC 须附降级路径（协议 replay + 组件测试 + 手工清单），否则记未通过。CI 以 AC 编号命名 job，缺一条即红。

### A 宿主与协议

- **WP23-AC01 协议协商与旧版兼容**
  场景：v2 握手、未知主版本握手、既有命令集调用。
  验证：nextest `handshake::negotiates_v2`、`handshake::rejects_unknown_major`；`tests/protocol/v1_compat.jsonl` replay。
  阈值：v2 返回 `server_capabilities`；未知版本返回稳定错误码 `unsupported_version` 且宿主存活；v1 既有请求 100% 结构兼容（golden 0 diff）。
- **WP23-AC02 信封与字节稳定**
  场景：全部事件/命令输出；浮点、键序、转义。
  验证：`envelope_golden` insta 快照；`byte_stability` 对同一 fixture 两次序列化取 sha256 与仓库 golden 比对；门禁脚本扫描宿主与渲染进程之间的直出序列化。
  阈值：无 `serde_json::to_string` 直出（白名单为空）；golden sha256 全等；键序按 `sort_js_keys`。
- **WP23-AC03 快照/增量/水位**
  场景：正常增量、gap、乱序、重复 seq、watermark 落后。
  验证：`tests/protocol/snapshot_delta.jsonl` replay，另含篡改 seq 的变体。
  阈值：增量一律从 `from_seq=watermark_seq+1` 起；gap 必定重取 snapshot 而非拼凑；重复 seq 丢弃并计数；1000 条乱序 fixture 的最终状态等于按序重放（0 diff）；`delta.events[].kind` 只允许 `focus_changed`/`entry_appended`/`inbox_added`/`inbox_read`/`receipt_status_changed` 五值，出现第六类即红；审批/验收/事实变化必须表现为 `entry_appended` + `detail.read`，不得是独立事件；快照中的 approval/attention 字段只是只读投影，同样不得成为第六类事件。
- **WP23-AC04 宿主生命周期、租约与令牌**
  场景：正常启停、kill -9 重启、双进程同会话、token 泄漏扫描。
  验证：`host_lifecycle` 集成测试；`SessionWriterLease` 双进程用例；`tests/security/token_scan.sh` 扫 argv、URL、日志、渲染存档（专用继承环境变量是唯一允许的传递通道，另断言其不落盘）。
  阈值：退避 250/500/1000ms ×3 后进 `Failed` 且可手动重启；第二写者得 `Busy` 而非写冲突；32 字节 per-start token 仅出现在内存、handshake 与专用继承变量，扫描 0 命中。
- **WP23-AC05 根 workspace 无 tauri 与 crate 登记**
  场景：桌面依赖不得渗入根 workspace；三个新 crate 必须登记且依赖受限。
  验证：`cargo metadata --no-deps` 断言 members 为 35（含 `kiana-host`/`kiana-desktop-core`/`kiana-pty`）；`rg '"tauri' Cargo.lock Cargo.toml` 为 0；`desktop/` 独立 `Cargo.toml` 用 `--manifest-path` 构建；脚本检查 `ARCHITECTURE.md` §5 与附录 A 有对应条目，且 `kiana-host` 直接依赖 ⊆「crate 落点与依赖预算」表、无 `tauri`/`portable-pty`。
  阈值：根 `cargo check --workspace` 不编译任何 tauri crate；`desktop` 有独立 lockfile 且 CI 为单独 job；成员数 35、三处登记齐全、`portable-pty` 只被 `kiana-pty` 引用（命中 1）。

### B 前台、四层状态与布局

- **WP23-AC06 四层完成状态**
  场景：Run 终态 5 值 × ReceiptStatus 5 值 × Verdict 3 值 × GateOutcome 5 值的组合，以及缺层。
  验证：`four_layer_selector` 表驱动单测（375 组穷举）+ `four_layer.snap`；组件测试。
  阈值：任意组合不崩溃；缺层渲染「未产生」；不存在把 Receipt Completed 显示为验收通过的代码路径（静态断言 + DOM 断言均为 0）。
- **WP23-AC07 对象矩阵与 15 类对象**
  场景：四层完成状态（组合）、PM 决策、回执、证据、事实、验收、收件箱、ReturnView、交接包、审批卡、记忆、预算、上下文 CompileReport、Sub-PM 树、通知，共 15 类（模块 31 D3）。
  验证：按 `ui-contract` §1 生成的 `desktop/scripts/object-matrix.mjs` 逐对象截图；`object_matrix.snap` 基准。
  阈值：15/15 对象具备列表态、空态、错误态、详情入口；矩阵脚本非零退出即红。
- **WP23-AC08 空/错/离线/恢复与 UiError**
  场景：无 Work、无收件箱、宿主未启动、协议错误、断线、恢复。
  验证：Playwright `states.spec.ts`（mock 宿主）；`UiError` 映射单测。
  阈值：每个状态有独立文案与下一步动作；`UiError` 覆盖连接/协议/权限/冲突/预算/版本/超时/未知 8 类，均不泄露路径或 token；恢复后 banner 显示「已重新同步 seq=N」。
- **WP23-AC09 断点与缩放**
  场景：1440/1024/960 宽、200% 缩放、320px 等效。
  验证：Playwright 固定字体渲染 + `toHaveScreenshot` 尺寸矩阵 3×2；200% 下的键盘任务脚本。
  阈值：三断点快照漂移 ≤0.1%；200% 无横向滚动遮挡主操作；键盘可完成「打开 Work → 查看回执 → 处理收件箱」。

### C Work 读模型、写操作与治理

- **WP23-AC10 Work 读模型**
  场景：列表、详情、时间线、回执、证据、事实、计划、预算各页读取。
  验证：宿主 `work_read_model` insta 快照（固定账本 fixture）；`detail_read` 水位断言。
  阈值：读命令幂等（连续两次输出 sha256 相同）；`detail_read` 前后 `watermark_seq` 不变；200 Work 分页正确且不重不漏。
- **WP23-AC11 写命令白名单、映射与幂等**
  场景：白名单外命令、把 `operation_id`/旧标签当方法名、重复 `idempotency_key`、held/unknown 结果、裸「完成」入口。
  验证：`command_whitelist` 负测；`operation_map` 集合相等测试（完整客户端/主窗引用的 wire 命令集合 == `protocol/fixtures/operation_map.json` 中 `v1_status=in` 的集合；`mini` 窗按 AC32 只允许只读子集且 ⊆ `in`）；`rg` operation_id 在客户端调用点 0 命中；`idempotency` 重放测试；`rg finish_work_verification desktop/` 门禁；DOM 断言。
  阈值：白名单外 100% 拒绝并返回 `E_CAPABILITY_DENIED`；`operation_id`/旧标签返回 `E_METHOD_NOT_FOUND`/`E_DEPRECATED_METHOD`，0 次执行；同 key 重放返回首次结果且不重复执行；不确定结果标 `unknown` 且不自动重试；`run.pause`/`run.resume` 只在安全点生效，工具执行中按钮置灰、不发送，状态变化以事件为准；桌面端不暴露裸完成动作（命中 0）。
- **WP23-AC12 计划、合同与澄清**
  场景：`graph_rev`/`graph_hash` CAS 冲突、澄清请求、强制接受超限。
  验证：`plan_cas` 并发测试（两写者同时提交）；`clarification` 校验测试；`force_accept_limit` 单测。
  阈值：并发只有一个成功，失败端展示 `current` 与差异；澄清问题 1–3 条、选项 2–4 个、`default_action` 必填，越界拒绝；强制接受累计 8 次后拒绝并提示需重新提交计划。
- **WP23-AC13 验收三态与二次确认**
  场景：Verdict Passed/Failed/Unverified、五种 GateOutcome、`tested_sha ≠ accepted_sha`、`UserAcceptedUnverified`。
  验证：`acceptance_flow` E2E（真宿主 + 脚本化 oracle）；`acceptance_golden.jsonl` 快照。
  阈值：永不折叠为「完成」；五动作全部经 `work.command` 的 `acceptance.*` 闭集值（`acceptance.submit`/`acceptance.prove`/`acceptance.replan`/`acceptance.close_or_reconcile`/`acceptance.accept_unverified`；顶层 `acceptance.*` 方法调用 0 次，`finish_work_verification` 0 次）；Verdict 三值 + GateOutcome 五值各自独立文案（快照断言）；二次确认未完成时 `UserAcceptedUnverified` 不产生 gate PASS（断言 0）；三类 `NeedsManualReconciliation` 命名空间（Work / 验收 / 副作用）各自独立入口与记录，禁止合并为一个「对账」按钮；验收 TTL 过期后动作置灰并给出重试入口。
- **WP23-AC14 审批中心**
  场景：9 种 `ApprovalStatus`、`decisionSeq` 竞争、批量操作、TTL 到期、参数展示。
  验证：`approval_center` 组件测试 + `approval_cas` 宿主测试 + `approval_batch_deny_only` 测试；`approval_ttl` 假时钟测试。
  阈值：16 字段子集齐全且 9 态齐全；默认焦点在拒绝；只允许批量拒绝（批量批准按钮 DOM 为 0；批量拒绝经 `approval.decide_batch` 一次调用，逐项结果与冲突全部展示，不静默部分成功）；CAS 失败显示 `current`；TTL 用服务端绝对时间，剩余 <30s 显示倒计时；`ApprovalRequest` 与验收在 DOM 上分离（选择器断言）；审批参数不进日志。
- **WP23-AC15 焦点、快捷键与深链**
  场景：双客户端抢焦点、焦点过期、⌘K/⌘1..9、深链五态。
  验证：`focus_lease` 测试（10min TTL / 60s 续租）；Playwright 快捷键用例；`deep_link` 单测覆盖 Valid/Superseded/Expired/Forbidden/NotFound。
  阈值：同一时刻单焦点持有者，抢占返回 `current`；快捷键在 200% 与三断点均可用；深链只预选不执行；Forbidden 不泄露标题、内容或存在性。
- **WP23-AC16 收件箱、ReturnView 与通知 ack**
  场景：收件箱 read 与 ack 混淆、通知三值 ack、投递限流、ReturnView 时延。
  验证：`inbox_read_ack` 测试；`delivery_limits` 假时钟测试；`return_view` 基准（禁模型调用断言）。
  阈值：inbox `read` 与 `ack` 互不改写（ack 后 read 不变，read 后 ack 状态不变）；未读只由 `read` 消除；通知 ack 取 Seen/Dismissed/Acted 首值不变，Seen 只清通知未读、Dismissed 不减未读；单客户端 ≤6 次/小时、单 Work ≥90s，阻塞审批永不限流；ReturnView p95 ≤1s 且零模型请求。
- **WP23-AC17 交接包**
  场景：读取 `handoff.get` 的 HandoffPacket、缺段、跨端读取；生成/转交写路径断言未接入。
  验证：`handoff_packet.snap` insta 快照；schema 校验测试。
  阈值：一分钟视图五段固定为状态/严重度、摘要、待办、风险、下一步且顺序稳定；其余字段可展开；缺失字段显式「无」而非省略；任何设备可读，不含完整对话；生成/接手/转交按钮 DOM 为 0（v1 只读）。
- **WP23-AC18 Sub-PM 与并行展示**
  场景：Sub-PM 子 Work 创建、深度越界、`contract_id` 重复、四列并发。
  验证：`subpm_model` 单测；`contract_id_unique` 校验；`concurrency_view.snap`。
  阈值：Sub-PM 必为 depth=1 且 `role=SubPm` 的 child Work；重复 `contract_id` 拒绝；四列（Task/Attempt/Run/child Work）同屏对应且可跳转。
- **WP23-AC19 事实、记忆候选、预算与 CompileReport**
  场景：事实三态与 `needs_review`、记忆候选审批、预算树告警、编译报告。
  验证：`facts_view` 组件测试；`memory_candidate` 测试（未批准不落库）；`budget_tree` 单测；`compile_report` 快照。
  阈值：事实 Current/Historical/Unknown 三态可辨且非仅颜色；记忆候选批准前 0 写入；`effective_remaining` 取最紧祖先，0.5/0.8 告警各触发一次；CompileReport 只含元数据，不含 prompt 正文（`rg` 断言）。

### D 多端、离线与桌面外壳

- **WP23-AC20 双客户端一致性**
  场景：桌面与 TUI 同开一个会话，同时审批、验收、抢焦点、写设置。
  验证：`multi_client_races` host 测试；双客户端协议 replay `dual_client.jsonl`。
  阈值：每类竞争只有一个赢家，失败端收到 `current` 与 revision；0 处静默覆盖；第二写进程得 `Busy` 并显示可读提示。
- **WP23-AC21 离线、崩溃与重连**
  场景：宿主崩溃、断连、恢复、审批 TTL 跨断线。
  验证：Playwright `offline.spec.ts`；`reconnect.jsonl` replay。
  阈值：离线只读且显示「最后同步 seq=N」，不排队本地写；TTL 用服务端时间而非本地时钟；重启后只重取 snapshot，已决审批不重放，未决重发带原 `idempotency_key` 且只生效一次。
- **WP23-AC22 迷你窗、托盘与系统通知**
  场景：Alt+Space 唤起、主进程不可用、托盘菜单、通知点击。
  验证：tauri-driver 用例 [未核实]，降级为手工清单 + 宿主 replay。
  阈值：迷你窗 640×168 且无独立连接，转发带幂等 key；主进程不可用显示「未发送」并保留草稿；托盘只显示计数与打开动作（批准类菜单项 0）；系统通知只有 Open，点击仅预选。
- **WP23-AC23 跨机边界**
  场景：用户把工作目录放到共享盘、从另一台机器打开。
  验证：`cross_machine_boundary` 检查脚本（检测共享可写路径）；release note 断言。
  阈值：v1 不声明跨机共享可写；导入/引用为显式操作并标来源；UI 文案与 release note 一致（词表检查 0 冲突）。

### E 工程能力

- **WP23-AC24 checkpoints**
  场景：列出、对比、恢复；二进制、大文件、符号链接、用户改动。
  验证：nextest `checkpoint::{list,diff,restore}`；`restore_failure` 注入测试。
  阈值：diff 含名称状态与统一 diff，>2MiB 只给摘要并注明原因；恢复默认跳过用户改动；`RestoreTransaction` 失败完整回滚（部分恢复 0 处）；旧 metadata 仍可读。
- **WP23-AC25 文件越界与编辑器**
  场景：`..` 逃逸、符号链接逃逸、受保护路径、`expectedSha256` 冲突、权限位。
  验证：`fs_jail` 负测矩阵；`atomic_write` 测试；编辑器冲突组件测试。
  阈值：越界 100% 返回 `OUTSIDE_WORKSPACE`/`PROTECTED_PATH` 且不落盘；冲突不覆盖本地缓冲；写入后权限位一致且无 temp 残留；审计条目齐全。
- **WP23-AC26 终端**
  场景：10MB 随机字节流、resize、kill、宿主崩溃。
  验证：`pty_roundtrip` 测试（sha256 比对）；`pty_orphan` 进程扫描。
  阈值：字节序与内容 sha256 完全一致（0 丢字节）；kill 与崩溃后孤儿进程 0 个；背压不导致宿主内存线性增长；只审计元数据。
- **WP23-AC27 设置、MCP、记忆与扩展**
  场景：并发写设置、外部修改、非法 MCP scope、扩展启停。
  验证：`settings_single_writer` 并发测试；`external_modification` 测试；`mcp_scope` 负测。
  阈值：写入串行经 `with_lock_atomic`，`settingsVersion` 为首键；外部修改只诊断不覆盖；MCP scope 仅 Global/Project，其他值拒绝；不新增配置真源（`rg` 检查 0）。
- **WP23-AC28 更新**
  场景：签名失败、降级安装、安装中断、kill switch。
  验证：本地假更新服务器 + `update_policy` 单测；签名 fixture。
  阈值：签名失败 0 安装；降级 0 安装；中断后回滚到原版本可启动；kill switch 下次检查即停。

### F 质量、安全与发布

- **WP23-AC29 无障碍**
  场景：审批弹窗、验收确认、收件箱、错误态、200% 缩放。
  验证：axe-core 扫描全部路由（Playwright 注入）；键盘脚本；手工 NVDA/Orca/VoiceOver 清单签字。
  阈值：critical/serious 0 条；核心任务纯键盘可完成（3/3）；`alertdialog` + `aria-modal` + 焦点陷阱在审批与验收场景成立；live region 中 assertive 仅用于 Immediate 与阻塞审批（单测断言）；手工清单 0 阻塞项。
- **WP23-AC30 国际化**
  场景：locale 解析、zh 变体、缺键、伪本地化、运行中切换。
  验证：`locale_resolve` 单测；伪本地化 +30% 截图矩阵；协议句子扫描；缺键 fixture。
  阈值：优先级 config>env>system>en 且 zh-Hans/zh-CN 归一；协议只出现 `message_key` + `message_args`（句子直传 0 处）；伪本地化在三断点无截断；缺键 0 空白；切换不重排关键控件（快照 0 漂移）。
- **WP23-AC31 性能预算**
  场景：冷启动、缓存启动、200 Work 首帧、增量合并、输入回显、Lens 展开、ReturnView、恢复。
  验证：`desktop/perf` 基准（宿主时间戳 + Playwright trace）；参考机夜间趋势。低配共享 CI 只做趋势告警，不作硬判。
  阈值（参考机）：冷启动 ≤1.5s、缓存启动 ≤500ms、200 Work 首帧 ≤300ms、合并帧 p95 ≤16ms、输入回显 ≤50ms、Lens 展开 ≤100ms、ReturnView p95 ≤1s、恢复 ≤5s；空闲 CPU ≤5%、内存 ≤300MB；较基线回退 >10% 阻止发布。
- **WP23-AC32 安全**
  场景：CSP、窗口能力越权、token 泄漏、预览沙箱逃逸、深链畸形输入。
  验证：capability 负测矩阵；预览逃逸 fixture；深链 fuzz（10 万输入）；E2E 收集 CSP violation。
  阈值：越权调用 100% 拒绝；`mini` 窗口对 `work_command`/`approval_decide`/fs/terminal/settings/mcp/memory 工程方法的调用 100% 拒绝；逃逸 fixture 成功 0 个；fuzz 无 panic 无未捕获异常；CSP violation 0 条；渲染进程不可发起任意网络请求。
- **WP23-AC33 三条端到端路径**
  场景：(1) 新 Work 全链路：提示 → 计划 → 派工 → 回执 → 提交 → 验收 → 接受；(2) 审批链路：权限请求 → 审批中心 → 拒绝或允许 → 副作用；(3) 故障链路：运行中杀宿主 → 重启 → 重连 → 检查后继续。
  验证：`desktop/e2e/{work,approval,failure}.spec.ts`，至少路径 1 对真实宿主二进制运行（非 mock）。
  阈值：三条各连续 3 次全过；trace、快照、宿主日志归档；任一条失败即阻断发布。
- **WP23-AC34 DoD 与硬约束**
  场景：交付自查。
  验证：`scripts/wp23-dod.sh` 逐条断言 + 人工复核记录。
  阈值：单线程 LocalSet（复用 `RpcServer`，不新建线程模型）；`CancellationToken` 贯穿（无轮询替代）；落盘/协议/模型 JSON 全走 kiana-json（含 daemon 旁路 `app.rs:2767` 已修）；无依赖升级且新增依赖已同步 `ARCHITECTURE.md` 附录 A（本包仅新增 `portable-pty 0.9.0`，且只被 `kiana-pty` 引用）；根 workspace 无 tauri 且成员数为 35，`kiana-host` 直接依赖 allowlist 不含 tauri/portable-pty；迁移均版本化可回滚。六项各附证据链接，缺一不算完成。

## 测试计划

### 分层

| 层 | 工具 | 覆盖 | 时机 |
|---|---|---|---|
| L1 Rust 单元/集成 | `cargo nextest run -p kiana-host -p kiana-desktop-core -p kiana-pty -p kiana-rpc-print -p kiana-session` | 协议、账本投影、CAS、租约、checkpoint、PTY、设置 | 每次 PR |
| L2 协议 replay | JSONL fixture + sha256 golden | 信封、快照/增量、v1 兼容、乱序与 gap、重连 | 每次 PR |
| L3 前端组件 | Vitest + Testing Library + 快照 | 四层选择器、UiError、审批与验收 DOM 分离、快捷键 | 每次 PR |
| L4 渲染层 | Playwright 固定字体，3 断点 × 200% | 布局、空/错/离线、对象矩阵、伪本地化 | 每次 PR |
| L5 E2E | Playwright + 真宿主二进制 | 三条路径（AC33） | PR 冒烟 1 条；nightly 全量 |
| L6 手工/参考机 | 清单 + 基准 | 读屏器、tauri-driver 降级路径、性能预算、签名安装 | 里程碑与发布 |

### 规则

- **确定性**：测试用假时钟与服务端时间注入；不访问真实模型、不访问外网；所有 fixture 入仓库并带 sha256。
- **种子缺陷**：验收链路用预置补丁与预置缺陷各 20 例，测 false accept / false reject；阈值见模块 16，桌面只消费结论不自定义。
- **flaky 处理**：允许重试 2 次；仍不稳定则隔离并开 issue，隔离用例计入发布阻断清单，不静默跳过。
- **快照纪律**：`*.snap` 提交、`*.snap.new` 不提交；审阅后才 `cargo insta accept`；跨平台字体差异只允许出现在标记为 `render-only` 的快照。
- **不跑全量**：默认单 crate；全量前先确认磁盘余量，保持 `[profile.test] debug = 0`。

### 门禁

- PR：L1–L4 全绿 + AC33 路径 1 + AC05/AC34 脚本；任一 AC 编号缺 job 即红。
- nightly：L5 三条 + 性能趋势 + 伪本地化矩阵；回退 >10% 告警并阻断下一次发布。
- release：L6 清单签字 + AC29–AC32 全绿 + 三平台签名产物；`[未核实]` 项必须有降级证据。

## 任务切片

估算为规划推断（按现有计划粒度外推），不是实测；每个切片完成后用实际耗时校准。人日按单人串行计。

| 切片 | 目标 | 主要落点 | AC | 前置 | 人日 |
|---|---|---|---|---|---|
| S1 | 独立桌面工程与 CI 骨架 | `desktop/` Tauri 2 + React/TS、独立 lockfile、根 workspace 门禁 | AC05 | — | 3 |
| S2 | 协议 v2 信封、协商、白名单与映射 | `rpc_types.rs`/envelope、schema_version、`manifest.operations[]`（含 `contract.approve/clarify` 与 host scope）、`protocol/fixtures/operation_map.json`、kiana-json golden、稳定错误码 | AC01、AC02、AC11 部分 | — | 5 |
| S3 | 快照与增量 | `ForegroundSnapshot/Delta`、seq/replay/gap、协议 fixture | AC03 | S2 | 5 |
| S4 | 宿主生命周期与安全 | sidecar、进程组、token、租约、退避、退出 | AC04 | S2 | 4 |
| S5 | Work 读模型与四层状态 | 投影、四层选择器、`detail_read` | AC06、AC10 | S3 | 5 |
| S6 | 对象矩阵与详情 Lens | 15 对象、8 页详情、空态与错误态 | AC07–AC09 | S5 | 5 |
| S7 | 写路径与计划决策 | `work.command` 白名单、幂等、计划 CAS、澄清 | AC11、AC12 | S3 | 5 |
| S8 | 验收三态 | `work.command` 的 `acceptance.*` 闭集值、二次确认、TTL、三类对账 | AC13 | S5、S7 | 5 |
| S9 | 审批中心 | `approval.decide`/`approval.decide_batch`、16 字段、CAS、批量拒绝、默认拒绝；补 M31 §7.4 的 `approval_decide_batch` | AC14 | S6 | 5 |
| S10 | 收件箱、焦点、通知 | `inbox.*`/`focus.use`/`attention.*`/`notify.ack`/ReturnView | AC15、AC16 | S6 | 6 |
| S11 | 高级对象 | handoff、Sub-PM、事实、记忆候选、预算、CompileReport | AC17–AC19 | S8 | 6 |
| S12 | 多端与离线 | 双客户端竞争、离线只读、崩溃重连、TTL | AC20、AC21 | S4、S10 | 4 |
| S13 | checkpoint 与文件 | list/diff/restore、fs jail、编辑器冲突 | AC24、AC25 | S2 | 5 |
| S14 | 终端、设置、更新 | `kiana-pty`、settings 单写者、MCP、扩展、updater | AC26–AC28 | S2 | 5 |
| S15 | 桌面外壳 | 多窗、迷你窗、托盘、深链、系统通知 | AC22、AC23 | S12 | 4 |
| S16 | 质量与发布 | a11y、i18n、性能、安全、三条 E2E、签名发布 | AC29–AC34 | 全部 | 8 |

合计约 76 人日。关键路径 S2→S3→S5→S6→S9→S11→S16 约 39 人日；两人并行时日历约 8–10 周，取决于桌面壳与端到端联调。S1 与 S2 可立即并行；S4、S7、S13、S14 只依赖 S2，可提前铺开。

## 风险

| ID | 风险 | 概率 | 影响 | 缓解 | 早期信号 |
|---|---|---|---|---|---|
| R1 | 协议 v2 改造冲击 TUI（现有 39 个匹配分支、28 类事件） | 高 | 高 | 信封双读兼容层、v1 兼容 fixture、按切片迁移 | v1 replay diff 非零；TUI 端出现未识别事件 |
| R2 | sidecar 多进程与单写者冲突 | 中 | 高 | `SessionWriterLease`、第二写者只读降级、双进程测试 | `Busy` 路径 flaky；写冲突日志 |
| R3 | 桌面自动化工具不可用（tauri-driver/WebKitWebDriver [未核实]） | 高 | 中 | 协议 replay + 组件测试 + 手工清单三级降级 | CI 缺驱动；用例只能手工跑 |
| R4 | 性能预算不达标（200 Work 首帧、大 diff、合并帧） | 中 | 高 | 虚拟化阈值 200、>2MiB 只摘要、30s/5min 合并 | 夜间趋势连续两次回退 >5% |
| R5 | 验收/审批被做成普通按钮，语义回退到旧版 | 中 | 高 | 四层选择器表驱动、DOM 分离断言、评审清单 | 出现「完成」折叠；批量批准按钮 |
| R6 | kiana-json 旁路（如 daemon `app.rs:2767`） | 中 | 中 | 门禁扫描、白名单为空、逐处修复 | 扫描命中数 >0 |
| R7 | tauri 依赖渗入根 workspace 或构建体积失控 | 中 | 中 | 独立 workspace、`cargo metadata` 断言、单独 CI job | 根 lockfile 出现 tauri |
| R8 | PTY 孤儿进程与背压内存增长 | 中 | 中 | 进程组 kill、输出上限、崩溃与孤儿扫描 | nightly 孤儿数 >0；内存曲线线性上升 |
| R9 | a11y/i18n 后置导致大面积返工 | 中 | 中 | S1 起 messageKey 与 aria 模板，伪本地化常开 | 新增硬编码句子；live region 断言失败 |
| R10 | 范围蔓延（跨机同步、插件市场、LSP） | 高 | 中 | 非目标清单、release note 边界、需求变更走新 WP | 需求单出现非目标条目 |
| R11 | 签名证书缺失导致无法发布正式包 | 中 | 中 | 未签名内部包明确标注、公证流程文档化 | 打包流水线缺证书 |

风险不是一次性表格：R1/R5/R7 每月复核一次，其余在里程碑复核；触发早期信号即升级为阻断项。

## 开放问题

每条给出**当前默认**与**决定时点**；未决定前按默认执行，不阻塞切片。

1. **daemon 写通道 v1 是否开放？** 默认不开放，桌面写一律走 sidecar；远端只读。决定时点：S2 前。
2. **跨机同步何时做？** 默认 v1 不做，只支持显式导入/引用（INV-12）。决定时点：v1 发布后复盘。
3. **Linux 自更新覆盖哪些包格式？** 默认 AppImage 优先，deb/rpm 后置。决定时点：S14。
4. **审批 TTL 10 分钟是否合适？** 默认沿用模块 19，需用真实审批间隔校准。决定时点：pilot 后。
5. **收件箱限流 6 次/小时、单 Work ≥90s 是否误伤？** 默认沿用，需测阻塞场景。决定时点：S10 后 pilot。
6. **200 Work 首帧的参考机如何定义？** 默认 8 核/16GB/集显；低配只看趋势。决定时点：S6。
7. **深链外部 HTTPS 只读视图是否 v1 需要？** 默认仅应用内打开，外链只读后置。决定时点：S15。
8. **迷你窗是否支持多 Work 切换？** 默认只跟随当前焦点 Work。决定时点：S15。
9. **Sub-PM 是否默认开启？** 默认关闭，pilot 验证净收益后再开（00-OVERVIEW）。决定时点：WP24。
10. **CompileReport 对用户可见多少？** 默认详情页折叠摘要 + 诊断导出全量。决定时点：S11。
11. **记忆候选是否支持批量批准？** 默认单条批准。决定时点：S11。
12. **MCP 是否补 Local scope？** 默认仅 Global/Project。决定时点：S14。
13. **Linux 无通知守护进程时如何降级？** 默认回退收件箱与托盘计数。决定时点：S15。
14. **TUI 与桌面是否共享协议类型生成包？** 默认共享只读 schema 生成代码，不共享 UI。决定时点：S1。
15. **屏幕阅读器覆盖优先级？** 默认 NVDA 与 Orca 必测，VoiceOver 尽力。决定时点：S16。
16. **伪本地化扩幅 +30% 是否足够？** 默认 +30%，另加德语长词用例。决定时点：S16。
