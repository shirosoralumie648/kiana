# Slice W9-S7: 非 Rust 并发 — `cloud/kiana-worker/` 新增 IM 审批通知 Bot（飞书/钉钉/Telegram/Slack）+ 扫码临时登录 Device Code 子令牌闭环

## 背景与范围
- 负责目录：`cloud/kiana-worker/`（**严禁修改任何 Rust 文件、`Cargo.toml`/`Cargo.lock`、`web/` 或 `desktop/`**）。
- **绝对禁止**任何 git 写操作（禁止 `git commit`/`checkout`/`reset`/`stash`/`clean`）。
- **严禁**新增 npm 依赖或运行 `npm install`（使用系统 Node 26 原生 TS strip + Web Crypto API + `node --test`，以及 `desktop/ui/node_modules/.bin/tsc`）。
- 严格遵守架构红线：每个生产 `.ts` 文件 ≤ **600 行**，每个生产函数 ≤ **120 行**。

## 必须完成的 2 项具体功能

### 任务 1：IM 审批与完成通知 Bot 适配层（`cloud/kiana-worker/src/im_bot.ts` ≤ 380 行）
- 支持四大主流 IM 平台适配器：`feishu`、`dingtalk`、`telegram`、`slack`：
  - **出站格式化**：将 Step-Up 高危远控审批请求（附带一次性 nonce、目标设备、路径摘要、风险等级，强制经既有 PII 脱敏器擦除密钥/本机绝对路径敏感段）与 Work 完成摘要，格式化为各平台原生交互卡片/消息 JSON；
  - **入站回调验签与防重放**：基于 Web Crypto `HMAC-SHA256` 常量时间比较校验各平台 Webhook 签名与时间戳窗口（防 >300s 过期重放）+ 一次性 callback nonce 消费，验签通过后调用 `DeviceMeshHub` 的审批决策接口（未验签/重放/伪造身份必须返回 401/410！）；
  - 接入 `cloud/kiana-worker/src/index.ts`（或拆分路由模块保持每文件 ≤ 600 行）：新增 `POST /api/im/webhook/:provider` 与 `POST /api/im/notify`。

### 任务 2：手机扫码/配对码临时登录与限额子令牌闭环（`cloud/kiana-worker/src/device_auth.ts` ≤ 350 行）
- 实现 RFC 8628 风格 Device Code / 6 位配对码临时登录授权状态机：
  - `POST /api/auth/device/start`：申请临时登录设备码（`device_code`、`user_code` 如 `KIAN-7429`、短有效期如 180s、防暴力轮询间隔）；
  - `POST /api/auth/device/approve`（仅持久主控认证可调，拒绝临时会话套娃审批！）：主控批准并绑定配额上限（`max_quota_usd`）、有效期（`ttl_seconds`）、允许读取的记忆范围（严禁授权 `DeviceLocal`）与远控权限上限；内部对接上游配额网关签发限时限额子令牌（`mintScopedToken`）；
  - `POST /api/auth/device/poll`：未批准返回 `authorization_pending`（202），已拒绝返回 `access_denied`（403），已过期返回 `expired_token`（410），已批准一次性领取临时令牌并立即作废 `device_code`（不可二次领取！）；
  - `POST /api/auth/device/revoke`：主控一键吊销已发放的临时会话子令牌，立即使该临时会话失效。

### 测试与验证
- 新增 `cloud/kiana-worker/tests/im_bot.test.ts` 与 `cloud/kiana-worker/tests/device_auth.test.ts`，覆盖四平台卡片输出、有效/篡改/过期签名校验、一次性回调防重放、Device Code 申请→主控批准→一次性领取→重领拒绝→一键吊销、以及禁止临时会话套娃批准。

## 验收命令（必须全部执行并记录真实输出）
```bash
node --test --test-isolation=none cloud/kiana-worker/tests/*.test.ts web/tests/*.test.ts
desktop/ui/node_modules/.bin/tsc -p cloud/kiana-worker/tsconfig.json --noEmit
```

完成后将详细的中文结果报告写入 `docs/plans/slices/W9-S7_result.md`。
