# Slice W9-S8: 非 Rust 并发 — `web/` 配置中心增强：官方精选 MCP/Skill 一键目录 + 临时登录配对审批面板 + IM 审批 Bot 绑定

## 背景与范围
- 负责目录：`web/`（**严禁修改任何 Rust 文件、`Cargo.toml`/`Cargo.lock`、`cloud/kiana-worker/` 或 `desktop/`**）。
- **绝对禁止**任何 git 写操作（禁止 `git commit`/`checkout`/`reset`/`stash`/`clean`）。
- **严禁**新增 npm 依赖或运行 `npm install`（使用系统 Node 26 + `node web/build.mjs` + `desktop/ui/node_modules/.bin/tsc`）。
- 严格遵守架构红线：每个生产 `.ts` / `.js` 文件 ≤ **600 行**（若 `web/src/app.ts` 当前已 599 行，请把新视图逻辑放进独立子模块并保持所有文件 ≤ 600 行），每个生产函数 ≤ **120 行**。

## 必须完成的任务：补齐 Web 配置与治理中心 3 项产品能力
1. **官方精选 MCP / Skill 一键启用目录（`web/src/catalog.ts` ≤ 320 行）**：
   - 定义精选官方/可信远程 MCP 与 Skill 目录（如 Web Search、GitHub、Notion、Linear、Sentry、Cloudflare Docs 等），区分“零容器原生可用”与“需云沙箱/本机环境”标签、最小权限声明与一键启用/停用状态持久化（仅写入便携档案层 `PortableProfile`，严禁泄露本机密钥！）。
2. **临时登录配对审批与活跃访客一键踢出（`web/src/device_pairing.ts` ≤ 260 行）**：
   - 在 Devices / Config 治理视图提供“批准 6 位临时配对码”（选择额度上限、有效期、仅 `Account`/`Project` 记忆范围，明确标注绝不共享 `DeviceLocal`）与“活跃临时会话一键吊销”交互卡片，对接 `/api/auth/device/approve` 与 `/api/auth/device/revoke`（临时登录自身视角下隐藏/禁用此管理面板）。
3. **IM 审批通知 Bot 绑定配置（`web/src/im_channels.ts` ≤ 220 行）**：
   - 支持在配置中心配置飞书 / 钉钉 / Telegram / Slack Webhook 通知开关（仅展示脱敏后 Webhook 后缀，绝不明文回显 signing secret），按事件类型（Step-Up 审批 / Work 完成摘要）开关推送。
4. **重新生成运行产物并更新 Service Worker 预缓存清单**：
   - 运行 `node web/build.mjs` 确保 `web/runtime/*.js` 与 `web/sw.js` 静态清单完全同步（且 `node web/build.mjs --check` 通过！）。
5. **新增单测**：新增 `web/tests/catalog_and_governance.test.ts`，验证精选目录权限过滤与便携层隔离、临时配对码批准/吊销请求与访客视角防越权、IM 渠道脱敏展示与 XSS 安全转义。

## 验收命令（必须全部执行并记录真实输出）
```bash
node web/build.mjs --check
node --test --test-isolation=none web/tests/*.test.ts
desktop/ui/node_modules/.bin/tsc -p web/tsconfig.json --noEmit
```

完成后将详细的中文结果报告写入 `docs/plans/slices/W9-S8_result.md`。
