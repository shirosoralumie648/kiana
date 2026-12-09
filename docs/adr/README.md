# Kiana 架构决策记录

下表覆盖 Master PRD v2.2 §14.2 的 14 项强制前置决策。每份 ADR 均给出当前源码落位、拟实施的约束、迁移和回滚路径，以及相应的验证门禁。发布结论以 PRD §12.2 的真实产品路径及留存证据为准。 [Master PRD v2.2](../specs/KIANA_MASTER_PRD_v2.md#142-强制前置-adr-决策清单实施前写入-docsadr)

| ADR | 决策主题 | 主要落位 | 主要 PRD 依据 |
| --- | --- | --- | --- |
| [ADR-W01](ADR-W01.md) | WorkStore 单写 Owner、Protocol v3 和 Durable 事务迁移 | `kiana-session`、`kiana-durable`、`kiana-headless-protocol`、`kiana-rpc-print` | §5.1–5.2、§5.5、§11.2 |
| [ADR-W02](ADR-W02.md) | 跨进程 Session 写锁、进程身份与遗留锁回收 | `kiana-core`、`kiana-session-core`、`kiana-session` | §5.5、§11.2、`DUR-01` / `DUR-02` |
| [ADR-W03](ADR-W03.md) | 单一 Context Compiler、临时上下文与 A→B→A 隔离 | `kiana-session`、`kiana-agent-core`、`kiana-ai` 及各产品入口适配 | §3.1、§6.1、`CTX-01` / `CTX-02` |
| [ADR-W04](ADR-W04.md) | 默认安全态、Workspace Trust、MCP 物理隔离与 TS Parity 迁移 | `kiana-config`、`kiana-permissions`、`kiana-sandbox`、`kiana-mcp` | §3.2、§8.1–8.3、`SEC-01`–`SEC-03` |
| [ADR-W05](ADR-W05.md) | Work / Run / AgentProfile 身份、哈希与续跑 | `kiana-session`、`kiana-json`、`kiana-durable` | §5.1–5.2、`SDK-01` |
| [ADR-W06](ADR-W06.md) | 模型工具和显式委派、Worktree 与共享构建缓存 | `kiana-session`、`kiana-permissions`、`kiana-hooks`、`kiana-sandbox` | §5.3、§11.1、`ORCH-01` |
| [ADR-W07](ADR-W07.md) | 后台 Worker、远端监管、断线保活与孤儿清理 | `kiana-session`、`kiana-durable`、`kiana-env`、`kiana-env-client` | §5.5、§9.4、§10.3、`REM-01` |
| [ADR-W08](ADR-W08.md) | 严格独立验收、组合版本与人工例外 | `kiana-session`、`kiana-durable`、`kiana-headless-protocol` | §5.2、§5.4、`WORK-01` / `VER-01` |
| [ADR-W09](ADR-W09.md) | 受管 Loopback Proxy、包仓预设与企业代理 | `kiana-sandbox`、`kiana-core`、`kiana-permissions` | §8.3、§10.1、`SEC-03` |
| [ADR-W10](ADR-W10.md) | Wasm PTC 缓存、预算、降级和异步审批 | `kiana-codemode`、`kiana-builtin-extensions`、`kiana-session` | §7.1、§11.1、`PTC-01` |
| [ADR-W11](ADR-W11.md) | 双向 ACP v1/v2 与 Protocol v3 控制面桥接 | `kiana-rpc-print`、`kiana-headless-protocol`、`kiana-host`、`kiana-desktop-core` | §3.1、§9.1、`ACP-01` |
| [ADR-W12](ADR-W12.md) | 四层记忆、引用核验、衰减与待审写入 | `kiana-memory`、`kiana-session`、`kiana-sdk`、独立云仓 | §6.1、§6.4、`CTX-01` / `CJK-01` |
| [ADR-W13](ADR-W13.md) | 独立云主 PM、双部署、单账号计费与多设备 Mesh | 独立云仓、`kiana-sdk`、`kiana-rpc-print`、`kiana-host`、`kiana-env` | §9.3–9.5、§11.3、`REM-01` |
| [ADR-W14](ADR-W14.md) | 本地审计数仓、签名收据、脱敏和用量留存 | `kiana-session`、`kiana-telemetry`、`kiana-coding-agent`、`kiana-rpc-print` | §6.1、§8.2、§10.4、§11.3 |

## 基础决策与源码基线

- 后台任务、子代理、定时任务及跨进程恢复沿用唯一的 Durable 调度和事务底座。 [Durable ADR](durable.md)
- 历史 Work 编排 ADR 的事件和持久化机制可作参考。其旧 Work 身份模型已由 Work 域模型取代。 [Work 编排 ADR](work-orchestration.md) · [Work 域模型](../implementation/kiana-v1/WORK-DOMAIN-MODEL.md)
- 主仓以根工作区登记的 37 个 crate 和其依赖方向为准。独立云部署以相邻仓库 `kiana-cloud` 的规格及 `worker/` 源码为准。 [工作区清单](../../Cargo.toml) · [架构](../../ARCHITECTURE.md) · [独立云架构](../../../kiana-cloud/docs/ARCHITECTURE_AND_PRD.md)
