# Slice `W20-C6`: `kiana-cloud` 全链路合拢接线（Worker 路由/DO 持久态挂载 + Web PWA 面板挂载 + `build:web`）

## 1. 严格边界与禁令
- **工作仓库**：`/home/ctyun/code/kiana-cloud`（独立零 npm 依赖 TypeScript/Node 仓库，**禁止修改 `/home/ctyun/code/kiana` 内任何代码文件**，仅将最终中文结果报告写入 `/home/ctyun/code/kiana/docs/plans/slices/W20-C6_result.md`）。
- **允许修改路径**：
  - `/home/ctyun/code/kiana-cloud/worker/src/index.ts`
  - `/home/ctyun/code/kiana-cloud/worker/src/durable_session.ts`
  - `/home/ctyun/code/kiana-cloud/worker/src/worker.ts`（如需补充 DO binding/env 字段）
  - `/home/ctyun/code/kiana-cloud/worker/src/self_host/server.ts`（如需透传新增环境变量/DO 绑定）
  - `/home/ctyun/code/kiana-cloud/web/src/app.ts`
  - `/home/ctyun/code/kiana-cloud/web/src/api.ts`
  - `/home/ctyun/code/kiana-cloud/web/src/panels.ts`
  - `/home/ctyun/code/kiana-cloud/web/index.html` 与 `web/dist/**`（通过 `npm run build:web` 生成）
  - `/home/ctyun/code/kiana-cloud/worker/tests/cloud_integration.test.ts`（新建端到端联调测试）
  - `/home/ctyun/code/kiana/docs/plans/slices/W20-C6_result.md`
- **绝对禁止**：引入任何 npm 依赖；破坏任何既有路由、鉴权、临时会话不落盘约束、或既有测试；禁止任何 `git` 写操作。
- **前置已交付模块**（请先完整阅读导出符号与测试）：
  - `worker/src/user_billing.ts`、`worker/src/upstream_gateway.ts`
  - `worker/src/hub/{manifest,trust,registry,routes}.ts`
  - `worker/src/memory_sync_guard.ts`、`worker/src/edge_fallbacks.ts`
  - `worker/src/self_host/{sqlite_storage,server,websocket}.ts`
  - `web/src/{mobile_voice_work,edge_cards,hub_ui}.ts`

## 2. 核心合拢接线清单
1. **Worker 路由总装（`worker/src/index.ts` + `durable_session.ts`）**：
   - 挂载 **Kiana Hub API**（`/api/v1/hub/**`：`GET /catalog`、`POST /publish`、`POST /install`、`GET /profile` 等，透传 `worker/src/hub/routes.ts` 并按已认证账号隔离与持久化）；
   - 挂载 **单账号独立计费 API**（`/api/v1/billing/token` 绑定/轮换/解绑 BYOK 或原版 `new-api` Token、`/api/v1/billing/summary`、`/api/v1/billing/estimate` 与 `/api/v1/billing/trial`，接通 `worker/src/user_billing.ts` 与 `upstream_gateway.ts`）；
   - 挂载 **四层记忆同步守卫 & 能力卡**（在 `/api/v1/memory/**` 同步入口强制调用 `memory_sync_guard.ts`，协议层硬拒绝 `DeviceLocal` / `EphemeralSession`，开放 `/api/v1/devices/capabilities` 上报脱敏 `EnvCapabilityCard` 与选机预览）；
   - 挂载 **多设备边缘兜底 API**（`/api/v1/works/:id/offline-card`、`/api/v1/works/:id/wip-park`、`/api/v1/works/:id/wip-resume`、`/api/v1/approvals/decide` CAS 决策、`/api/v1/sync/reconcile`，接通 `edge_fallbacks.ts`）；
   - 确保所有新增路由在 Cloudflare Worker 与 `worker/src/self_host/server.ts`（Node + SQLite）双模均 100% 可用且重启不丢状态，且临时访客会话严格隔离（零落盘、禁写计费/Hub/设备记忆）。
2. **Web PWA 前端挂载与产物重建（`web/src/api.ts`、`app.ts`、`panels.ts` + `npm run build:web`）**：
   - 在 `web/src/api.ts` 补齐对上述 Hub / Billing / Capabilities / Edge Fallback 路由的强类型客户端调用；
   - 在 `web/src/app.ts` 与 `panels.ts` 安全挂载 `mobile_voice_work.ts`、`edge_cards.ts`、`hub_ui.ts`（严禁任何 `innerHTML` XSS，所有动态文本走安全 DOM API；临时会话隐藏账户级计费/持久化安装面板）；
   - 运行 `npm run build:web` 更新静态 PWA 产物并确认 `node web/build.mjs --check` 与 PWA 预缓存测试 100% 通过！
3. **跨模块端到端集成测试（`worker/tests/cloud_integration.test.ts`）**：
   - 经真实 `worker/src/index.ts`（并叠加 `self_host` SQLite 持久化重启验证）：
     1. 用户绑定独立 `new-api` Token → 查询计费摘要与估算 → 重启 SQLite 仍可安全解密使用；
     2. 发布并安装 Kiana Hub 包（校验 Tier 1 Bidi/注入拦截 + Tier 2 Commit SHA/SHA-256 锁定）；
     3. 提交 `DeviceLocal` 记忆被协议层 403/400 `device_local_sync_forbidden` 硬拒绝，提交合法 `EnvCapabilityCard` 成功参与选机；
     4. 目标离线触发 `OfflineTargetCard` 三选一 + 审批 `decision_seq` CAS 冲突测试。

## 3. 验收命令（全部必须退出 0）
```bash
cd /home/ctyun/code/kiana-cloud && npm run build:web
cd /home/ctyun/code/kiana-cloud && node web/build.mjs --check
cd /home/ctyun/code/kiana-cloud && npm test
cd /home/ctyun/code/kiana-cloud && node --test worker/tests/cloud_integration.test.ts
```
