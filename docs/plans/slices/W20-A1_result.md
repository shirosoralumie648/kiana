# W20-A1 强制前置 ADR 结果报告

2026-12-03，`integration-hardening` 工作区。

**文档交付完成，任务指定的两条验收命令均退出 `0`。** 新增 ADR-W01 至 ADR-W14，覆盖 Master PRD v2.2 §14.2 全部前置决策。每份记录有状态、背景与约束、架构决策、备选方案与权衡、代码落位与不变量、兼容性与回滚、可执行验证门禁七个栏目。 [ADR 索引](../../adr/README.md) · [任务说明](W20-A1_task.md)

## 交付内容

| ADR | 已记录的决策 |
| --- | --- |
| [W01](../../adr/ADR-W01.md) | WorkStore 单写 Owner，Protocol v3 命令的 CAS 与幂等结果，Durable 事务、恢复和迁移栅栏。 |
| [W02](../../adr/ADR-W02.md) | 前台 JSONL 与 Durable 目录的两类租约，Rust 1.97 文件锁、`process_start_token` 遗留回收及平台耐久条件。 |
| [W03](../../adr/ADR-W03.md) | CLI、RPC、ACP、Desktop、SDK、子代理与内部模型调用的编译入口，请求临时层、发送校验和 A→B→A 线缆隔离。 |
| [W04](../../adr/ADR-W04.md) | `proceed-in-sandbox`、Workspace Trust、`denyRead`、stdio MCP 凭据隔离及历史 TS Parity 测试迁移。 |
| [W05](../../adr/ADR-W05.md) | Work、Run、Profile 的版本绑定，规范哈希与无摘要或漂移记录的续跑处置。 |
| [W06](../../adr/ADR-W06.md) | `task` 最小权限，显式委派的授权收窄，隔离 Worktree 和按信任域共享 `CARGO_TARGET_DIR`。 |
| [W07](../../adr/ADR-W07.md) | 独立 Worker 监管、远端断线续传、资源预算、恢复对账与孤儿进程清理。 |
| [W08](../../adr/ADR-W08.md) | `Unverified` 到 `NeedsRepair` / `Blocked` 的分类，组合版本独立重验和单列审计的人工特批。 |
| [W09](../../adr/ADR-W09.md) | Loopback Proxy、TLS 透传、DNS 隔离、包仓预设及企业代理与私有 CA 级联。 |
| [W10](../../adr/ADR-W10.md) | 本机 Cranelift 盘缓存、CPU 和内存预算、弱模型降级及异步宿主审批。 |
| [W11](../../adr/ADR-W11.md) | 双向 ACP v1/v2、`Thread → Turn → Item`、Child Session 权限与统一 Owner。 |
| [W12](../../adr/ADR-W12.md) | 四层记忆、`EnvCapabilityCard`、引用索引与 JIT 校验、28 天衰减、写入回执和 Pending 审批。 |
| [W13](../../adr/ADR-W13.md) | Cloudflare Worker 与 Node/SQLite 目标双部署、`wasm32` 账号云主 PM、原版 `new-api` 单账号计费、443 WSS 和可选 EasyTier `--no-tun`。 |
| [W14](../../adr/ADR-W14.md) | `ContextRevision`、审批、签名 `ToolReceipt` 及用量的本地投影、脱敏、配额和轮转。 |

## 源码核对与实施边界

- 依据 Master PRD v2.2、主仓架构、两份基础 ADR 与独立云仓架构，核对当前源码路径、符号和所有权。以根 `Cargo.toml` 度量，工作区有 37 个 crate。 [Master PRD](../../specs/KIANA_MASTER_PRD_v2.md) · [架构](../../../ARCHITECTURE.md) · [Durable ADR](../../adr/durable.md) · [Work 编排 ADR](../../adr/work-orchestration.md) · [独立云仓规格](../../../../kiana-cloud/docs/ARCHITECTURE_AND_PRD.md)
- 当前源码已有 v3 Durable 账本、Session 写租约、会话上下文投影与部分请求 attestation、ACP 服务端和云端 Mesh 基础。ADR 明确记录待实施或发布验证的部分，包括持久命令幂等的完整收口、全部产品入口的请求编译、受管代理传输、Cranelift 盘缓存、外部 ACP Client、独立 Node/SQLite 服务、Wasm 云主 PM、账号计费自动绑定和 EasyTier 托管。
- PRD 未给出具体值的地方，ADR 补充了实施设计，包括 W05 的 v2 哈希编码、W06 的缓存信任分区、W10 的本机缓存格式和每 VM 默认 256 MiB 线性内存硬帽，以及 W14 的 30 天 / 64 MiB（上下文与用量各自）和 90 天 / 128 MiB（审批与签名收据合计）留存。上述数值、格式与边界随相应实现门禁验证。

## 指定验收

在仓库根执行任务原命令。

```bash
python3 scripts/check_architecture.py --check-docs
python3 - <<'PY'
from pathlib import Path
adr = Path("docs/adr")
missing = [f"ADR-W{i:02d}.md" for i in range(1, 15) if not (adr / f"ADR-W{i:02d}.md").is_file()]
assert not missing, f"Missing ADRs: {missing}"
assert (adr / "README.md").is_file()
print("All 14 ADRs + README verified.")
PY
```

| 命令 | 退出码 | 输出 |
| --- | ---: | --- |
| `python3 scripts/check_architecture.py --check-docs` | `0` | `[PASS] docs`，`Architecture checks: PASS (1/1)` |
| 任务给定的 Python 文件清点 | `0` | `All 14 ADRs + README verified.` |

补充静态核对通过。14 份 ADR 各有七个指定栏目，索引逐项对应，319 个本地链接有效，71 个被引用的 Cargo 集成测试目标和 37 个工作区成员均存在。Rust 测试、操作系统真机测试和云端联调留待对应实施阶段。产品发布门禁仍为 `UNVERIFIED`。

本切片写入范围为 `docs/adr/ADR-W01.md` 至 `docs/adr/ADR-W14.md`、`docs/adr/README.md` 和本报告。工作区原有大量变更，实施期间另观察到 `kiana-env`、`kiana-json`、`kiana-sandbox` 等路径的并行更新。Git 仅用于读取状态和核对范围。
