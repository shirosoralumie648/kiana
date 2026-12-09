# Slice W11-P1: 非 Rust 并发 — 打通 `cloud/kiana-worker/` ↔ `web/` 的 IM 频道持久化与活跃临时会话查询闭环

## 背景与范围
- 负责目录：`cloud/kiana-worker/` 与 `web/`（**严禁修改任何 Rust 文件、`Cargo.toml`/`Cargo.lock` 或 `desktop/`**）。
- **绝对禁止**任何 git 写操作（禁止 `git commit`/`checkout`/`reset`/`stash`/`clean`）。
- **严禁**新增 npm 依赖或运行 `npm install`（使用系统 Node 26 + `node web/build.mjs` + `desktop/ui/node_modules/.bin/tsc`）。
- 严格遵守架构红线：每个生产 `.ts` / `.js` 文件 ≤ **600 行**，每个生产函数 ≤ **120 行**。

## 必须完成的任务（闭环 W9-S7 与 W9-S8 之间的两处 API 缺口）
1. **Worker 侧新增 `GET /api/auth/device/sessions`**：
   - 仅持久主控认证（`actor.role === 'controller' && !actor.ephemeral`）可访问（临时会话调用必须返回 403 `controller_required`）；
   - 从 `DeviceAuthHub` DO 返回该 `ownerId` 下当前所有活跃（未过期、未吊销）临时设备会话清单（脱敏：包含 `session_id`、`max_quota_usd`、`expires_at_ms`、`memory_scopes`、`remote_control`、`created_at_ms`，**绝不返回明文访问令牌或哈希**）。
2. **Worker 侧新增 `GET /api/im/channels` 与 `PUT /api/im/channels`**：
   - 仅持久主控认证可读写（临时会话返回 403）；
   - 按 `ownerId` 在 Durable Object 存储中保存飞书 / 钉钉 / Telegram / Slack 的通知开关（`enabled`、`notify_step_up`、`notify_work_completed`、`webhook_url`）；
   - `GET` 与 `PUT` 响应必须严格脱敏（仅返回 `webhook_suffix` / 脱敏掩码与 `has_signing_secret: boolean`，**绝不回显明文 Webhook 完整 token 或 signing secret**）。
3. **Web 治理面板与 Worker 真实进程内端到端联调**：
   - 核对 `web/src/im_channels.ts`、`web/src/device_pairing.ts`、`web/src/api.ts` 与新路由的请求/响应形状完全对齐，运行 `node web/build.mjs` 刷新 `web/runtime/*.js` 并保持 `node web/build.mjs --check` 通过；
   - 新增/扩展端到端联调用例（`web/tests/e2e_governance_worker.test.ts` 或扩展 `web/tests/catalog_and_governance.test.ts`），用真实 Worker 进程内处理完整验证：主控保存 IM 渠道配置 → 刷新读取仅见脱敏后缀 → 批准配对码 → 另一页面调用 `GET /api/auth/device/sessions` 看到活跃访客 → 一键吊销后列表清空且旧访客令牌 401 → 访客视角调用上述管理路由全被 403 拒绝！

## 验收命令（必须全部执行并记录真实输出）
```bash
node web/build.mjs --check
node --test --test-isolation=none cloud/kiana-worker/tests/*.test.ts web/tests/*.test.ts
desktop/ui/node_modules/.bin/tsc -p cloud/kiana-worker/tsconfig.json --noEmit
desktop/ui/node_modules/.bin/tsc -p web/tsconfig.json --noEmit
```

完成后将详细的中文结果报告写入 `docs/plans/slices/W11-P1_result.md`。
