# Slice `W26-C3`: `kiana-cloud` 终极合拢（挂载 Cloud Master PM 实时时间线、Plan 批注/结果验收/急停回滚、`wasm32` 桥接、企微/飞书/钉钉长连接与 `/gateway` 扫码配对 + `build:web`）

## 1. 严格边界与禁令
- **工作仓库**：`/home/ctyun/code/kiana-cloud`（零 npm 依赖，禁止修改 `/home/ctyun/code/kiana` 内任何源码文件；仅写入结果报告 `/home/ctyun/code/kiana/docs/plans/slices/W26-C1_result.md`、`W26-C2_result.md` 与 `W26-C3_result.md`）。
- **绝对禁止**：引入任何 npm 依赖；破坏任何既有路由/鉴权/临时会话零落盘隔离；使用 `innerHTML`；执行任何 `git` 写操作。
- **已验证前置模块（40/40 单测 & 223/223 全量测试已通过）**：
  - `worker/src/cloud_pm_timeline.ts`、`worker/src/wasm_pm_bridge.ts`
  - `worker/src/im_long_conn.ts`

## 2. 核心合拢清单
1. **补写并核验 `W26-C1_result.md` 与 `W26-C2_result.md`**（核对 `cloud_pm_timeline.ts`、`wasm_pm_bridge.ts`、`im_long_conn.ts` 与严格 `tsc` 检查，记录实测结果）。
2. **挂载到 `worker/src/index.ts`、`durable_session.ts`、`self_host/server.ts`**：
   - 挂载 Cloud Master PM 实时时间线与 Work 侧栏路由（`/api/v1/timeline/events`、`after_seq` 补帧、`/api/v1/works/:id/plan-comments`、`/api/v1/works/:id/acceptance`、`/api/v1/works/:id/emergency-stop`、`/api/v1/works/:id/rollback`）；
   - 挂载 `wasm_pm_bridge.ts` 运行态状态查询（`/api/v1/pm/runtime` 返回 `runtime_mode: "wasm32" | "ts_fallback"`）与 `/api/v1/gateway/pair`（`/gateway` 扫码一次性令牌签发与核销）及 IM 审批卡片回调 CAS 路由；
   - 确保 Cloudflare Worker 与 Node+SQLite 自托管双模均持久化重启不丢状态，且临时会话严禁写持久化态。
3. **接通 Web PWA 客户端与产物重建**：
   - 在 `web/src/api.ts` 与 `web/src/app.ts` 接通 Plan 批注、结果验收、急停与 `armed_token` 回滚客户端调用；
   - 运行 `npm run build:web` 与 `node web/build.mjs --check` 及 `npm test` 全部退出 0，且严格 `tsc` 对 `web/tsconfig.json` 与 `worker/tsconfig.json` 零报错！
4. **端到端联调测试**：在 `worker/tests/cloud_integration.test.ts`（或新建 `worker/tests/cloud_pm_e2e.test.ts`）验证经真实 HTTP 入口完成时间线 `after_seq` 补帧、Plan 批注、结果验收 `acceptance_key` 校验、急停 + `armed_token` 回滚、`/gateway` 一次性扫码核销。

## 3. 验收命令（全部必须退出 0）
```bash
cd /home/ctyun/code/kiana-cloud && npm run build:web
cd /home/ctyun/code/kiana-cloud && node web/build.mjs --check
cd /home/ctyun/code/kiana-cloud && npm test
```
