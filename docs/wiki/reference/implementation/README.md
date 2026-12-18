# 移植期实现记录

| 页面字段 | 内容 |
| --- | --- |
| 页面范围 | 2026 年 11 月 Kiana V1.1 移植期的设计裁决、威胁建模和测试快照 |
| 维护方式 | 仅当需要追溯原设计或解释代码注释时维护；不作为当前状态看板 |
| 当前事实来源 | 对应主题页、当前源码、公开 schema、迁移定义和当前验证证据 |
| 时效 | 下列带有 gate、阶段、测试数量、提交号或“已实现/未实现”的内容均绑定各自记录日期 |

## 页面目录

| 页面 | 记录内容 | 当前核对入口 |
| --- | --- | --- |
| [Approval Broker 与独立验证](APPROVAL-AND-VERIFICATION.md) | V1.1 审批与验收设计、当时的未实现清单 | [Work 生命周期](../../06-work-pm-lifecycle.md)、[安全与协议](../../07-safety-and-protocol.md) |
| [Architecture ADR](ARCHITECTURE-ADR.md) | 2026-11-10 的移植期工程裁决 | [架构与 crate 所有权](../../03-architecture.md)、[数据与记忆](../../08-data-and-memory.md) |
| [Context invariants](CONTEXT-INVARIANTS.md) | Work 上下文与请求编译器的 V1.1 设计快照 | [Work 生命周期](../../06-work-pm-lifecycle.md)、[会话与记忆](../../08-data-and-memory.md) |
| [Evidence matrix](EVIDENCE-MATRIX.md) | 截至 2026-11-11 的 gate 与测试记录 | [验证矩阵](../../12-validation.md) |
| [Gate contract](GATE-CONTRACT.md) | gate 记录格式与仓库检查器使用的约束 | [gate 检查器](../../../../scripts/check_gate_records.py)、[验证矩阵](../../12-validation.md) |
| [Migration and compatibility](MIGRATION-AND-COMPATIBILITY.md) | V1.1 时期的数据和接口兼容裁决 | [版本、发布与兼容性](../../13-release-and-compatibility.md)、当前迁移实现 |
| [Spec V1.1 delta](SPEC-V1.1-DELTA.md) | 移植期产品规格修订 | [Agent 与 Work 产品契约](../../product/agent-and-work-contract.md) |
| [Threat model](THREAT-MODEL.md) | V1.1 威胁范围和控制分析 | [安全与协议边界](../../07-safety-and-protocol.md)、根目录 `SECURITY.md` |
| [Work domain model](WORK-DOMAIN-MODEL.md) | 旧 Work 记录模型与迁移快照 | [Work 生命周期](../../06-work-pm-lifecycle.md)、当前账本类型和迁移 |

## 阅读规则

- 本目录不是当前实现状态页。历史状态、测试数量、提交号、gate 结论和“待实施”条目不能直接用于判断当前版本。
- `GATE-CONTRACT.md` 仅在脚本读取的记录格式和约束范围内继续生效。它末尾引用的历史阶段状态不代表当前 gate 状态。
- 有关当前 Work、审批、权限、恢复、UI 或发布行为的问题，先读上表的当前核对入口，再检查源码与当前证据。
- 这批历史文件用于解释仍被源码注释或检查器引用的迁移约束。修改历史材料时，不要把过时结论复制到产品指南或当前验收结论。
