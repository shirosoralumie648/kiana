# Slice `W20-C1`: `kiana-cloud` Phase 1A — 原版 `new-api` 单用户独立计费绑定 + 4 道防烧钱护栏

## 1. 严格边界与禁令
- **工作仓库**：`/home/ctyun/code/kiana-cloud`（独立零 npm 依赖 TypeScript/Node 仓库，**禁止修改 `/home/ctyun/code/kiana` 内任何代码文件**，仅将最终中文结果报告写入 `/home/ctyun/code/kiana/docs/plans/slices/W20-C1_result.md`）。
- **唯一可修改路径**：
  - `/home/ctyun/code/kiana-cloud/worker/src/user_billing.ts`（新建）
  - `/home/ctyun/code/kiana-cloud/worker/src/upstream_gateway.ts`
  - `/home/ctyun/code/kiana-cloud/worker/tests/user_billing.test.ts`（新建）
  - `/home/ctyun/code/kiana/docs/plans/slices/W20-C1_result.md`
- **绝对禁止修改**：`/home/ctyun/code/kiana-cloud/worker/src/index.ts`（避免与并行云端切片冲突，留待下一批统一路由接线）、`deploy/`、`web/`、`self_host/`、`hub/`；禁止引入任何 npm 依赖；禁止任何 `git` 写操作。
- **权威参考**：阅读 `/home/ctyun/code/kiana-cloud/docs/ARCHITECTURE_AND_PRD.md`、`/home/ctyun/code/kiana/docs/specs/KIANA_MASTER_PRD_v2.md` §9.3.2 及 `/home/ctyun/code/kiana-cloud/worker/src/upstream_gateway.ts`。

## 2. 核心设计清单
1. **每用户独立 `new-api` User Token 加密绑定（不魔改原版 `new-api` 内核）**：
   - 在 `worker/src/user_billing.ts` 中设计 `UserBillingStore` 与 AES-256-GCM 静态加密存储（基于 Web Crypto `crypto.subtle`，使用服务端主密钥派生独立加密密钥 + 随机 96-bit IV，绝不明文落盘或回显明文 Token）：
     - 支持为每个 `user_id` 绑定/轮换/解绑其独立 `new-api` User Token（及可选 BYOK 个人上游配置）；
     - 支持新用户自动签发受限体验金配额（Starter Trial Credit，可配置上限与过期时间，防止刷号滥用）；
     - 支持用户显式切换计费轨道：`billing_mode: "official_pool" | "byok"`（零供应商锁定）。
2. **4 道防烧钱护栏（Work 级硬帽与透明省钱归因）**：
   - `estimateWorkCost(plan)`: 派发重任务前给出预估费用区间（min/max USD & CNY 参考）；
   - `WorkBudgetGuard`：单 Work 无人值守默认预算硬帽（默认 `$1.00`，可按用户/策略收紧）：
     - 达 **80%** 输出结构化 `budget_warning` 预警事件；
     - 达 **100%** 强制硬拦截继续发包并返回 `budget_hard_cap_reached`（附可触发体面总结的 `final_summary_only: true` 信号）；
   - `BillingSummary`：完工账单明确统计 `raw_cost_usd`、`actual_cost_usd`、`prompt_cache_saved_usd` 与 `ptc_saved_usd` 省钱归因；
   - 在 `worker/src/upstream_gateway.ts` 中增加按当前用户解析上游凭据的干净入口（如 `resolveUpstreamCredentialsForUser` / 支持注入 `UserBillingStore`），优先使用该用户独立的解密 Token 或 BYOK 凭据，保持既有全部测试 100% 向后兼容！

## 3. 验收命令（全部必须退出 0）
```bash
cd /home/ctyun/code/kiana-cloud && npm test
cd /home/ctyun/code/kiana-cloud && node --test worker/tests/user_billing.test.ts
```
- 完成后将中文结果报告写入 `/home/ctyun/code/kiana/docs/plans/slices/W20-C1_result.md`。
