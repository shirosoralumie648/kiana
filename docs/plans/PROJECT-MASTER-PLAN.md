# Kiana 项目总计划与进度总账

> 更新日期：2026-12-06。定位：**覆盖全历史、以今后执行为主的统一计划入口**。  
> 盘点对象：`integration-hardening` 工作树，HEAD `f2831ea`（2026-11-30），以及同级独立项目 `kiana-cloud` 的现存文档与交付报告。  
> 2026-12-04 新增并接管 **[UI/UX、全功能 IDE 与 TUI 同构规格（U0–U4）](../specs/KIANA_UIUX_IDE_TUI_SPEC.md)**、**[动态模型、真 Ultra、Agent 集群工作流与分层提示词规格（M0 / AF）](../specs/KIANA_MODELS_AGENTS_WORKFLOW_PROMPT_SPEC.md)** 及 **[版本发布切分与专业工程治理规范（v1.0 / v1.1 / v2.0）](../release/RELEASE_ROADMAP_AND_GOVERNANCE.md)**；2026-12-06 增量补充 `AF-S4`（主会话 7 层 Prompt 正式切换、输出语言 `auto`/透传与展示层 i18n、参考 `billion-context` 的摘要工艺快赢与 Context X-Ray 缓存归因）及 v1.1 `R3a-Fold`（原生模型驱动分层增量折叠引擎，经 `kiana-evals` 消融晋升）。文中历史通过数字均为原报告记录，不是当前版本认证。

## 目录

1. [一页现状与阅读入口](#一页现状与阅读入口)
2. [产品目标与交付范围](#产品目标与交付范围)
3. [文档权威与状态口径](#文档权威与状态口径)
4. [全历史演进与取代关系](#全历史演进与取代关系)
5. [原24个工作包的归档与续接](#原24个工作包的归档与续接)
6. [动态Work与PM-v2的续接](#动态work与pm-v2的续接)
7. [当前执行证据与未收口范围](#当前执行证据与未收口范围)
8. [今后执行主线与里程碑](#今后执行主线与里程碑)
9. [验收与发布门禁](#验收与发布门禁)
10. [评测与研究假设](#评测与研究假设)
11. [决策风险与延期范围](#决策风险与延期范围)
12. [派工与维护规则](#派工与维护规则)

配套明细：**[完整切片证据台账](PROJECT-EXECUTION-LEDGER.md)**、**[731项审计需求台账](PROJECT-REQUIREMENTS-LEDGER.md)**。

<a id="一页现状与阅读入口"></a>
## 1. 一页现状与阅读入口

**当前定位：已有大量 Agent、Work、TUI、桌面及云端产物，正在 Phase IV 产品化；接下来应先统一版本和补跨层接线，再补能力、跑产品验收，而不是重开移植或重写底座。**

| 问题 | 本次核对结论 |
|---|---|
| 最初想做什么 | 一个连续对话助手，内部以持久 Work 组织 PM、异构 Worker、有效上下文、事实与独立验收。不是固定人数的多代理聊天群。 |
| 哪套产品目标有效 | [Master PRD v2.2](../specs/KIANA_MASTER_PRD_v2.md) + [UI/UX、全功能 IDE 与 TUI 规格](../specs/KIANA_UIUX_IDE_TUI_SPEC.md) + [动态模型、真 Ultra、Agent 集群工作流与分层提示词规格](../specs/KIANA_MODELS_AGENTS_WORKFLOW_PROMPT_SPEC.md)（确立动态模型+真 Ultra、Agent 精确执行动态集群/工作流、Work PMP 治理调用 Agent 三层架构）。 |
| 哪套施工主线有效 | [v1.0 止血、动态模型、集群工作流、IDE/TUI 换壳与发布切片总表](plan/2026-12-04-V1-UIUX-AND-RELEASE-EXECUTION-PLAN.md)（`R0/R1a` + `M0` + `AF` + `U0–U4` + `REL-S1..S4`）与 [Phase IV / W20–W27](plan/2026-12-03-PRD-V2-MASTER-EXECUTION-PLAN.md)（非旧 UI 核心后端切片）。本文整合现状和继续顺序，不重新编号或删除已有切片。 |
| 已有阶段成果 | Phase I–II、Phase III 文末均有收口总账；源码与 Git 中也有早期 WP / 动态 Work / TUI / Desktop 交付。历史收口不能替代后来工作树的联合回归。 |
| 当前能确认多少执行记录 | `slices/` 有 201 份任务书、176 份结果报告、55 份基线文件，合并为 227 个切片身份；其中 W20–W27 有 60 份任务、33 份结果，27 份任务暂缺结果。 |
| 是否已经产品全绿 | **未建立当前同一版本的全量产品验收结论**。库级完成、前端测试、模拟云桥、历史 Grand Gate 与产品发布 PASS 分开记录。 |
| 云端在哪里 | 实际位置为同级 `../kiana-cloud/{worker,web,deploy,docs}`；主仓保留 Rust 客户端、协议和本地安全执行端。 |
| 是否能只看 Git 日志 | 不能。本次开始时有 2,117 个状态条目（1,114 修改、72 删除、931 未跟踪），日期化计划、PRD 和大量 12 月成果尚未纳入 HEAD。 |

### 推荐阅读顺序

1. 恢复产品意图：[原始设计想法](../archive/Kiana_Work_设计想法总览.md)。
2. 接着执行：本文 §7–9 → [版本发布切分与工程治理](../release/RELEASE_ROADMAP_AND_GOVERNANCE.md) → [v1.0 可直接派工切片总表](plan/2026-12-04-V1-UIUX-AND-RELEASE-EXECUTION-PLAN.md) + [UI/UX 与 IDE/TUI 规格](../specs/KIANA_UIUX_IDE_TUI_SPEC.md) + [Phase IV 切片规格](plan/2026-12-03-PRD-V2-MASTER-EXECUTION-PLAN.md) → 对应任务/结果/代码。
3. 查已有成果：[12-02 总账 §六、七](plan/2026-12-02-EXECUTION-PLAN.md) → [Phase III 总账 §四](plan/2026-12-02-AUDIT-REMEDIATION-PLAN.md)。
4. 查具体条目：[审计需求台账](PROJECT-REQUIREMENTS-LEDGER.md) → 原始审计与 AC → [切片证据台账](PROJECT-EXECUTION-LEDGER.md)。
5. 查产品成效：[三方评测计划](plan/KIANA-CODEX-CLAUDE-CODE-EVAL.md) → [滚动结果摘要](logs/three-way-summary.md)。

<a id="产品目标与交付范围"></a>
## 2. 产品目标与交付范围

### 2.1 用户体验与四条权威边界

用户始终面对同一个助手，可以长程推进任务、随时 A→B→A 切换、离开工位后审阅进度和审批。系统内部按需组织执行，不要求用户管理每次 Worker 的上下文。

- **Conversation / Session 是交互与归档，不是任务真相库**；Work / Run / Evidence / Event 保存权威状态。
- **PM 决策与 Worker 执行分离**；派工、预算、权限、状态提交由宿主校验，模型文字不能当授权令牌。
- **上下文是计算视图**；事实、记忆、摘要按来源、版本、权限和预算编译，原始时间线保留。
- **提交与验收分离**；`Submitted ≠ Accepted`、`Unverified ≠ Passed`，组合版本必须重新独立验收。

### 2.2 全产品形态与责任边界

| 形态 | 位置 / Owner | 最终要交付的闭环 |
|---|---|---|
| 本地 CLI / TUI | `kiana-coding-agent`、`kiana-interactive`、`kiana-session` | 首跑认证、中文编码、工具/PTY/LSP、Plan、Work、恢复、审批、记忆、透明成本，以及 OpenCode+Codex 同构透明 TUI（U3）。 |
| 无头 / RPC / SDK | `kiana-headless-protocol`、`kiana-rpc-print`、`kiana-sdk`、`sdks/` | 稳定 JSONL、版本协商、结构化输出、权限回调、取消、语义退出码、真实二进制互通。 |
| 桌面全功能 IDE 与指挥台 | `desktop/`、`kiana-desktop-core`、`kiana-host` | 基于 OpenCode（MIT）+ Monaco + 共享 `kiana-lsp` + `@pierre/diffs` + `ghostty-web` 的 JetBrains Islands 风格全功能 IDE，内置四层透明驾驶舱、统一 HTTP+WS/SSE 协议、真实留拒/撤销与断连 Resync（U1–U2）。 |
| ACP 双向生态 | `kiana-rpc-print` / `kiana-host` 对外；`kiana-session` 编排外部执行器 | 接入 IDE；反向纳管外部代理；统一 v3 状态与本机授权，不另立一套状态机。 |
| SSH / 容器执行 | `kiana-env`、`kiana-env-client` 和 CLI | known_hosts / 跳板 / 2FA、远端保活续传、Docker/DevContainer、补丁拉回与本地再验收。 |
| 云主 PM / 移动端 / IM | [独立云仓](../../../kiana-cloud/README.md) | 唯一在线主 PM、共享时间线、四层同步、按用户计费、移动审阅与急停、IM 审批。 |
| 多设备 / P2P | 云控制面 + 主仓设备端 + 可选 EasyTier Sidecar | 控制面 443 出站、数据面直连与中继回落、设备端二次授权、离线与换机接力。 |
| Hub / 扩展生态 | `kiana-resources`、`kiana-extensions`、独立云仓 | 六类资源与 Bundles、SHA 锁定、三级信任、懒加载、发布/安装/同步/本机确认。 |
| Evals | `kiana-evals`、`evals/`、外部留存目录 | 可复算的交付质量、全链路成本、墙钟、切换损失、消融和失败归因。 |

跨仓链接约定：本文的`../../../kiana-cloud/`要求两个项目同级克隆；单独检出主仓时，按云仓项目名与相对目录定位，不把不存在的旧`cloud/`或`web/`误当当前实现目录。

### 2.3 必须保留的工程约束

以 [CLAUDE.md](../../CLAUDE.md)、[ARCHITECTURE.md](../../ARCHITECTURE.md) 和现行 ADR 为准：

1. 根工作区 37 crate，既有依赖 DAG 单向演进；`desktop/` 是独立 Tauri 工作区，不把 Tauri 拉入根工作区。
2. 不因为设计稿出现 `kiana-pm-core` / `kiana-work-core` 名称就另建 crate；先核实根清单与已有 `work_pm_v2` 模块。
3. 发模型、落盘和协议 JSON 统一使用 `kiana-json`；持久格式变化须版本化、迁移、备份和可回滚。
4. 保持 `LocalSet` / `!Send` 主循环；取消沿调用链传递 `CancellationToken`，不以轮询或超时冒充取消。
5. 子代理权限只收窄；MCP、扩展、PTC、ACP 与异地派单都必须穿透本机权限、Hook、Trust 和沙箱。
6. 不升级固定依赖；新增依赖集中审批并同步架构附录；保留 `[profile.test] debug = 0` 与 7-crate 严格 WASM 边界。
7. 不丢弃现有未提交工作；不擅自 commit / checkout / reset / stash / clean / push；清理构建缓存或部署也不能由旧计划中的批量清理命令自动授权。

<a id="文档权威与状态口径"></a>
## 3. 文档权威与状态口径

### 3.1 四类权威不能混为“最新一份说了算”

| 层面 | 权威与使用规则 |
|---|---|
| 产品目标 / 范围 | 用户确认的方向、[Master PRD v2.2](../specs/KIANA_MASTER_PRD_v2.md)、明确决策与修订。旧非目标若被新 PRD 纳入，应登记重启，不同时沿用两种结论。 |
| 架构 / 数据 / 协议 | 根约束、`implementation/kiana-v1/` ADR/SPEC、[ADR-W01–W14](../adr/README.md) 与现行协议。写出 ADR 不代表实现完成；冲突需显式修订，不能按日期静默覆盖。 |
| 施工顺序 / 归属 | 本文负责统一现状与下一步；Phase IV 保存切片规格；旧 WP / D / v2 文档保留原 AC、接口与历史依据。 |
| 实际完成 / 发布 | 当前源码、同版本运行证据、独立审查与门禁记录。任务书、结果自述、提交标题和旧测试数字都不能单独认证发布。 |

### 3.2 统一状态

- **历史已报告收口**：原阶段总账记录通过；保留当时范围和日期，当前未复跑。
- **有交付报告**：实现者提交结果，不能自动等于独立审核通过。
- **局部完成 / 待接线**：库、协议或 UI 有产物，宿主、默认入口或真实端到端路径未闭环。
- **待核对**：只有计划/任务、缺结果，或历史资料互相矛盾；**不据此判定代码没写**。
- **待复跑 / UNVERIFIED**：缺同版本真实产品证据，或受沙箱、平台、账号、网络、硬件限制。
- **BLOCKED / FAIL**：当次记录明确失败或前置不满足，必须注明报告时点；旧失败不能直接当作今天仍失败。
- **DEFERRED / 条件开启**：明确延期、默认关闭或等待实验晋升；不计入必做完成数。
- **当前验收 PASS**：有相同受检版本、环境、命令、退出码、原始证据及独立审查；需要认证的门还须满足受控执行器要求。

**所有“完成率”必须声明分母。** 389 个 PM 条目、342 个工程缺陷、709 个旧 AC、227 个文件身份、33 份 Phase IV 报告属于不同集合，不能互相替代或直接相加计算产品完成率。

<a id="全历史演进与取代关系"></a>
## 4. 全历史演进与取代关系

| 历史阶段 | 原计划与证据入口 | 当时解决什么 | 现在如何使用 |
|---|---|---|---|
| Rust 移植与并行接线 | [spec 进度](../../spec/PROGRESS.md)、[移植计划](../history/porting/plan.md)、[阶段 / handoff / wiring / fix 索引](../history/porting/README.md) | 执行循环、provider、工具、权限、沙箱、hooks、MCP、记忆、后台与 TUI 的迁移、修复和跨 crate 接线。另有[注释覆盖总账](../COMMENT_PROGRESS.md)。 | 完整保留历史来源，不按旧周数重新施工；历史 crate/单元/测试数字不作当前统计。 |
| v1 / v1.1 证据化纠偏 | [v1 产品规格](../specs/01_KIANA_PRODUCT_SPEC.md)、[I-01..05 / W-01..06 计划](../specs/02_KIANA_IMPLEMENTATION_PLAN.md)、[Integration Hardening](../implementation/kiana-v1/INTEGRATION-HARDENING.md) | 修复持久化、权限、最终请求、真实委派、验收与恢复；开始区分实现和认证。 | 追查安全、崩溃、上下文与验收债务；用新 PRD 场景重新绑定证据，不能沿用旧 Gate PASS。 |
| Native 与移植结束 | [ADR-015](../implementation/kiana-v1/ADR-015-KIANA-NATIVE-PI-EXIT.md)（11-11）、[ADR-016](../implementation/kiana-v1/ADR-016-PORT-COMPLETE-OWN-PRODUCT.md)（11-25） | 取消 Pi 长期逐行为兼容，宣布移植阶段结束，转为自己的产品。 | Work / Agent / Run / Context / Event 优先；旧 TS 注释不再约束结构，持久兼容仍保留。 |
| 24 WP 产品能力地图 | [原总计划](plan/00-MASTER-PLAN.md)、[覆盖审查](plan/01-COVERAGE.md)、[11-28 路线图](ROADMAP.md) | Agent 底座 → Work → TUI → Desktop；24 WP / 709 AC / 263 切片。 | 工程规格与历史范围索引，不沿用其“下一刀 WP06-S4”状态或旧工期承诺。 |
| 动态 Work / D 系列 | [领域总览](design/work-design/00-OVERVIEW.md)、[动态修订单](design/work-design/00-DYNAMIC-AMENDMENT.md)、`plan/WP-D0..D4-*` | 薄账本、动态路由、事实失效、独立验收、信任、恢复；31 模块取舍与 D7 延期。 | D0、保鲜、验收、授权等不变量继续复用；旧 WP12 语义已由 D1/D2 重写。 |
| TUI / 协议 / Desktop v2 | [五份 v2 规格目录](plan/v2/)、[UI/协议设计审计](design/wf-ui/) | WP21 → WP15 / WP22 → WP23 → WP24；只消费权威状态。11-29/30 已有 Git 交付。 | 保留协议 Owner、审批 CAS、四层完成语义、Resync 与桌面隔离；与 Phase IV 接续而非重做。 |
| Work v2.3 / Always-On PM | [12-01 封版设计](design/work-design/01-ALWAYS-ON-PM-CLM-ARCHITECTURE.md) | 极简主 PM、两区 CLM、Memo、DecisionGate、Sub-PM、Always-On / SkillCard。 | 组织与上下文路线由静态四区/固定单兵优先转向动态 PM；按单因子消融晋升，不把设计全图一次开启。 |
| Phase I / W1–W8 | [12-02 计划 §六](plan/2026-12-02-EXECUTION-PLAN.md) | 架构守卫、JSON 治理、巨石拆分、PM M0/M1、WASM、云/PWA 初版。 | 总账记录 Gate 收口；现存 52 份 W1–W8 结果。原文“46”与文件计数不同，见 §7。 |
| Phase II / W9–W13 | [12-02 计划 §七](plan/2026-12-02-EXECUTION-PLAN.md) | 四层同步、设备身份、实时 Mesh、connect/sync、PM M2a/b/c/M3 与消融框架。 | 总账记录 Grand Gate II；现存 21 份结果。框架测试与模型实证分开。 |
| Phase III / W14–W19 | [全仓整改计划 §四](plan/2026-12-02-AUDIT-REMEDIATION-PLAN.md) | 342 项工程审计输入，安全、耐久、工具、ACP、Windows 与桌面更新加固。 | 后补总账记录 38/38、Grand Gate III；这是比 Phase IV 开头“32/38”更新的历史结论。 |
| Phase IV / W20–W27 | [12-03 施工计划](plan/2026-12-03-PRD-V2-MASTER-EXECUTION-PLAN.md) + [PRD v2.2](../specs/KIANA_MASTER_PRD_v2.md) | 389 项 PM/UX、产品闭环、双向 ACP、桌面、Work 双层验收、远端、云主 PM、P2P、Hub。 | 当前施工主线；跨波提前并行，既不能说“做到 W26 所以前面已全完成”，也不能只看 W20。 |
| 独立对照评测 | [三方计划](plan/KIANA-CODEX-CLAUDE-CODE-EVAL.md)、[结果摘要](logs/three-way-summary.md)、[评测报告目录](../../reports/evaluations/) | 900 席三方、Work 贡献与成本对照，另有内部消融登记。 | 独立工作流，不能用功能代码或 Grand Gate 替代实验结论。 |

归档的[原始对话记录](../archive/Kiana_Work_对话记录.md)是补充历史材料；最终决策须回到已确认规格和 ADR，不把对话里的探索建议都当成必做项。

<a id="原24个工作包的归档与续接"></a>
## 5. 原24个工作包的归档与续接

下表是**能力映射，不是原 AC 已全通过证明**。未逐条重验的旧 AC 不勾选完成；存在后续产物时也不沿用旧“未开工”。Phase IV 切片的完整内容仍以原任务书为准。

| WP / 原规格 | 核心能力 | 当前续接位置 |
|---|---|---|
| [WP01](plan/WP01-config-single-source.md) | 配置单一真源、迁移、层指纹 | W20-S18b、W22-S8；11+1 层治理与旧九层映射需核对。 |
| [WP02](plan/WP02-config-cli-profiles-env.md) | CLI 覆写、Profile、环境 | W20-S18b、W21-S12b、W22-S8；保留旧 flag / 凭据隔离。 |
| [WP03](plan/WP03-config-diagnostics-hotreload.md) | Schema、热加载、诊断 | W20-S18b、W22-S8；inspect、逐键来源与真实热更新。 |
| [WP04](plan/WP04-permission-rules.md) | 权限解析、deny 优先 | W20-S17a、W22-S6；allowlist、delegate、离线 check 与去疲劳审批。 |
| [WP05](plan/WP05-shell-runtime.md) | Shell 超时、输出、后台 | W21-S6、W22-S10、W25-S1/S4；PTY、断连、子进程回收。 |
| [WP06](plan/WP06-hooks.md) | Hook 事件与子代理继承 | W20-S18c、W23-S5；matcher、updatedInput 重校验、Fail-Closed、透明面板。 |
| [WP07](plan/WP07-project-trust.md) | 项目信任门 | W22-S8、W23-S9、W24-S6；未信任配置、MCP、Hook、扩展默认冻结。 |
| [WP08](plan/WP08-sandbox.md) | 跨平台执行隔离 | W20-S2、W22-S1、W23-S9；受管出网、MCP 凭据、降级边界、真机。 |
| [WP09](plan/WP09-plan-todo-ask.md) | Plan / todo / AskUserQuestion | W21-S10/S11、W22-S12；审批意见、清空上下文执行、超时和取消。 |
| [WP10](plan/WP10-project-instructions.md) | 指令加载、预算、导入 | W20-S18a、W22-S11；四态 rules、Skill 参数、来源与信任。 |
| [WP11](plan/WP11-memory.md) | 跨会话记忆 | W20-S5、W23-S2 与宿主接线、W26-S3；四层、JIT、TTL、回执和迁移。 |
| [WP12](plan/WP12-work-multiagent.md) | Work / 多代理 | 已由 D1/D2 重写，后接 PM v2、W21-S10、W25-S6；不重复施工旧声明式 stage。 |
| [WP13](plan/WP13-headless-sdk.md) | 无头协议与 SDK | W20-S9/S13、W24-S1/S4/S5、W25-S5；需要真实宿主握手、取消和输出。 |
| [WP14](plan/WP14-sessions-checkpoint.md) | 会话、检查点、rewind | W20-S17b、W22-S7/S12、W23-S4 的 session-core 子片、W25-S3。 |
| [WP15 v2](plan/v2/WP15-commands-tui.v2.md) | Work 前台、四层状态、命令表面 | W21-S11、W22-S2/S9/S13；保留已接入 Workbench，补交互与硬件路径。 |
| [WP16](plan/WP16-tools-web-media.md) | 编码、Web、PDF、Notebook | W21-S6、W22-S3/S10/S14、W23-S1；LSP、后台、分页、真实抽取。 |
| [WP17](plan/WP17-mcp-governance.md) | MCP 治理与工具活跃集 | W20-S6、W23-S3/S9；旧传输、现代原语、懒加载、进程隔离与审批。 |
| [WP18](plan/WP18-models-auth.md) | 模型、认证、fallback | W20-S11/S16a、W22-S4/S13；费率、真实能力、CA/mTLS、退避和本地模型。 |
| [WP19](plan/WP19-ops-telemetry.md) | 运维、遥测、统计、更新 | W20-S10、W21-S1、W23-S4/S7、W24-S2、W25-S2；默认隐私需与新 PRD 对齐。 |
| [WP20](plan/WP20-integrations.md) | IDE / Git / Review / Worktree | W22-S10/S12、W24-S3、W25-S6；共享隔离、组合验收、Secret Shield。 |
| [WP21 v2](plan/v2/WP21-control-plane-protocol.v2.md) | 唯一 v3 控制面 | W21-S12a、W24-S1/S4/S6；ACP 映射、状态来源、CAS、背压和 Resync。 |
| [WP22 v2](plan/v2/WP22-desktop-mvp.v2.md) | 桌面 MVP | W21-S1、W24-S2/S6/S7；前端交付后仍需真实宿主与三平台验收。 |
| [WP23 v2](plan/v2/WP23-desktop-v1.v2.md) | 桌面工作台、设置、终端、更新 | W24-S2/S6/S7、W26-S5；多 Space、Sidecar、Diff 与跨端接线。 |
| [WP24 v2](plan/v2/WP24-work-productization.v2.md) | Work 运维、审计、企业治理与认证 | W25-S6/S8、W27-S4；保留 CLI/audit/worktree 成果，旧 deferred 认证不能自动晋升。 |

旧 WP15/21/22/23/24 的 v1 文档保留工程来源，交互语义以 v2 和后续显式修订为准。旧的 448.5 codex 人日、218.5 关键路径和 PRD 的 14 周均是历史估算，**不是从今天起的剩余工期**。

<a id="动态work与pm-v2的续接"></a>
## 6. 动态Work与PM-v2的续接

| 设计包 / 模块 | 保留成果与后续处置 | 必须补齐的证明 |
|---|---|---|
| [D0 薄契约](plan/WP-D0-domain-contracts.md) | GoalContract、Work/Run 身份、单写者、观察版本与 VerificationOutcome；对接 ADR-W01/02/05。 | 当前存储迁移、跨进程写锁、崩溃窗口、同一对象无双写。 |
| [D1 编排](plan/WP-D1-dynamic-orchestration-repair.md) | 动态派工、等待图、局部修复、预算/代次等基础仍有价值；静态单兵优先与最多两 Worker 不是新路线永久产品上限。 | 实际 task 入口、实时进展、审批冒泡、resume、写域与预算；新并发策略先测后开。 |
| [D2 上下文](plan/WP-D2-context-compiler-invalidation.md) | 保留 Concord、版本依赖、精确失效、预算与请求校验；PM 工作视图演进到两区 CLM。 | 不能并行维护绕过彼此的两个最终编译入口；逐产品线缆捕获 A→B→A、临时记忆和 ContextRevision。 |
| [D3 独立验收](plan/WP-D3-independent-acceptance.md) | 受控测试、SpecTestConflict、Incumbent、非编码 profile、组合验收。 | 独立上下文/权限、版本绑定、缺证据不通过、测试只读与反例、组合版本重验。 |
| [D4 信任与审批](plan/WP-D4-local-trust-approval.md) | TrustLabel、作用域、一次性授权、CAS、效果对账；接新默认安全态与远端本机主权。 | 过期/越界/重放拒绝，MCP/PTC/ACP/云派单无旁路。 |
| D5 条件预算扩展 | 只保留实验入口，收益曲线、独立重启和小团队默认不开。 | 匹配总预算的 holdout 净收益、崩溃恢复、预算对账；不以团队数量当进步。 |
| D6 本地恢复 / 产品认证 | 保留恢复顺序、三源对账、迁移备份、多客户端与 gate-record v2。 | 当前真实入口 SIGKILL、Resync、迁移/回滚；旧 TUI/桌面认证延期逐项处置。 |
| D7 企业扩展 | 模块 24 跨主体/多租户、25 全存储 StorageEpoch、28 跨 Work 组合锁、29 外部连接器生命周期仍需单独决策。 | 云账号隔离或 IM 接入并不自动交付这四个完整平台模块。 |

原 31 模块的逐项去留见[动态修订单 §2](design/work-design/00-DYNAMIC-AMENDMENT.md)；模块 30/31 对应 TUI/Desktop，模块 01–23/26/27 的基础能力归入现有 WP、D、PM 和 Phase IV，不开第二套重复 backlog。

### 6.1 PM v2：代码里程碑与实验晋升是两条账

| 阶段 | 历史执行证据 | 今后验证重点 |
|---|---|---|
| M0 | W1-S3、W3-S1；总账记录前缀缓存与 thinking 继承、批量清理修补。 | 同题复测实际缓存、费用和质量，不能把 ≤4 缓存断点单测当成成本收益。 |
| M1 | W3-S1；`crates/kiana-session/src/work_pm_v2/` 有角色、工作台及受限 peek。 | 普通 Agent / 旧 Work / 极简 PM 同模型同预算配对。 |
| M2a / M2b | W11-S1；Memo 与 DecisionGate 模块、校准和失效机制已有报告。 | 事实物理撤出、来源污点、显式标签校准、弃权、误切率；未校准后端不能静默切写域。 |
| M2c | W11-S2；Sub-PM、深度/写域/契约约束已有报告。 | 紧耦合保持串行；跨语言冻结可执行契约，合并后独立重验；计入协调税。 |
| M3 | W11-S2；Always-On 安静分级与 SkillCard 安全机制已有报告。 | 真实常驻/云主 PM 生命周期；candidate→active 的独立跨任务证据、零投毒及打扰率。 |
| 消融框架 | W8-S2、W13-S2；框架与门禁已有记录。 | 框架能运行不等于真实模型各档打赢；维持单因子开关与回退。 |

<a id="当前执行证据与未收口范围"></a>
## 7. 当前执行证据与未收口范围

### 7.1 文件实盘与原总账差异

| 阶段 | 现存 task | 现存 result | 解释 |
|---|---:|---:|---|
| 早期 `WPxx-*` | 31 | 32 | 另有 55 个 base 文件；部分早期切片只有基线，成果需回到 Git/原总账，不能说未实现。 |
| Phase I / W1–W8 | 51 | 52 | `W3-S6` 有 result、无同名 task；W7 动态补位等使文件数与原文“46”不同。 |
| Phase II / W9–W13 | 21 | 21 | 原文开头“19”与实盘、波次表之和不一致。保留原文，不擅自重解释统计口径。 |
| Phase III / W14–W19 | 38 | 38 | 文末总账记录逐片独审、宿主实跑及 Grand Gate III；不是本轮重新认证。 |
| Phase IV / W20–W27 | 60 | 33 | 缺 27 份结果；尚有仅在总计划定义、还没有独立任务书的未来切片。 |
| **合计** | **201** | **176** | 统计是文件存在性，不是验收通过数量；完整身份列表见配套台账。 |

Phase IV 分波：W20 **30/22**、W21 **15/0**、W22 **3/3**、W23 **4/1**、W24 **2/2**、W25 **3/2**、W26 **3/3**、W27 **0/0**（task/result）。

### 7.2 已有交付，但不能直接宣布产品闭环

| 证据 | 报告支持的成果 | 报告时点的边界 / 当前需要核对 |
|---|---|---|
| [W20-A1](slices/W20-A1_result.md) | 14 份 ADR 及索引齐全。 | 文档前置完成，不代表 14 个运行时能力完成；发布仍 UNVERIFIED。 |
| [W20-A2](slices/W20-A2_result.md)、[W20-S14](slices/W20-S14_result.md) | CPO 守卫及若干 crate 存量清理。 | A2 初始 167 处存量，后续报告数随快照变化；`--check` 新增 0 不等于 `--strict` 全仓 0。 |
| [W20-S2](slices/W20-S2_result.md)、[W22-S1](slices/W22-S1_result.md) | 沙箱可用性、受管代理、归因/重试及预设接口。 | Landlock 动态 denyRead 能力缺口；代理真实 TCP 3 项因 EPERM 未验；SEC-01/03、MCP/CLI/TLS/企业代理和平台仍需真实路径。 |
| [W20-S6](slices/W20-S6_result.md)、[S10](slices/W20-S10_result.md)、[S11](slices/W20-S11_result.md) | MCP、OTLP、AI 诊断与兼容改进。 | 各报告有 63 / 15 / 150 个回环受限失败；过滤后绿灯不能替代宿主复跑，原有 ignored 也须单列。 |
| [W20-S7](slices/W20-S7_result.md)、[W22-S3](slices/W22-S3_result.md) | LSP 库扩展、诊断、WorkspaceEdit 及真实 rust-analyzer 用例。 | tools 层默认发现、disabled/env 透传、edit/write/apply_patch 回喂和其他语言真服务仍需核对接线。 |
| [W22-S2](slices/W22-S2_result.md) | 选字、ClipboardOutcome、光标/无障碍等库能力。 | 环境变量登记、主程序光标默认值、复制回调适配和七类终端实机不能由 TUI 单测代替。 |
| [W23-S2](slices/W23-S2_result.md) | 四层 Memory、回执、TTL、JIT、自助整理迁移；163 项测试记录。 | 明确仅库级；应用默认、`/dream`、TUI 徽标待宿主接入，Pending/撤回持久性和同步身份边界需验证。 |
| [W24-S1](slices/W24-S1_result.md)、[W25-S5](slices/W25-S5_result.md) | 协议 Schema、结构化结果及 Rust/TS/Python SDK。 | 报告记录宿主 ResultObject 构造 E0063、Initialize / call_host_tool 等未接；顶层数组结果、取消确认、退出码须跨层跑真实二进制。 |
| [W24-S7a](slices/W24-S7a_result.md) | 三栏前端、逻辑 Diff、批注、断连/Resync、双语，74 项 UI 测试记录。 | 纯前端范围；Spaces、auxiliary、conversation/patches 实时宿主投影、真实文件留拒/Undo 与 Tauri 端到端另验。 |
| [W25-S1](slices/W25-S1_result.md) | env 断连保活、Spill、BashSession、信号及 PTY；246 项测试记录。 | 客户端自动重连、真实 SSH/跳板/容器和 Windows 运行时不是 env 库测试的自动结论。 |
| [W20-C1..C6 / W26-C1..C3](PROJECT-EXECUTION-LEDGER.md) | 云端计费/记忆/Hub/移动组件与路由、双部署运行入口、时间线、Wasm/IM 桥接。 | 尚需真实计费开户扣费、完整 Rust Wasm PM、执行机急停/回滚、设备幂等、P2P、IM 账号和生产部署证据。 |
| [W26-C3](slices/W26-C3_result.md) | 较新记录为静态产物重建、严格 TS 检查和 229/229 测试通过。 | 已接续关闭 C6 的旧静态产物/全 Worker tsc 问题；不能继续把旧失败列成确定未修，也不能据此推断真机/生产全过。 |

多份 Phase IV 报告同时记载全仓架构 ratchet 退出 1，超限对象随并行快照变化。**登记为“需要统一修订复核”，既不掩盖，也不把历史失败对象机械当成当前待修清单。**

### 7.3 待结果与待拆任务

**已有任务书，尚未找到结果的 27 项：**

- W20：`S15`、`S16a/S16b`、`S17a/S17b`、`S18a/S18b/S18c`（8）。
- W21：`S1–S11`、`S12a/S12b`、`S13a/S13b`（15）。
- W23：`S1`、`S3`、`S4a`（3）。
- W25：`S2`（1）。

**只有总计划定义或只完成子范围，仍需核对后拆任务：**

- W22-S4–S14：模型/企业网络、执行循环、权限、压缩、配置、主题/Diff、工具、资源、会话、首跑/CLI。
- W23-S4 的 session-core 子范围、S5–S10：索引/统计、Hooks、扩展 API、导出、扩展宿主、MCP/Toolbox、包管理。
- W24-S2–S6，以及 S7 除 S7a 纯前端之外的宿主/Tauri 部分。
- W25-S3/S4/S6/S7/S8：恢复治理、远端客户端、Work/Context/双层验收、CLI、评测产品化。
- W26-S1–S5、W27-S1–S4：先对照 C 系列实际交付逐子能力销账，剩余 Wasm、计费、设备端、P2P、移动/IM、Hub 和终验再派发，**不能整片重做**。
- PRD 的 Should/Nice 中，只有笼统“W23/W25”落位的条目，仍需补精确 Owner、任务和断言；“389 已覆盖到波次”不是“389 已逐项验收”。

<a id="今后执行主线与里程碑"></a>
## 8. 今后执行主线与里程碑

### 8.1 对外发布版本切分与总顺序

按专业软件公司发版节奏，将全量范围切为 **3 个可独立发货的大版本**（详见 [版本发布切分与工程治理规范](../release/RELEASE_ROADMAP_AND_GOVERNANCE.md)）；**v1.0 达成可日常 Dogfooding 之前，禁止被 v1.1 / v2.0 抢占关键路径**：

| 发布版 | 定位 | 包含队列 | 核心放行门禁 |
|---|---|---|---|
| **v1.0**（当前首要目标） | 单机主力版：动态模型+真 Ultra + Agent 动态集群/工作流 + Work PMP 治理 + 全功能 IDE + 同构透明 TUI | `R0` + `R1` + **`M0`** + `R2` + **`AF`** + **`U1` + `U2` + `U3`** + **`R4a`** + `U4`/`REL` | `G0` + `G1` + `G2` + `WORK-01`/`VER-01` + `DESK-01` + **`UI-01..12`** + **`MAW-01..12`** + 三平台签名/CI/诊断包 |
| **v1.1** | 开放生态、远端执行与自动化版 | `R3a`（PTC/Memory/Hooks/MCP/扩展 + `R3a-Fold` 模型驱动分层增量折叠内核）+ `R3b`（双向 ACP）+ `R4b`（SSH/Docker/三语言 SDK/OTLP） | v1.0 全回归 + `PTC-01` + `ACP-01` + `REM-01` + `COMP-01` + 三语言 SDK 互通 + 增量折叠消融晋升 |
| **v2.0** | 云主 PM、多设备 P2P、移动端与 Kiana Hub 平台版 | `R5a` + `R5b`（含 `U4` PWA 复用）+ `R6` | v1.1 全回归 + Gate 26 + Grand Gate IV（389 复评 ≥ 8.2 + §12.3 证伪） |

```text
[v1.0 核心主线]
  R0 版本与证据对账（含 3 个在途脏 crate 盘点 + 双仓基线切点决策）
    → R1 Stage 0 止血（R1a 编译恢复 / R1b 默认态 / R1c 安全耐久，Gate 21）
    → M0 动态模型层（三层合并+增量Patch容错+/v1/models探测）与真 Ultra（解除 Xhigh/Max 塌陷）
    → R2 日常编码与 Context 闭环（Gate 22）
    → AF Agent 动态集群/工作流（Codex+ClaudeCode+Orca）+ Work PMP 统一调用与 7 层提示词
    → R4a Work 透明驾驶舱、Ultra-Work 复合策略与独立双层验收
  并行 UI/UX 换壳轨（见 UI/UX 规格 §8）：
    U0 规格与主题/协议冻结 → U1 Desktop OpenCode 搬壳+透明驾驶舱真可用（前端可与 R1 并行）
    → U2 Desktop JetBrains 全功能 IDE（Monaco+kiana-lsp+Search Everywhere+Context X-Ray）
    → U3 TUI 同构换壳（OpenCode 布局+Codex ExecCell/BottomPane+下线旧巨石）
    → U4(v1.0)/REL Tauri 打包/断连 Resync/CI-QA-签名更新/UI-01..12 & MAW-01..12 验收 → 【v1.0 正式发布】

[v1.1 生态与远端线]
  R3a PTC/Memory/Hooks/MCP/扩展 ∥ R3b 双向 ACP/多 Space（Gate 24）
    → R4b 远端 SSH/Docker/三语言 SDK/OTLP（Gate 25）→ 【v1.1 正式发布】

[v2.0 云与多端平台线]
  R5a 云主 PM/计费/同步 → R5b EasyTier P2P/移动 PWA(复用 U1)/IM/Kiana Hub（Gate 26）
    → R6 Grand Gate IV / 389 复评 / 证伪发布 → 【v2.0 正式发布】

独立评测轨：已有900席对账封存 → 已登记消融 → PM v2单因子晋升 / PRD三臂证伪
```

这是**验收和晋升依赖**，不是要求全部开发串行。可以提前做接口已冻结、文件不重叠的叶子能力；不得绕过前置门宣布完整产品就绪。R0–R6 与 U0–U4 是本文的统筹里程碑，不重用 `W*` 切片身份，也不是已完成声明。

> **旧 UI 补丁切片接管规则（2026-12-04）**：暂停在旧裸壳上继续做零碎补丁——原 `W21-S4`、`W21-S11`、`W22-S13`、`W24-S7` 改为按 [UI/UX 与 IDE/TUI 规格](../specs/KIANA_UIUX_IDE_TUI_SPEC.md) 在 `U1–U3` 整体重构；保留已产出的底层底座资产（`W22-S2` 终端剪贴板/选字/IME、`W22-S3` LSP、`kiana-theme` 高亮与无障碍内核、`W24-S2`/`W24-S6` 宿主与多 Space 能力）。

### 8.2 可直接续接的工作队列

| 队列 / 优先级 | 范围与已有依据 | 进入条件 | 可判定出口 |
|---|---|---|---|
| **R0 / 最高：固定真实基线** | 对账 27 个缺报告任务（优先盘点任务后有大量源码改动的 3 个在途 crate：`W20-S15` `kiana-durable` 45 文件、`W20-S16a` `kiana-core` 14 文件、`W23-S3` `kiana-mcp` 52 文件与 10 处 ratchet 违规）、33 个 Phase IV 结果、731 个审计条目与实际代码；确认双仓修订与阶段性 commit 切点策略。 | 只读清单与工作树保护快照。 | 每项有实现/测试/接线/验收状态；明确 3 个在途 crate 处置；记录 HEAD+dirty 摘要、工具链、锁文件与二进制摘要；向用户确认双仓里程碑切点方案。 |
| **R1a / 最高：编译恢复与接口冻结** | 解 `W24-S1` 新增 `ResultObject` 字段导致的宿主 `E0063` 编译断裂；冻结 `W20-S9` / `W24-S1` wire 兼容与 Local Daemon IDE+Agent 协议契约。 | R0 完成在途 crate 盘点。 | 当前全目标恢复编译通过；旧 golden/旧客户端继续可读；不在此阶段绑死后期 `initialize`/`call_host_tool`/顶层数组全量宿主改造（归 `R3b`/`R4b`）。 |
| **R1b / 最高：Stage 0止血** | W20 剩余 8 片、W21 非 UI 重构子片（旧 `W21-S4`/`S11` UI 壳修补转交 `U3`）；并核对先行报告的下游兼容。 | R0 明确已做范围、写入所有权和依赖。 | fsync/Safe 重放、Hook matcher、危险审批/总是允许、未知斜杠命令、Work 空壳、flag/中文/报错收口；CPO strict 与运行异常路径均零违规。 |
| **R1c / 最高：安全与耐久底线** | SEC/DUR、W22-S1、W23-S9、W25-S3、ADR-W01/02/04/07/09。 | 有权限实跑的宿主、测试凭据和故障夹具。 | Trust/denyRead/出网/MCP密钥隔离、Busy零写、SIGKILL/ENOSPC、幂等和副作用对账逐场景通过；不支持的后端明确失败/降级，不能冒充满血。 |
| **U1 / 高：Desktop 搬壳与透明驾驶舱** | 按 [UI/UX 规格 §4、§6、§8](../specs/KIANA_UIUX_IDE_TUI_SPEC.md) 搬入 OpenCode（MIT）`packages/ui`+`session-ui`+壳层，换装 JetBrains Islands 主题并直连本地 `kiana-host` HTTP+WS/SSE。 | U0 协议与主题冻结；前端搬壳可与 R1 并行，联调依赖 R1a 编译恢复。 | 浏览器 `vite dev` 与 Tauri 均能选目录直接对话，跑通顶部任务脉搏条、`ExecCell` 折叠、思路/决策卡、`@pierre/diffs`、`ghostty-web` 终端与内联审批（`UI-01..03/06/11`）。 |
| **M0 / 最高：动态模型与真 Ultra** | 按 [动态模型与工作流规格 §2](../specs/KIANA_MODELS_AGENTS_WORKFLOW_PROMPT_SPEC.md#2-模块-a动态可配置模型层与真-ultra告别写死与塌陷) 改造 `kiana-ai` / `kiana-config` 与 UI/TUI 模型管理器（`M0-S1/S2`）。 | R1a 恢复可编译；不破坏既有 `models.json` 读取兼容。 | 静态目录退居离线种子、增量 Patch 逐条容错、`/v1/models` 一键发现与 Preflight；彻底解除 `Xhigh`/`Max` 塌陷与静默升档（`MAW-01..03`）。 |
| **AF / 高：Agent 动态集群/工作流与 7 层提示词** | 按 [规格 §3–5](../specs/KIANA_MODELS_AGENTS_WORKFLOW_PROMPT_SPEC.md) 落地 Codex+ClaudeCode+Orca 风格动态角色/Worktree 集群/运行期热编辑 DAG、Work 统一调用 Agent、PMP 双层锁 `RoleCharter` 与 7 层 `DYNAMIC_BOUNDARY` 提示词（`AF-S1..S3`），并在 `AF-S4` 收口主会话 7 层切换、`output_language`（`auto`+动态区全角色透传）、展示层 i18n 及吸收 `billion-context` 的摘要防复燃/源语保持与 Context X-Ray 缓存归因快赢。 | M0-S1 就绪，U1 透明事件流可用。 | Agent 精确执行与 Work 创造力+Ultra-Work 严格隔离；单执行底座无平行子代理；`DYNAMIC_BOUNDARY` 前缀稳定命中缓存（切语言不破前缀）；`MAW-04..12` 全绿。 |
| **R2 / 高：编码与上下文** | W22 非旧 UI 补丁项，重点 S3↔S10 LSP、S7↔S12 handoff、S2 底层终端能力。 | R1基线、工具与配置接口稳定。 | 默认入口可用的后台/PTY、大文件分页、编辑诊断、自救；企业CA与取消；满窗PTL、可编辑handoff；Gate 22。 |
| **U2 / 高：Desktop JetBrains 全功能 IDE** | Monaco Editor 集成 + 共享 `kiana-lsp` 桥接 + `Shift×2` Search Everywhere + 全仓 `rg` 查找替换 + Agent Gutter 足迹 + 真实 Hunk 留拒/Undo + Context X-Ray + 四层验收面板。 | U1 联调通过、`kiana-host` 暴露 IDE/LSP/Git/PTY 端点。 | 真实 Rust/TS 仓库完成编码-语义跳转/重命名-Problems/Structure-Agent 协同审查-验收全闭环（`UI-04/05/07`、`DESK-01`）。 |
| **U3 / 高：TUI 同构换壳与减负** | `kiana-theme` 落地 JetBrains Islands + OpenCode 主题集；重构 `kiana-interactive`（Top Pulse + `ExecCell` + 思路卡 + `Ctrl+B` 右侧栏 + 统一 `BottomPane` + `Ctrl+K`），下线旧巨石 selector 与遗留彩蛋。 | R1 止血与 `W22-S2` 底层能力就绪，思路/ExecCell 事件投影冻结。 | 7 类终端矩阵、`UX-01..03`、`CJK-01`、`UI-09/10` 实机通过；旧 100KB+ 巨石弹窗退场。 |
| **R3a / 高：PTC、记忆生态与增量折叠（v1.1）** | W23-S1/S2/S3、S5–S10 与宿主；新增 `R3a-Fold`（参考 `billion-context` 在 `kiana-compaction` 原生 Rust 实现的模型驱动分层增量折叠内核：`mNNNNN` 引用、Tier 1–3 谱系、增量步长 Nudge、`decompress-to-file` 结合 `artifact://` 与完整 Fold Economics）。 | R1安全穿透，R2请求路径和工具能力稳定。 | 盘缓存性能、冷编译预算、脚本失败降级；Memory默认/回执/管理/TTL/JIT/同步防漏；Hooks/MCP/扩展的真实注册和热重载；增量折叠经 `kiana-evals` 同预算消融验证后再晋升默认。 |
| **R3b / 高：双向 ACP 与宿主多 Space** | W24-S1–S6（ACP 双向、headless `initialize`/`call_host_tool`、多 Space `kiana-host` 与 Sidecar 监管），与 `U1`/`U2` 汇合。 | R1a 协议兼容、唯一状态Owner和v3映射冻结。 | ACP双向真实客户端、子会话权限；多Space实时数据、完整SuggestedAction、Sidecar监管与崩溃Resync；Gate 24。 |
| **R4a / 高：Work完整体** | W25-S6，复用D0–D4、D6、work_pm_v2、既有task与验收。 | Context编译、隔离、权限/Hook、协议和恢复契约可用。 | 置信度澄清→契约→Worktree派工→进度/审批→四段回执→独立双层/组合验收→修复/取消/恢复全链；缺证据永不Accepted。 |
| **R4b / 高：远端、完整 SDK 与观测** | W25-S1–S5/S7/S8，尤其env→env-client→CLI 与真实 CLI+三语言 SDK 全量矩阵。 | 协议和取消稳定，具备SSH/容器/OTLP测试环境。 | >60s断线保活续传、客户端重连、真实ssh/docker/remote pull、恢复预演、真实 CLI+Rust/TS/Python SDK 握手/自定义工具/顶层数组/退出码矩阵、telemetry test；Gate 25。 |
| **R5a / 后续：云内核与账务** | W20-C1/C2/C6、W26-C1/C3，映射W26-S1/S2/S3。 | 本地Work/权限契约稳定、云接口冻结和部署资源就绪。 | 完整Rust Wasm PM而非最小字节码桥；双模部署、多端seq一致；独立new-api开户/Token/扣费/充值/预算；DeviceLocal原件零出站。 |
| **R5b / 后续：设备与移动生态（含 U4 PWA 复用）** | W20-C3/C4/C5、W26-C2/C3，映射W26-S4/S5与W27-S1/S2/S3；复用 `U1` OpenCode 响应式壳至 `../kiana-cloud/web`。 | R5a与本地执行端可交互，P2P/IM/移动真机资源就绪。 | EasyTier直连+中继回落、换机WIP应用、离线合并、审批CAS、执行端急停/回滚；真实IM/语音/触屏；Hub发布→安装→信任→本机执行；Gate 26。 |
| **R6 / 最终：Grand Gate IV（含 U4 收口）** | W27-S4、37crate复评、所有未验场景（G0–G5 + `UI-01..12`）和证伪报告。 | R1–R5、U1–U4 出口、评测和版本证据齐全；有未通过项不得写全绿。 | 本文§9全套发布包，389逐条处置、PM均分≥8.2且无crate<7.0，兼容/迁移/回滚/安装矩阵与实际门禁记录。 |

### 8.3 依赖与安全并行

- 架构 DAG 不等于文件写冲突图：即使 crate 构成反链，仍须检查共享 Schema、根锁文件、生成物、脚本和测试夹具。
- Rust 叶子改动与 `desktop/ui`、SDK、独立云仓可并行；改变协议、权限/默认值、最终请求或持久格式时，先冻结接口再让消费方推进。
- 共享热构建缓存是节约资源策略，不是多组 Cargo 命令必然无锁冲突的保证；同一集成树的重型构建由主控协调，默认 jobs/threads 4。
- 最高 8 并发是既有排期上限，不是必须填满指标。紧耦合改动串行，不能用增加 Worker 数量绕过集成审查。
- 先做 R0 和 R1 的阻塞收口；R3/R5 的先行局部交付保留，不为了波次顺序回退或重写。

<a id="验收与发布门禁"></a>
## 9. 验收与发布门禁

### 9.1 22个显式场景与一个编号差异

以下状态统一为：**待当前版本验收；局部历史证据见§7和原报告。** 不复制旧 `GATE-STATUS.md` 的 G0–G4 状态，也不把 Grand Gate II/III 当成新 PRD G0–G5 认证。

| 门 / 场景 | 验收重点 | 主要统筹 |
|---|---|---|
| G0 / SEC-01 | 凭据/敏感路径不可读；普通bash得不到MCP/Provider密钥。 | R1c |
| G0 / SEC-02 | 未信任仓零自动提权，信任审阅明示真实项目配置。 | R1c/R2 |
| G0 / SEC-03 | `.git`保护、受管域名出网、stdio MCP沙箱和结构化拒绝原因。 | R1c |
| G0 / DUR-01 | SIGKILL/ENOSPC覆写仅完整旧版或新版。 | R1c/R4 |
| G0 / DUR-02 | 跨进程第二写者Busy且哈希不变，释放后可重试。 | R1c |
| G0 / DUR-03 | 恢复预演、只读安全重放、副作用不盲重跑、工具配对。 | R4 |
| G1 / UX-01 | 无网络/迁移副作用的help快路径；零踢出首跑、未知命令不发模型、遥测默认关闭。 | R1b/R2 |
| G1 / UX-02 | 非CSI-u危险审批可确认；总是允许有效；带意见拒绝能纠偏。 | R1b/R2 |
| G1 / UX-03 | CPO静态严格零违规及真实异常路径无残影/裸stderr污染。 | R1b/R6 |
| G1 / CJK-01 | 中文解析/检索/记忆/词级Diff/LoopGuard/IME与Token估算。 | R2/R3 |
| G2 / SDK-01 | 新Profile无需改Loop；权限收窄，profile_hash漂移拒绝续跑。 | R4 |
| G2 / ORCH-01 | 真实创建聚焦、隔离委派、实时进度、审批与四段回执。 | R4 |
| G2 / CTX-01 | 线缆层有效记忆仅注入请求、不重复/不写权威历史，引用变化后失效。 | R3/R4 |
| G2 / CTX-02 | A→B→A私有信息不串入Provider，原时间线完整。 | R4 |
| G2 / CTX-03 | 满窗PTL/压缩脱困和可编辑handoff新Run。 | R2 |
| G3 / PTC-01 | ≥20次聚合任务的输入Token降≥50%，越权读被拦截；缓存性能另测。 | R3 |
| G3 / ACP-01 | Server/Client会话、权限、取消、幂等及Child Session不越权。 | R3 |
| G3 / WORK-01 | 3并发隔离Worker与合并后独立验收，失败不得Accepted。 | R4 |
| G3 / VER-01 | 单列缺证据/测挂/版本变化/旧回执/只读Reviewer等反例。 | R4 |
| G4 / DESK-01 | 在线真实Tauri能力、Sidecar强杀/只读/水位恢复、Diff批注与Undo。 | R3 |
| G4 / REM-01 | 真实SSH断连>60s、零入站Worker、补丁拉回并应用再验。 | R4/R5 |
| G5 / COMP-01 | 既有普通编码/认证/恢复、旧协议/数据迁移回滚、真实模型回归。 | R6/评测轨 |

**编号待统一：** PRD §12.2 的表格只有21个显式行级场景，`VER-01` 嵌在 `WORK-01` 成功标准中；Phase IV §五把它单列，口径为22。本文按22个验收身份分别留证，**不据此篡改PRD**。PRD指标表提到的 `SEC-01..05` 与正式表 `SEC-01..03` 也需在 R0登记对齐，未定义编号不能算通过。

`--help` 的 PRD核心门为<15ms，最终性能目标为P95<10ms；应分别留测量条件和结果，不混作同一阈值。

### 9.2 不止22个场景：横向发布约束

- CPO八红线：无残影、三段式人话报错、超过300ms有反馈与取消、不盲签/隐私默认关闭、无空壳、CJK/i18n、七类环境、PM体验复评。
- 七类实机：Apple Terminal、tmux+SSH、Wayland/Docker root、Windows/PowerShell、NO_COLOR、60列、企业HTTPS代理+私有CA；平台交叉编译不能替代实际运行。
- Rust全目标与Clippy、架构5项、严格WASM7项、桌面隔离/i18n、各语言SDK、独立云仓测试及部署；当前例外和跳过必须逐项披露。
- 动态模型、集群工作流与提示词门禁（`MAW-01..12`，见 [规格 §7](../specs/KIANA_MODELS_AGENTS_WORKFLOW_PROMPT_SPEC.md#7-可判定验收标准maw-01--maw-12)）：增量 Patch 逐条容错、动态发现与 Preflight、`high`/`xhigh`/`max` 线缆递增无塌陷、Agent 精确执行与 Work 创造力/Ultra-Work 隔离、Worktree 异构集群与运行期热编辑 DAG、双层锁 `RoleCharter` 与 `DYNAMIC_BOUNDARY` 前缀缓存稳定性。
- UI/UX 与全功能 IDE 门禁（`UI-01..12`，见 [UI/UX 规格 §9](../specs/KIANA_UIUX_IDE_TUI_SPEC.md#9-可判定验收标准ui-01--ui-12)）：首屏零摩擦可用、透明三问 10 秒可读、Monaco+`kiana-lsp` 真实语义跳转与重构、`@pierre/diffs` 真实文件留拒与 Undo、`ghostty-web` 终端、TUI `ExecCell`+`BottomPane` 与原生复制、MIT/Apache-2.0 归属与零上游品牌残留。
- 公司级发布治理与 Go/No-Go 放行清单（见 [版本发布切分与工程治理规范](../release/RELEASE_ROADMAP_AND_GOVERNANCE.md)）：涵盖主干分支保护与 `CHANGELOG.md`、Design System Component Lab 与 Dogfooding 闭环、`gate-check.yml` 补全（桌面隔离/i18n/37-crate Clippy/Desktop/SDK/`cargo-audit`·`cargo-deny`）、三平台真机与大仓性能压测、macOS 公证/Windows 签名/CSP 评审/SBOM/许可扫描、以及 `kiana doctor --bundle` 一键脱敏诊断包。
- 云/P2P/PWA/IM/Hub须另有产品场景表：真实设备直连/回落、本机二次授权、跨端审批、WIP、离线合并、账务、多端时间线、真实急停耗时、发布/安装/信任。它们不是22项之外可以遗漏的“可选演示”。

### 9.3 每项最小证据包

`需求ID → 精确任务/Owner → 代码入口 → 测试/产品路径 → 受检版本 → 命令/退出码/实际结果 → 原始证据摘要 → 独立审阅 → 已知例外`。

- 同时记录两个仓库的 HEAD 与 dirty内容摘要；不能只写HEAD，因为大量成果尚未提交。
- 记录工具链、依赖/环境、二进制及夹具摘要；模型实验额外记Provider/物理模型/思考档位/价格与真实usage。
- 测试过滤集必须非空；失败、ignored、EPERM、未执行与FLAKY分栏，不能删除用例或过滤后宣布全套通过。
- 旧认证checker要求干净tree/受控CI时，dirty快照只是本地验证证据，不能冒充认证；提交/封版方式须另获授权。

### 9.4 未来验证命令参考（本次未运行）

以下仅为后续工程任务的核对入口，执行前读取当前脚本/包说明并确认参数、磁盘和平台；不在文档整理时启动。

```text
# 切片：先单crate，再按实际依赖补消费方与产品测试
cargo check -p <crate> --all-targets
cargo nextest run -p <crate>
cargo test --doc -p <crate>
cargo clippy -p <crate> --lib --bins --no-deps -- -D warnings
cargo fmt --check -p <crate>

# 静态红线：新增为零与全量为零分别记录
python3 scripts/check_architecture.py --check-ratchet --check-dag --check-docs --check-hygiene --check-serde
python3 scripts/check_cpo_redlines.py --check
python3 scripts/check_cpo_redlines.py --strict
python3 scripts/check_wasm_portability.py --strict-all
python3 scripts/check_desktop_isolation.py
python3 scripts/check_i18n_catalog.py

# 联合点：先评估磁盘与构建资源，TUI 颜色快照需 COLORTERM=truecolor，不能把执行该命令等同发布全部PASS
cargo build -p kiana-env
COLORTERM=truecolor cargo nextest run --workspace --profile ci
cargo clippy --workspace --lib --bins -- -D warnings

# 以下独立子工程从主仓根目录分别检查，子shell不改变外层工作目录
cargo check --manifest-path desktop/src-tauri/Cargo.toml
(cd desktop/ui && npm test)
(cd sdks/typescript && node --test tests/*.test.ts)
python3 -m unittest discover -s sdks/python/tests -v
(cd ../kiana-cloud && npm test && node web/build.mjs --check)
```

根workspace测试不覆盖这些独立子工程。不得通过放宽棘轮、重新初始化更高基线或自动更新快照来“修绿”。

<a id="评测与研究假设"></a>
## 10. 评测与研究假设

### 10.1 三方评测：历史成果与剩余工作

[三方执行计划](plan/KIANA-CODEX-CLAUDE-CODE-EVAL.md)独立于Phase IV。2026-12-04T03:38:10Z [摘要快照](logs/three-way-summary.md)记录：

- 正式900席中711终态、189待终结；681可判、523按时通过、30结果不可判。
- 任务切换432席、大型工程108席已封存；仓库修复仍需逐身份对账。切换阶段/用量表各有独立采样时间，不能强拼为同时点。
- Work内部消融另登记360席，摘要记原始派发0、可核对终态0；这不是已完成的360次实验。
- 没有预注册跨轨总榜权重，不能宣称整体胜出；网关估价/已知下界不等于实付，必须保留计量覆盖与不可判分母。

后续顺序：核对原900身份和缺失/剔除 → 封存 → 按登记跑消融 → 发布按场景/模型的配对、成本和失败报告。文档显示“已停/自动等待服务”不证明当前进程状态；恢复/停止/扩容/付费调用均不是本次整理授权。

### 10.2 三类实验不要混称同一批消融

| 实验 | 问什么 | 当前可用依据 / 下一步 |
|---|---|---|
| 旧D2四臂 | C1/C2/C3上下文与动态路由的独立作用 | 历史设计与框架保留；与新PM路线逐项映射，旧端点的晋升不能外推新配置。 |
| PM v2单因子 M0→M1→M2a/b/c→M3 | 每加一个组件是否有净收益 | 代码/框架已有报告；逐档同模型、同任务、同全链路预算和墙钟配对，未打赢不晋升默认。 |
| PRD §12.3三臂 | 单Agent vs PM+单Worker vs PM+按需并行+PTC | 以独立验收、误判完成、回归破坏、全链路Token/费用/耗时决定产品价值；不能只看PM上下文变短。 |

OQ-01（PM是否优于单Agent）、OQ-02（确定性/模型抽象边界）、OQ-03（并发/Sub-PM阈值）、OQ-04（弱模型PTC成功率）、OQ-05（非Git观察失效）均保持待实证。新增组件若成本/耗时恶化超过PRD证伪红线且无质量增益，应缩减或回退，不叠加补丁解释“必然有效”。

<a id="决策风险与延期范围"></a>
## 11. 决策风险与延期范围

### 11.1 已有决策与仍需核对的冲突

| 项目 | 当前处理 |
|---|---|
| 动态模型、真 Ultra 与 Work→Agent 集群架构 | 2026-12-04 明确修订：① 静态模型目录降级为离线种子，全面开放增量 Patch 逐条容错、动态发现与可视化 CRUD，彻底修复 `Xhigh`/`Max` 塌陷；② Agent 模式承载 Codex+ClaudeCode+Orca（MIT）动态可编辑子代理集群与工作流（精确执行，Ultra=纯模型最高档）；③ Work 模式统一调用 Agent 模式执行（PMP 治理 + 创造力 + 专属 Ultra-Work 复合策略 + 双层锁 `RoleCharter`）并采用 7 层 KV-Cache 友好 System Prompt；详见 [动态模型、集群工作流与提示词规格](../specs/KIANA_MODELS_AGENTS_WORKFLOW_PROMPT_SPEC.md)。 |
| 系统提示词语言策略与 `billion-context` 上下文折叠借鉴 | 2026-12-06 明确修订：① 系统提示词正文保持**英文单一真源**（不翻译多套正文，防协议枚举走样与缓存前缀击穿），通过位于 `DYNAMIC_BOUNDARY` 之下的 `<output_language>`（含默认 `auto` 跟随用户输入语言，透传至主会话/Work PM/Fleet）控制回答语言，并在 Context X-Ray 展示层做 `en`/`zh-CN` i18n；② v1.0（`AF-S4`）先行吸收 `billion-context` 摘要工艺快赢（防旧指令复燃、`Open objectives` 跨代透传、丢弃项功能摘要、源语言保持）与 4 类 Cache Miss 归因；③ v1.1（`R3a-Fold`）在 `kiana-compaction` 原生 Rust 实现模型驱动分层增量折叠内核（含 `decompress-to-file` 与 Fold Economics，**不搬**外挂 MITM 代理，**不替代** `WorkStore`/`Facts` 权威账本与精确代码检索），经 `kiana-evals` 同预算消融打赢后再晋升默认；若直接复用/移植 `billion-context`（MIT + 附加产品出处标注条款）代码，须在首页/文档/关于页显著署名。 |
| 桌面 IDE 边界与 UI/UX 换壳 | 2026-12-04 明确修订原 PRD“不做 IDE”的非目标：仍不做重型 Electron IDE、不自研语言引擎，但将 Desktop 升级为基于 OpenCode（MIT）+ Monaco + 共享 `kiana-lsp` + `@pierre/diffs` + `ghostty-web` 的 JetBrains Islands 风格全功能 IDE，与 TUI 共用四层透明驾驶舱；详见 [UI/UX 与 IDE/TUI 规格](../specs/KIANA_UIUX_IDE_TUI_SPEC.md)。 |
| 云仓位置 / EasyTier形态 | Phase IV已记录独立云仓与可选托管无TUN Sidecar；不继续按旧主仓`cloud/kiana-worker/`施工。 |
| 本地主PM、云唯一PM与离线模式 | PM v2本地常驻设计和云账号唯一权威须明确适用模式、epoch/fencing、离线分支合并；不能同时有两个可写主脑。 |
| 四区D2与两区CLM | 两区是新的PM工作台组织；继续复用版本/授权/预算/验收不变量，逐入口证明唯一最终编译，不按文件名称判定替代完成。 |
| 遥测默认态 | Phase I曾记录Essential默认；PRD要求默认关闭且显式同意后开启。新产品目标按PRD执行，须有迁移/设置/UI证据，不从旧总账推断已改。 |
| 配置层/CLI/退出码 | 九层到11+1、实际目录变量、`-c`/`-o`历史语义、`0/2/3/4/5/130`与旧work/auth例外须做兼容矩阵；不能直接复制PRD示例覆盖现行契约。 |
| 同名审计ID漂移 | 例如[W20-S15任务](slices/W20-S15_task.md)将`PM-DUR-04`指向fsync、`06`指向文案，而[原PM审计](../../reports/crate-pm-audit/kiana-durable.md)/PRD对应为`04`文案、`06`fsync。R0按原需求含义对齐，记录映射修正，不按任务标签直接销账。 |
| 旧R6–R15决策 | [原总计划§7](plan/00-MASTER-PLAN.md)、[11-28决策](../implementation/kiana-v1/PHASE-A-DECISIONS-2026-11-28.md)、[11-29决策](../implementation/kiana-v1/STAGE-B-DECISIONS-2026-11-29.md)保留；先查已决记录，再仅问尚未定/确需变更项。 |
| 发布外部资源 | macOS/Windows真机、签名/公证、更新源、SDK发布身份、Cloudflare/Docker、IM账号、new-api计费和企业代理环境需登记Owner与可用时间。 |
| 证据时效 | 旧Gate认证、Phase I–III Grand Gate、最新局部报告均绑定各自版本；统一当前快照后才可联合声明。 |

[ADR-W01–W14索引](../adr/README.md)已覆盖Work事务、写锁、Context、默认安全、身份、Worktree、后台、严格验收、Proxy、PTC、ACP、Memory、Cloud和审计。下一步是逐项落实与验证，而非再生成同主题ADR；改变决定时新增明确修订与迁移。

### 11.2 旧“不做”清单的续接

- 已被新PRD及 2026-12-04 修订正式纳入的方向：远控/移动、记忆增强、独立验收、Hub、Shell补全、正式schedule入口、以及 **Agent 模式动态可编辑子代理集群/共享任务板/有界邮箱/工作流 DAG**（见 [动态模型、集群工作流与提示词规格](../specs/KIANA_MODELS_AGENTS_WORKFLOW_PROMPT_SPEC.md)，不再按旧排除项拒做）。
- 仍需单独决策、不得静默偷换：无边界跨会话任意消息总线、模型任意无沙箱脚本编排代理、无护栏的模型侧通知/结束/等待工具。
- 保持延期/条件化：D5收益扩展、D7四个企业平台模块、旧WP24明确deferred的认证项、自进化未经holdout晋升部分。跨端需求不自动豁免其门禁。
- 保持非目标：重型闭源云RAG、强制上传源码、自研 Electron IDE 或自研语言引擎（Tauri 轻量壳 + Monaco + 共享 `kiana-lsp` 的 JetBrains 风格 Agent 原生 IDE 见 [UI/UX 规格](../specs/KIANA_UIUX_IDE_TUI_SPEC.md)）、盲建crate/平行runtime、缺证据时宣称短上下文或多代理必胜。
- MEMORY自由Markdown、companyAnnouncements、显示类长尾键、原地暂停、跨命名空间静默迁移等旧取舍逐项查[覆盖审查](plan/01-COVERAGE.md)。新Memory容错不等于所有旧格式自动兼容；变更持久契约仍需版本化。

<a id="派工与维护规则"></a>
## 12. 派工与维护规则

### 12.1 今后每个任务的最小格式

```text
ID：复用已有Wxx-子片，集成补片另加唯一后缀，禁止与WPxx混号。
来源：产品条款/ADR + crate::审计ID + 原WP/D/历史报告。
现状：已实现入口、未接线处、已验证版本、未知项；明确不重复做什么。
Owner：唯一状态/协议/代码Owner；精确可写文件清单、消费方和依赖。
验收：逐条可判定断言 + 非空测试集 + 真实产品路径 + 安全/失败反例。
迁移：落盘/协议兼容、备份/回滚、旧数据和旧客户端检查。
交付：代码/测试/文档、四段回执、原始证据、独立审查与剩余事项。
```

### 12.2 单一进度维护点

1. 本文维护产品范围、当前主要阻塞、执行顺序、里程碑和发布状态；**不再往旧11-28路线图写“当前下一刀”**。
2. [切片台账](PROJECT-EXECUTION-LEDGER.md)维护文件身份、任务/结果/基线入口、报告缺口与计划尚未实例化范围；新增拆片先记录父子覆盖关系。
3. [审计需求台账](PROJECT-REQUIREMENTS-LEDGER.md)维护全部`crate::ID`，后续逐条补`任务→测试→证据→状态`；不能只把整crate或整Wave涂绿。
4. 原WP、D、v2、日期化计划和历史总账保留，不回写成仿佛当时就已知今天状态；后续纠正注明日期、证据和取代关系。
5. 结果报告由独立审查和同版本实跑确认后，才晋升相应验收状态；局部完成则明确调用方/接线Owner，不留“双方以为对方做了”的联合AC。
6. 评测摘要是滚动快照；公开长期结论引用已封存报告/身份摘要，不把ignored日志目录作为唯一耐久证据。独立云仓的报告须带双仓版本。
7. 每个里程碑收口更新本文§1/§7/§8、相关台账和入口索引；范围变更先改规格/ADR，再改排期。没有资源和剩余量基线之前，不重新许诺固定完成日期。

**最近一次整理（2026-12-04）：**接入 [UI/UX、全功能 IDE 与 TUI 同构规格（U0–U4）](../specs/KIANA_UIUX_IDE_TUI_SPEC.md)、[动态模型、真 Ultra、Agent 集群工作流与分层提示词规格（M0 / AF）](../specs/KIANA_MODELS_AGENTS_WORKFLOW_PROMPT_SPEC.md)、[v1.0 可直接派工切片总表](plan/2026-12-04-V1-UIUX-AND-RELEASE-EXECUTION-PLAN.md) 与 [版本发布切分与专业工程治理规范（v1.0 / v1.1 / v2.0）](../release/RELEASE_ROADMAP_AND_GOVERNANCE.md)，完成三大版本切分与 v1.0 全链路细化；本次未执行构建、测试或验收。

**增量修订（2026-12-06）：**补充系统提示词英文单一真源 + 动态区 `output_language`（含 `auto` 与全角色透传）+ Context X-Ray 展示层 i18n 规范；在 v1.0 增设 `AF-S4`（主会话 7 层 Prompt 正式切换 + 吸收 `billion-context` 摘要防复燃/源语保持快赢 + 轻量 Cache Miss 归因）；在 v1.1 `R3a` 规划原生 Rust 模型驱动分层增量折叠内核（`R3a-Fold`，经 `kiana-evals` 消融晋升，严守 MIT 附加产品署名边界）。本次仅修订计划与规格文档，未执行构建或测试。
