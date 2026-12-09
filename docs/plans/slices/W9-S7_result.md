# W9-S7 实施与验收结果

实施范围为 `cloud/kiana-worker/` 和本报告。代码使用 Node 26 原生 TypeScript、Web Crypto 和 Cloudflare Durable Objects。实施期间未执行 Git 写操作或 `npm install`，未增加 npm 依赖。

## IM 审批与 Work 完成通知

- `POST /api/im/notify` 由持久主控调用。请求 `{provider, kind:"approval", challengeId}` 从账号自己的 Mesh 读取待审批设备、路径或任务摘要、风险和期限，请求 `{provider, kind:"work_completed", summary}` 提交 Work 完成摘要。通知正文复用现有遥测 PII 脱敏器，审批卡片使用独立随机 nonce，原有 Mesh 审批令牌留在 Hub 内。
- 飞书使用交互卡片，钉钉使用应用卡片模板，Telegram 使用带内联按钮的消息，Slack 使用 Block Kit。Worker 将格式化结果发往平台官方 API，并检查业务响应。Work 完成通知由持久主控的生产者显式调用此入口。
- `POST /api/im/webhook/:provider` 对原始请求体、时间戳和签名做 Web Crypto HMAC-SHA256 校验。有效窗口为正负 300 秒。签名无效或平台用户、租户或会话身份不匹配返回 `401`，正确签名超时、nonce 过期或重放返回 `410`。
- nonce 与账号、平台、批准人和租户或聊天 ID 绑定，由 `ImApprovalNonce` Durable Object 在调用 Mesh 前持久消费，并按原挑战期限清理。应用内和 IM 的决定都经过 `DeviceMeshHub` 的同一审批消费逻辑。多个渠道投递同一挑战时，只有首个有效决定可以生效。

### IM 接入参数

`IM_CHANNELS` 是通过 Secret 注入的 JSON 数组，每条配置包含 `ownerId`、`provider`、`token`、`actorId` 和 `teamId`。同一账号每个平台配置一个发送目的地和一个批准人。`token` 为平台发送凭据。飞书和钉钉的短期平台令牌由部署侧刷新。

| 平台 | 发送目的地和附加配置 | 绑定回调身份 |
| --- | --- | --- |
| `feishu` | `destination`、`destinationType`，支持 `open_id` 或 `chat_id` | `event.operator.open_id`、`header.tenant_key` |
| `dingtalk` | `destination`、`destinationType`，支持 `user` 或 `group`，群组需要 `robotCode`。审批模板使用 `templateId`、`callbackRouteKey`，两个按钮的动作 ID 为 `kiana_approve` 和 `kiana_deny`。完成通知使用 `workTemplateId` | `userId`、`corpId` |
| `telegram` | 使用 `teamId` 作为目标聊天 ID，`token` 为 Bot API token | `callback_query.from.id`、`callback_query.message.chat.id` |
| `slack` | `destination` 为 Slack channel ID，`token` 为 Bot token | `user.id`、`team.id`，组织级回调使用 `enterprise.id` |

Slack 原生回调直接连接 Worker，使用 `IM_SLACK_SIGNING_SECRET` 和 Slack 的 `v0` 签名。飞书、钉钉 HTTP 卡片和 Telegram 的原生回调协议各有不同，部署时由可信入口先按平台协议验证，飞书存在加密负载时还需解密。入口随后以 `IM_FEISHU_SIGNING_SECRET`、`IM_DINGTALK_SIGNING_SECRET` 或 `IM_TELEGRAM_SIGNING_SECRET` 签署转发的 JSON。`X-Kiana-IM-Timestamp` 是 Unix 秒，`X-Kiana-IM-Signature` 是 `v1=` 加 64 位十六进制 MAC，签名输入为 UTF-8 的 `v1:<provider>:<timestamp>:` 前缀与实际转发的原始字节连接。Telegram 的成功响应包含 `answerCallbackQuery`，由入口转交或调用等价的 Bot API。 [Slack 验签文档](https://docs.slack.dev/authentication/verifying-requests-from-slack/) [飞书回调文档](https://open.feishu.cn/document/event-subscription-guide/callback-subscription/receive-and-handle-callbacks) [飞书租户令牌文档](https://open.larkoffice.com/document/uAjLw4CM/ukTMukTMukTM/authentication-management/access-token/tenant_access_token) [钉钉卡片回调文档](https://open.dingtalk.com/document/orgapp/callback) [Telegram Webhook 文档](https://core.telegram.org/bots/api#setwebhook)

## Device Code 临时登录

| 路由 | 请求和结果 |
| --- | --- |
| `POST /api/auth/device/start` | 匿名申请，返回 256 位随机 `device_code`、`KIAN-` 加六位数字的 `user_code`、180 秒有效期和 5 秒初始轮询间隔。设置 `DEVICE_AUTH_VERIFICATION_URI` 后，额外返回 HTTPS 验证地址和只带 `user_code` 的扫码地址 |
| `POST /api/auth/device/approve` | 仅持久主控可通过 `user_code` 批准或拒绝。批准绑定 `max_quota_usd`、`ttl_seconds`、`memory_scopes`、可选 `project_ids` 与 `remote_control`，并由 `mintScopedToken` 调用上游签发子密钥 |
| `POST /api/auth/device/poll` | 请求 `{device_code}`。等待、拒绝、过期或已领取分别返回 `202 authorization_pending`、`403 access_denied`、`410 expired_token`。过快的等待轮询返回 `429 slow_down` 和 `Retry-After`。批准后在同一存储事务内发放一次 Worker Bearer、登记令牌摘要并消费设备码 |
| `POST /api/auth/device/revoke` | 主控提交 `{session_id}`。服务先持久吊销 Worker Bearer，随后关闭对应聊天和 Mesh 会话，包括正在输出的 SSE、待审批任务和仍可取消的远控任务。上游子密钥由 Durable Object Alarm 异步撤销，失败时重试。临时访客也可通过既有 `POST /api/v1/chat/end` 主动结束自身会话 |

临时令牌绑定原账号、固定的访客会话 ID 及到期时间，每次受保护请求都检查授权状态。主控可授权 `Account` 和其自身已有权限的 `Project` 记忆，临时会话只读，`DeviceLocal` 被拒绝。记忆读取和聊天注入均按批准范围过滤。远控默认 `none`，可授予 `read` 或 `step_up`。`read` 仅允许 Mesh 的有类型文件读取，`step_up` 允许提交写入请求，执行前仍由持久主控或绑定的 IM 批准人一次性决定。配对会话的聊天和配额查询只使用专用子密钥与指定主网关。 [RFC 8628](https://www.rfc-editor.org/rfc/rfc8628)

`wrangler.toml` 的 `v2` 迁移注册 `DEVICE_AUTH_DO` 和 `IM_APPROVAL_DO` 所使用的 SQLite Durable Object 类。配额签发使用独立的 `UPSTREAM_GATEWAY_MANAGEMENT_API_KEY`。New API 还需要 `UPSTREAM_GATEWAY_ACCOUNT_ID`，由上游公开状态的 `quota_per_unit` 将美元向下换算为有限额度，令牌到期时间按上游秒粒度设置。Sub2API 的管理凭据为用户 JWT，签发使用标准计费模式并可通过 `UPSTREAM_GATEWAY_SCOPED_GROUP_ID` 选择上游分组，使用有限美元额度和明确到期时间。实际计费和预算结算按上游网关规则执行。 [Cloudflare Durable Object Alarm](https://developers.cloudflare.com/durable-objects/api/alarms/) [New API 令牌实现](https://github.com/QuantumNous/new-api/blob/main/controller/token.go) [Sub2API 签发实现](https://github.com/Wei-Shaw/sub2api/blob/main/backend/internal/handler/api_key_handler.go) [Sub2API 鉴权实现](https://github.com/Wei-Shaw/sub2api/blob/main/backend/internal/server/middleware/api_key_auth.go)

## 验证覆盖与联调范围

新增 `im_bot.test.ts` 与 `device_auth.test.ts`，并在既有 `http_routes.test.ts` 增加权限和吊销的路由集成测试。IM 覆盖四平台卡片、真实请求体签名格式、篡改与过期、伪造批准人和并发消费。设备授权覆盖申请、等待、拒绝、过期、批准、一次性领取、主控身份约束、子密钥使用和吊销。

本次验收使用本地模拟的 Durable Object 存储、平台 API 和上游网关。Cloudflare 发布、真实平台 Bot 凭据及可信回调入口、扫码验证页面和真实网关计费未做线上联调。飞书、钉钉和 Telegram 的可信入口与扫码验证页面是部署前置配置。

使用仓库已有的 TypeScript AST 检查了 Worker 全部 20 个生产 `.ts` 文件和 363 个有实现体的函数，违规 0 项。`im_bot.ts` 为 292 行，`device_auth.ts` 为 152 行。最长生产文件 `durable_session.ts` 为 596 行，最长函数 `deviceGatewayFromEnv` 为 108 行。

## 指定验收命令与实际输出

环境为 Node `v26.12.1` 和 TypeScript `6.0.3`。两条指定命令的退出码均为 `0`。

```bash
node --test --test-isolation=none cloud/kiana-worker/tests/*.test.ts web/tests/*.test.ts
desktop/ui/node_modules/.bin/tsc -p cloud/kiana-worker/tsconfig.json --noEmit
```

TypeScript 检查的标准输出和标准错误合计 0 字节。Node 联合测试通过 101 项，失败、取消或跳过均为 0。以下为联合测试的完整实际输出。

```text
✔ device code claim is atomic across hub reloads and controller revocation fails closed (127.690385ms)
✔ pairing rejects nested approval, unapproved project scopes and device-local memory (52.170999ms)
✔ pending codes expire, denials are visible, and six-digit guesses are throttled per controller (24.173092ms)
✔ uncertain New API key lookup can retry the same grant without creating duplicate tokens (7.060275ms)
✔ invalid verification URLs fail closed and native keys are removed on natural session expiry (7.056455ms)
✔ sub2api activates the bounded credential at an exact expiry and temporary chat end revokes it (9.321876ms)
✔ mobile chat reaches backup sub2api when primary new-api returns 429 (110.01122ms)
✔ mobile chat reaches backup sub2api when primary new-api returns 503 (104.300562ms)
✔ upstream 401 stops chat and quota at the rejecting channel with sanitized errors (5.659198ms)
✔ upstream 403 stops chat and quota at the rejecting channel with sanitized errors (5.249644ms)
✔ mobile quota combines new-api token usage and sub2api failover into the same display contract (104.288922ms)
✔ mobile temporary login can chat and list devices, then logout cancels the stream and leaves no stored guest data (29.935521ms)
✔ temporary login expires without logout, cancels active generation and cannot restore its memory (21.262207ms)
✔ controller can use explicit ephemeral mode, then open the same ID with isolated persistent history (9.985706ms)
✔ PWA account privacy controls the four Worker pipelines, with crash and duration summaries by default (20.295479ms)
✔ Worker deployment caps account telemetry, requests may lower it, and temporary login suppresses it (8.373872ms)
✔ paired PWA requests use only the scoped upstream key, project memory and read-only Mesh (25.379134ms)
✔ persistent revocation stops the active project stream, pending Mesh approval and subsequent requests (28.841914ms)
✔ public HTTP health and CORS work while account routes require a valid access token (3.718758ms)
✔ mobile HTTP chat streams through both generation formats and carries completed turns across requests (5.650742ms)
✔ public quota route returns new-api and sub2api balances without reflecting caller credentials (2.216085ms)
✔ execution chat offers both escalation choices and invokes an isolated container only after the explicit decision (4.780157ms)
✔ device escalation waits for a persistent controller’s one-time guest write approval (23.725759ms)
✔ account sync exposes only portable config and authorized global or project memories (11.335828ms)
✔ HTTP telemetry applies saved privacy, server ceiling, redaction and guest exclusion before delivery (8.235103ms)
✔ ephemeral HTTP chat keeps context in RAM and end clears access with zero session storage calls (6.854855ms)
✔ IM providers create native interactive payloads after PII redaction (1.710331ms)
✔ IM providers format Work completion as redacted messages without approval actions (0.920229ms)
✔ feishu verifies the raw callback HMAC and extracts the platform actor (5.292939ms)
✔ feishu rejects missing, tampered and forged-identity callbacks (1.782502ms)
✔ feishu rejects verified timestamps beyond the 300-second window (2.265455ms)
✔ dingtalk verifies the raw callback HMAC and extracts the platform actor (0.839172ms)
✔ dingtalk rejects missing, tampered and forged-identity callbacks (1.664989ms)
✔ dingtalk rejects verified timestamps beyond the 300-second window (1.464123ms)
✔ telegram verifies the raw callback HMAC and extracts the platform actor (1.129016ms)
✔ telegram rejects missing, tampered and forged-identity callbacks (1.137203ms)
✔ telegram rejects verified timestamps beyond the 300-second window (1.487897ms)
✔ slack verifies the raw callback HMAC and extracts the platform actor (0.705058ms)
✔ slack rejects missing, tampered and forged-identity callbacks (1.000088ms)
✔ slack rejects verified timestamps beyond the 300-second window (1.092927ms)
✔ the ingress HMAC binds the provider and requires raw-body authentication (1.474244ms)
✔ over-limit callback input is rejected before parsing with an unauthorized response (0.882977ms)
✔ IM approval route binds a Mesh challenge to the configured identity and consumes its nonce once (14.057063ms)
✔ Work completion is delivered as native JSON to four configured IM destinations (7.832474ms)
✔ DingTalk rejects HTTP 200 with incomplete or failed delivery confirmation (2.564354ms)
✔ Mesh enrolls and revokes the credential revision, with heartbeat and online expiry (3.673597ms)
✔ Guest writes wait for a controller token and an approval can dispatch only once (3.478788ms)
✔ Expired and denied approvals never dispatch, and session end drops RAM state (4.774053ms)
✔ Mesh relays E2EE ciphertext unchanged and enforces independent monotonic reply sequences (4.955928ms)
✔ Mesh enforces the declared device policy and marks an oversized result as truncated (3.472948ms)
✔ session streams mobile SSE unchanged and restores complete pairs across object reloads and API modes (3.471252ms)
✔ execution detection covers both languages without escalating technical explanation or writing (9.915572ms)
✔ escalations require an explicit one-time choice, survive durable reload and expire (2.946773ms)
✔ ephemeral sessions keep turns, memories and pending choices in RAM; end cancels active SSE (3.830016ms)
✔ memory sync rejects local and ephemeral scopes, keeps projects separated, and config permits portable data only (3.747838ms)
✔ telemetry accepts all four pipelines according to the configured privacy tier (1.086061ms)
✔ telemetry defaults to essential, and clients may lower but cannot raise the trusted tier (1.184563ms)
✔ essential crash and billing expose only allowlisted summary fields, even if clients send raw details (0.58373ms)
✔ full telemetry redacts nested bearer and API credentials and absolute paths before the sink (0.600892ms)
✔ telemetry rejects bad or oversized batches without partial delivery and hides sink errors (1.905811ms)
✔ gateway proxies chat and responses SSE with bounded credential and header propagation (1.673656ms)
✔ quota normalization reads native new-api token allowance and sub2api usage formats (1.743744ms)
✔ retryable streaming failures fail over in channel order with exponential backoff and bounded Retry-After (1.088723ms)
✔ authentication stays isolated when quota fails over to a different gateway and quota path (0.904851ms)
✔ non-retryable errors are sanitized and an opened stream never gets replayed (1.303315ms)
✔ an upstream that stalls before headers times out and client abort stops failover (6.896791ms)
✔ Worker auth headers are scoped per in-memory session, with no browser credentials or caching (1.431542ms)
✔ explicit Worker escalation maps two targets and retains the selected project on dispatch (1.448749ms)
✔ controller approval submission uses the one-time token and guest cleanup uses chat/end (0.919766ms)
✔ untrusted JWT claims are used only to select the in-memory role and session label (0.347311ms)
✔ catalog admits only curated permissions and keeps selections exclusively in the portable layer (1.627075ms)
✔ catalog waits for authenticated account confirmation and never restores a temporary profile (4.485987ms)
✔ pairing uses exact approval and revocation routes and refuses forbidden guest scopes before sending (1.659139ms)
✔ temporary session hides both pairing panels and blocks a synthetic submission (0.99646ms)
✔ IM channel controls submit switch state and render only safe masked suffixes (2.492542ms)
✔ SSE framing preserves split UTF-8, CRLF and multi-line data (2.059019ms)
✔ each session assembles its own split SSE reply while switching (1.372046ms)
▶ escalation waits for an explicit route and consumes either choice once
  ✔ cloud_container (0.623809ms)
  ✔ bound_device (0.218169ms)
✔ escalation waits for an explicit route and consumes either choice once (1.523773ms)
✔ expired escalation cannot dispatch a route (0.41894ms)
✔ temporary close, mode switches and logout never touch browser storage or preserve guest history (0.981165ms)
✔ clearing a temporary session aborts its request and drops late transport data (0.319318ms)
✔ portable settings synchronize only after opt-in, with machine-local data isolated by device (0.69841ms)
✔ Worker portable profile accepts prompts and hotkeys and blocks embedded sensitive values (0.44099ms)
✔ memory sharing requires an explicit project scope and always denies device and guest memory (0.556057ms)
✔ telemetry defaults to essential, applies every pipeline tier, and switches off in one action (0.32576ms)
✔ hydration accepts only portable fields and leaves per-device settings and both quotas intact (0.687119ms)
✔ device and approval snapshots show the consent details and retain the nonce internally (0.609736ms)
✔ only one submission is sent when approval controls are pressed concurrently (0.496525ms)
✔ remote rejection is submitted once and a failed submission cannot be replayed (0.306477ms)
✔ expired writes cannot be approved or rejected and remain expired on replay (0.197572ms)
✔ clearing the mesh aborts a pending decision and discards all display state and replay records (0.407848ms)
✔ chat text, incremental updates and status content never enter an HTML parser (0.289764ms)
✔ remote device names and approval paths and commands render literally (0.340712ms)
✔ a mobile guest write waits for its one-use step-up and relays opaque ciphertext both ways (31.122059ms)
✔ offline PWA reopens its static shell and online refresh syncs only the portable profile (97.597897ms)
✔ ordinary profile edits preserve account telemetry and one-click off keeps reconnect synchronization active (47.55567ms)
✔ the installable HTML shell includes the app controls, manifest and correctly sized icons (2.945718ms)
✔ precaching covers every linked asset and generated runtime module, and activation deletes only its old cache (13.692766ms)
✔ offline fallback restores the shell while API, private, cross-origin and non-GET traffic bypass the cache (3.980571ms)
ℹ tests 101
ℹ suites 0
ℹ pass 101
ℹ fail 0
ℹ cancelled 0
ℹ skipped 0
ℹ todo 0
ℹ duration_ms 1454.469657
```
