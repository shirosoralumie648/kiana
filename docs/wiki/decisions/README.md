# 架构决策记录

本目录保留已作出的产品与架构决定、采用范围和兼容约束。决策被接受与功能已实现是两种状态。需要判断交付情况时，以当前代码、协议 schema、迁移和[验证矩阵](../12-validation.md)为依据。

用户已经定下、会影响很多改动的事，汇总在[长期决定](standing.md)，一页看完。被替代或废止的旧决定留在[已退役或替代的决定](retired.md)，可以查到原文和日期。

## 当前产品决策

| 记录 | 决定范围 | 阅读方式 |
| --- | --- | --- |
| [ADR-015](ADR-015-KIANA-NATIVE-PI-EXIT.md) | Kiana 按原生产品契约演进，不再以 Pi 行为兼容作为产品要求 | 已接受的产品方向；存量数据仍须兼容迁移 |
| [ADR-016](ADR-016-PORT-COMPLETE-OWN-PRODUCT.md) | 移植结束后按 Kiana 自有产品责任组织代码和说明 | 已接受的产品方向 |
| [ADR-017](ADR-017-SANDBOX-PLATFORM.md) | 平台沙箱的选择与降级边界 | 按安全页与实际运行后端核对 |
| [ADR-018](ADR-018-HEADLESS-CONTRACT.md) | 无头 CLI、协议和 SDK 输出契约 | 按协议 schema 与三个 SDK 核对 |
| [ADR-019](ADR-019-DESK-DISPATCH.md) | 工作台的单张派工卡、目录提示和系统汇报 | 适用于原生终端和本机网页，项目仍拥有执行和验收权 |
| [ADR-020](ADR-020-ACCOUNT-PM.md) | 账号管家、设备派工、存储和审批 | 对照[多设备运行路径](../17-account-pm.md)和两套部署测试 |
| [ADR-021](ADR-021-KIANA-IDE.md) | Kiana IDE 的 Code - OSS 上游、桌面核心、审批和事件恢复 | 对照 [Linux 安装包与真实窗口测试](../../../.github/workflows/ide.yml) |
| [ADR-022](ADR-022-LEGACY-WIDGETS.md) | 移除未承诺的旧界面组件兼容层 | 独立 UI 基础控件和 headless SDK 保留 |
| [ADR-023](ADR-023-CLOUD-EPHEMERAL-EXECUTION.md) | 云端临时执行环境（提议设计稿，默认关闭） | 仅设计稿，未批准实装、未实装；修订 ADR-020 与开通付费预算均待用户拍板（关联 #187、#552） |
| [ADR-024](ADR-024-ACCOUNT-LEDGER.md) | 本机管家记录与账号账本合并（#460 提案） | 未批准、未实现，当前部署和切换仍按 ADR-020 |
| [ADR-025](ADR-025-BALANCE-LEDGER.md) | 预付余额的串行记账、预占与恢复（#181） | 讨论提案，未批准、未实现 |

## Work 领域决策记录

ADR-W01 至 ADR-W14 是历史设计记录，最初对应已退出维护的 Master PRD v2.2。原 PRD 不在本 Wiki 中维护。每篇记录保留当时的约束、取舍和验收目标，其中实现程度不同。文中的“已决策”说明当时的设计决定，不表示所有目标都已完成或通过验收。

| 记录 | 主题 |
| --- | --- |
| [ADR-W01](ADR-W01.md) | WorkStore 的写入所有权与事务 |
| [ADR-W02](ADR-W02.md) | 跨进程会话写锁与恢复 |
| [ADR-W03](ADR-W03.md) | Context Compiler 与上下文隔离 |
| [ADR-W04](ADR-W04.md) | Workspace Trust、权限与沙箱 |
| [ADR-W05](ADR-W05.md) | Work、Run 与 Profile 身份及续跑 |
| [ADR-W06](ADR-W06.md) | 子代理委派、Worker 权限和 Worktree |
| [ADR-W07](ADR-W07.md) | 后台 Worker 与跨进程恢复目标 |
| [ADR-W08](ADR-W08.md) | 独立验收、候选版本与人工例外 |
| [ADR-W09](ADR-W09.md) | 受管网络代理与企业代理 |
| [ADR-W10](ADR-W10.md) | WASM PTC 缓存、预算与审批 |
| [ADR-W11](ADR-W11.md) | ACP 与控制面协议桥接 |
| [ADR-W12](ADR-W12.md) | 多层记忆、引用核验与同步边界 |
| [ADR-W13](ADR-W13.md) | 云端 PM、多设备部署与 Mesh |
| [ADR-W14](ADR-W14.md) | 本地审计、用量留存与脱敏 |

评审每项决策时，先读记录中的当前模块归属和实施说明，再追到代码与相应测试。若实现、协议或产品入口已变化，应更新记录的状态说明和所属主题页。

## 历史机制

- [Durable 设计记录](durable.md)记录持久任务、恢复和事务的演进背景。当前持久化所有权见[数据、会话与记忆](../08-data-and-memory.md)。
- [Work 编排设计记录](work-orchestration.md)保留已被后续 Work 域模型取代的早期机制。当前职责和生命周期见[Work 与 PM 生命周期](../06-work-pm-lifecycle.md)。
- [架构与 crate 所有权](../03-architecture.md)和[架构导览](../reference/ARCHITECTURE_OVERVIEW.md)描述当前结构。
