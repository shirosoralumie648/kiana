# Slice `W20-A1`: 补齐 Master PRD v2.2 全部 14 项强制前置 ADR（`docs/adr/ADR-W01..W14.md`）

## 1. 严格边界与禁令
- **唯一可修改路径**：`docs/adr/ADR-W01.md` .. `docs/adr/ADR-W14.md`、`docs/adr/README.md` 与结果报告 `docs/plans/slices/W20-A1_result.md`。
- **绝对禁止修改**：任何代码文件、`Cargo.toml`、`Cargo.lock` 或其他文档；禁止任何 `git` 写操作。
- **权威输入源**：完整阅读 `docs/specs/KIANA_MASTER_PRD_v2.md`（尤其是 §14.2 14 项 ADR 清单、§3/5/6/7/8/9/10/11/13）、`docs/adr/durable.md`、`docs/adr/work-orchestration.md`、`ARCHITECTURE.md` 以及 `/home/ctyun/code/kiana-cloud/docs/ARCHITECTURE_AND_PRD.md`（只读参考）。

## 2. 核心交付清单
在 `docs/adr/` 下创建 14 份结构严谨、与仓库真实 37 Crates 符号及 `/home/ctyun/code/kiana-cloud` 架构精确对齐的决策记录（每份含：状态、背景与约束、架构决策、备选方案权衡、精确落位 Crates/模块与不变量、兼容性与回滚路径、可执行验证门禁），并创建索引 `docs/adr/README.md`：
1. `docs/adr/ADR-W01.md`：WorkStore 单一可写 Owner、Protocol v3 与 `kiana-durable` 事务边界及迁移路径；
2. `docs/adr/ADR-W02.md`：跨进程 Session 写锁租约实现细节（Rust 1.97 `std::fs::File::try_lock()` 跨 Linux/macOS/Windows 与 `process_start_token` 遗留锁回收）；
3. `docs/adr/ADR-W03.md`：单一强制 `ContextCompiler` 在 CLI / RPC / ACP / Desktop / SDK / Subagent 中的精确插桩点与 Ephemeral 注入契约（A→B→A 零泄露）；
4. `docs/adr/ADR-W04.md`：默认安全态切换（`proceed-in-sandbox` + Workspace Trust + `denyRead` + `KIANA_MCP_*` 物理隔离）对历史 TS Parity 测试的影响清单与迁移说明；
5. `docs/adr/ADR-W05.md`：Work、Run 与 `AgentProfile` 版本哈希（`profile_hash`）定义与续跑不匹配处理策略；
6. `docs/adr/ADR-W06.md`：`task` 工具与显式 `/delegate` / `/work` 委派权限收窄、Worktree 共享构建缓存（`CARGO_TARGET_DIR`）与威胁模型；
7. `docs/adr/ADR-W07.md`：后台 Worker 与 `kiana-env` 脱离用户前台会话后的进程监管、断线保活、资源配额与孤儿清理策略；
8. `docs/adr/ADR-W08.md`：严格模式下 `Unverified` → `NeedsRepair` / `Blocked` 的状态映射、组合版本再验收与人工特批审计例外规则；
9. `docs/adr/ADR-W09.md`：`kiana-sandbox` 受管 Loopback Proxy 架构（TLS 透传、防 DNS 泄漏、crates.io/npm/pypi 预设、与企业上游 `HTTPS_PROXY`/私有 CA 级联）；
10. `docs/adr/ADR-W10.md`：`kiana-codemode`（Wasm PTC）Cranelift 磁盘缓存格式、内存/CPU 配额、弱模型自动降级与同步穿透异步权限审批回调模型；
11. `docs/adr/ADR-W11.md`：双向 ACP v1/v2 与 Protocol v3 控制面桥接映射（`Thread → Turn → Item`、Child Session 权限不越界、避免两套分裂状态机）；
12. `docs/adr/ADR-W12.md`：`kiana-memory` 四层分域（`UserGlobal`/`ProjectShared`/`DeviceLocal`+`EnvCapabilityCard`/`EphemeralSession`）、代码引用 JIT 校验索引、28 天衰减与写入回执/Pending 审批流；
13. `docs/adr/ADR-W13.md`：`kiana-cloud`（Cloudflare Worker + 单容器 Node/SQLite 双模、`wasm32` 云主 PM、原版 `new-api` 单账号独立计费、443 出站 WSS + **EasyTier `--no-tun` 可选托管侧车** P2P 与本地安全主权边界）；
14. `docs/adr/ADR-W14.md`：审计数仓与脱敏策略（`ContextRevision`、审批日志、`ToolReceipt`、`--log-prompt-usage` 保留配额、红线脱敏与本地轮转）。

## 3. 验收命令（全部必须退出 0）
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
- 完成后将中文结果报告写入 `docs/plans/slices/W20-A1_result.md`。
