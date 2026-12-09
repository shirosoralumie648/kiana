# W11-P1 结果报告

四条指定验收命令均通过。Worker 与 Web 治理面板已完成 IM 频道配置持久化、跨页面查询临时访客和一键吊销的进程内联调。

## 实现结果

- `GET /api/auth/device/sessions` 仅接受持久主控。Worker 从认证主体取得账号，`DeviceAuthHub` 按该账号筛选当前可用的临时授权。已批准但尚未领取的授权在配对码可领取期间可见，已领取的会话在到期或吊销后从列表消失。列表只包含 `session_id`、`max_quota_usd`、`expires_at_ms`、`memory_scopes`、`remote_control` 和 `created_at_ms`。旧会话记录的创建时间可由原有效期和授权时长恢复到秒级。 [设备认证处理器](../../../cloud/kiana-worker/src/device_auth.ts) · [DeviceAuthHub](../../../cloud/kiana-worker/src/device_auth_hub.ts)
- `GET /api/im/channels` 与 `PUT /api/im/channels` 仅接受持久主控，按账号在 `ImChannelSettings` Durable Object 中保存飞书、钉钉、Telegram 和 Slack 各自的启用状态、Step-Up 和 Work 完成通知开关及凭据。省略凭据字段的更新会保留已保存的凭据。两条接口都仅返回平台、开关、`webhook_suffix` 和 `has_signing_secret`。Webhook 未配置时后缀为 `null`，可安全截取时至多展示末四个字符，其余情况使用固定掩码。Wrangler 配置已加入 `IM_CHANNELS_DO` 绑定及 `v3` 迁移。 [频道设置](../../../cloud/kiana-worker/src/im_channel_settings.ts) · [Wrangler 配置](../../../cloud/kiana-worker/wrangler.toml)
- Web 使用 `PUT` 提交 IM 配置并解析脱敏响应。设备与配置治理视图可从服务端刷新同一账号的临时授权，配对批准与吊销继续复用现有接口。已运行 `node web/build.mjs` 重建运行产物，并提升了 Service Worker 缓存版本。 [Web API](../../../web/src/api.ts) · [IM 面板](../../../web/src/im_channels.ts) · [设备配对面板](../../../web/src/device_pairing.ts)

## 进程内联调

1. 主控页面保存 Slack Webhook、签名密钥及通知开关。测试校验 `PUT` 的精确响应字段，并确认提交后的凭据输入框清空。
2. 重建 IM Durable Object 实例并复用存储。同账号的独立页面发出 `GET`，读到原开关、脱敏后缀和签名密钥存在标记，界面只展示脱敏后的 Webhook 信息。
3. 访客申请配对码，第一个主控页面批准。第二个主控页面刷新后看到待领取授权，访客领取令牌后同一个会话仍在列表中。测试逐项核对六个公开字段，并检查列表中没有访客令牌、令牌哈希或上游限额密钥。
4. 访客仍能用原令牌访问获准的资源，但查询和写入 IM 频道、查询会话、批准配对及吊销会话均得到 `403 controller_required`。
5. 第二个主控页面点击吊销，卡片随即消失。重新查询得到 `{"sessions":[]}`，旧访客令牌访问同一受保护资源得到 `401 invalid_token`。

联调执行生产 Web 面板、Worker 路由及 Durable Object 类。测试使用轻量 DOM、内存存储和 Sub2API HTTP 替身。验收范围为治理 API 和页面操作，包含 PWA 重连调用新增查询接口。 [治理联调](../../../web/tests/catalog_and_governance.test.ts) · [PWA 联调](../../../web/tests/e2e_worker_flow.test.ts)

专项测试还覆盖四个平台的配置、账号隔离、并发保存、短令牌遮盖、会话过期和吊销，以及旧会话记录兼容。 [设备认证测试](../../../cloud/kiana-worker/tests/device_auth.test.ts) · [IM 设置测试](../../../cloud/kiana-worker/tests/im_channel_settings.test.ts)

## 验收命令与实际输出

环境为 Node `v26.12.1` 和 TypeScript `6.0.3`。以下退出码及输出来自最终验收运行。

| 命令 | 退出码 | 结果 |
| --- | --- | --- |
| `node web/build.mjs --check` | 0 | 运行产物与源码一致 |
| `node --test --test-isolation=none cloud/kiana-worker/tests/*.test.ts web/tests/*.test.ts` | 0 | 105 项通过，0 失败、取消或跳过 |
| `desktop/ui/node_modules/.bin/tsc -p cloud/kiana-worker/tsconfig.json --noEmit` | 0 | 无输出 |
| `desktop/ui/node_modules/.bin/tsc -p web/tsconfig.json --noEmit` | 0 | 无输出 |

### 构建一致性检查

```text
(node:3) ExperimentalWarning: stripTypeScriptTypes is an experimental feature and might change at any time
(Use `node --trace-warnings ...` to show where the warning was created)
```

### Worker 与 Web 测试

<details>
<summary>展开完整测试输出</summary>

```text
✔ device code claim is atomic across hub reloads and controller revocation fails closed (110.408961ms)
✔ device session listing is controller-only, owner-scoped, redacted, and current before cleanup (43.359556ms)
✔ pairing rejects nested approval, unapproved project scopes and device-local memory (28.321459ms)
✔ pending codes expire, denials are visible, and six-digit guesses are throttled per controller (16.113603ms)
✔ uncertain New API key lookup can retry the same grant without creating duplicate tokens (8.821422ms)
✔ invalid verification URLs fail closed and native keys are removed on natural session expiry (11.092017ms)
✔ sub2api activates the bounded credential at an exact expiry and temporary chat end revokes it (17.151134ms)
✔ mobile chat reaches backup sub2api when primary new-api returns 429 (109.135326ms)
✔ mobile chat reaches backup sub2api when primary new-api returns 503 (104.656052ms)
✔ upstream 401 stops chat and quota at the rejecting channel with sanitized errors (8.204748ms)
✔ upstream 403 stops chat and quota at the rejecting channel with sanitized errors (3.430503ms)
✔ mobile quota combines new-api token usage and sub2api failover into the same display contract (104.200323ms)
✔ mobile temporary login can chat and list devices, then logout cancels the stream and leaves no stored guest data (22.262177ms)
✔ temporary login expires without logout, cancels active generation and cannot restore its memory (13.472287ms)
✔ controller can use explicit ephemeral mode, then open the same ID with isolated persistent history (12.392165ms)
✔ PWA account privacy controls the four Worker pipelines, with crash and duration summaries by default (21.711255ms)
✔ Worker deployment caps account telemetry, requests may lower it, and temporary login suppresses it (10.818387ms)
✔ paired PWA requests use only the scoped upstream key, project memory and read-only Mesh (15.354836ms)
✔ persistent revocation stops the active project stream, pending Mesh approval and subsequent requests (12.552157ms)
✔ public HTTP health and CORS work while account routes require a valid access token (6.275386ms)
✔ mobile HTTP chat streams through both generation formats and carries completed turns across requests (4.028089ms)
✔ public quota route returns new-api and sub2api balances without reflecting caller credentials (4.333998ms)
✔ execution chat offers both escalation choices and invokes an isolated container only after the explicit decision (4.456877ms)
✔ device escalation waits for a persistent controller’s one-time guest write approval (17.040306ms)
✔ account sync exposes only portable config and authorized global or project memories (12.850925ms)
✔ HTTP telemetry applies saved privacy, server ceiling, redaction and guest exclusion before delivery (5.937432ms)
✔ ephemeral HTTP chat keeps context in RAM and end clears access with zero session storage calls (7.091555ms)
✔ IM providers create native interactive payloads after PII redaction (1.504057ms)
✔ IM providers format Work completion as redacted messages without approval actions (0.817673ms)
✔ feishu verifies the raw callback HMAC and extracts the platform actor (1.709567ms)
✔ feishu rejects missing, tampered and forged-identity callbacks (1.759419ms)
✔ feishu rejects verified timestamps beyond the 300-second window (2.351957ms)
✔ dingtalk verifies the raw callback HMAC and extracts the platform actor (2.708104ms)
✔ dingtalk rejects missing, tampered and forged-identity callbacks (1.117585ms)
✔ dingtalk rejects verified timestamps beyond the 300-second window (1.433085ms)
✔ telegram verifies the raw callback HMAC and extracts the platform actor (0.848218ms)
✔ telegram rejects missing, tampered and forged-identity callbacks (2.584029ms)
✔ telegram rejects verified timestamps beyond the 300-second window (2.311122ms)
✔ slack verifies the raw callback HMAC and extracts the platform actor (0.894445ms)
✔ slack rejects missing, tampered and forged-identity callbacks (1.146692ms)
✔ slack rejects verified timestamps beyond the 300-second window (3.093703ms)
✔ the ingress HMAC binds the provider and requires raw-body authentication (1.611886ms)
✔ over-limit callback input is rejected before parsing with an unauthorized response (0.84955ms)
✔ IM approval route binds a Mesh challenge to the configured identity and consumes its nonce once (13.102187ms)
✔ Work completion is delivered as native JSON to four configured IM destinations (4.191154ms)
✔ DingTalk rejects HTTP 200 with incomplete or failed delivery confirmation (2.183984ms)
✔ IM settings persist all providers and retain credentials when updating the notification switches (2.444632ms)
✔ IM settings fully mask short webhook tokens and reject invalid changes without writing them (3.230178ms)
✔ Mesh enrolls and revokes the credential revision, with heartbeat and online expiry (3.081326ms)
✔ Guest writes wait for a controller token and an approval can dispatch only once (2.998676ms)
✔ Expired and denied approvals never dispatch, and session end drops RAM state (5.362521ms)
✔ Mesh relays E2EE ciphertext unchanged and enforces independent monotonic reply sequences (3.790589ms)
✔ Mesh enforces the declared device policy and marks an oversized result as truncated (3.407944ms)
✔ session streams mobile SSE unchanged and restores complete pairs across object reloads and API modes (6.113061ms)
✔ execution detection covers both languages without escalating technical explanation or writing (10.687465ms)
✔ escalations require an explicit one-time choice, survive durable reload and expire (4.027911ms)
✔ ephemeral sessions keep turns, memories and pending choices in RAM; end cancels active SSE (5.720422ms)
✔ memory sync rejects local and ephemeral scopes, keeps projects separated, and config permits portable data only (4.323828ms)
✔ telemetry accepts all four pipelines according to the configured privacy tier (1.377647ms)
✔ telemetry defaults to essential, and clients may lower but cannot raise the trusted tier (1.442689ms)
✔ essential crash and billing expose only allowlisted summary fields, even if clients send raw details (0.4381ms)
✔ full telemetry redacts nested bearer and API credentials and absolute paths before the sink (0.586827ms)
✔ telemetry rejects bad or oversized batches without partial delivery and hides sink errors (1.471352ms)
✔ gateway proxies chat and responses SSE with bounded credential and header propagation (1.756631ms)
✔ quota normalization reads native new-api token allowance and sub2api usage formats (1.93803ms)
✔ retryable streaming failures fail over in channel order with exponential backoff and bounded Retry-After (1.563931ms)
✔ authentication stays isolated when quota fails over to a different gateway and quota path (0.981419ms)
✔ non-retryable errors are sanitized and an opened stream never gets replayed (1.485384ms)
✔ an upstream that stalls before headers times out and client abort stops failover (7.891174ms)
✔ Worker auth headers are scoped per in-memory session, with no browser credentials or caching (1.455711ms)
✔ explicit Worker escalation maps two targets and retains the selected project on dispatch (1.402067ms)
✔ controller approval submission uses the one-time token and guest cleanup uses chat/end (0.937112ms)
✔ untrusted JWT claims are used only to select the in-memory role and session label (0.349891ms)
✔ catalog admits only curated permissions and keeps selections exclusively in the portable layer (1.58018ms)
✔ catalog waits for authenticated account confirmation and never restores a temporary profile (4.476059ms)
✔ pairing uses exact approval and revocation routes and refuses forbidden guest scopes before sending (2.73092ms)
✔ temporary session hides both pairing panels and blocks a synthetic submission (1.16552ms)
✔ IM channel controls submit switch state and render only safe masked suffixes (3.014637ms)
✔ governance pages persist masked IM settings and revoke a guest issued by the in-process Worker (75.260499ms)
✔ SSE framing preserves split UTF-8, CRLF and multi-line data (2.531876ms)
✔ each session assembles its own split SSE reply while switching (1.430375ms)
▶ escalation waits for an explicit route and consumes either choice once
  ✔ cloud_container (0.586292ms)
  ✔ bound_device (0.228493ms)
✔ escalation waits for an explicit route and consumes either choice once (1.59233ms)
✔ expired escalation cannot dispatch a route (0.474784ms)
✔ temporary close, mode switches and logout never touch browser storage or preserve guest history (1.016703ms)
✔ clearing a temporary session aborts its request and drops late transport data (0.33691ms)
✔ portable settings synchronize only after opt-in, with machine-local data isolated by device (0.733244ms)
✔ Worker portable profile accepts prompts and hotkeys and blocks embedded sensitive values (0.380923ms)
✔ memory sharing requires an explicit project scope and always denies device and guest memory (0.477775ms)
✔ telemetry defaults to essential, applies every pipeline tier, and switches off in one action (0.26001ms)
✔ hydration accepts only portable fields and leaves per-device settings and both quotas intact (0.629833ms)
✔ device and approval snapshots show the consent details and retain the nonce internally (0.607863ms)
✔ only one submission is sent when approval controls are pressed concurrently (0.54833ms)
✔ remote rejection is submitted once and a failed submission cannot be replayed (0.283806ms)
✔ expired writes cannot be approved or rejected and remain expired on replay (0.250427ms)
✔ clearing the mesh aborts a pending decision and discards all display state and replay records (0.392471ms)
✔ chat text, incremental updates and status content never enter an HTML parser (0.294665ms)
✔ remote device names and approval paths and commands render literally (0.347394ms)
✔ a mobile guest write waits for its one-use step-up and relays opaque ciphertext both ways (50.136991ms)
✔ offline PWA reopens its static shell and online refresh syncs only the portable profile (55.230186ms)
✔ ordinary profile edits preserve account telemetry and one-click off keeps reconnect synchronization active (52.647712ms)
✔ the installable HTML shell includes the app controls, manifest and correctly sized icons (3.719562ms)
✔ precaching covers every linked asset and generated runtime module, and activation deletes only its old cache (6.420647ms)
✔ offline fallback restores the shell while API, private, cross-origin and non-GET traffic bypass the cache (3.106499ms)
ℹ tests 105
ℹ suites 0
ℹ pass 105
ℹ fail 0
ℹ cancelled 0
ℹ skipped 0
ℹ todo 0
ℹ duration_ms 1460.524092
```

</details>

### TypeScript 检查

Worker 与 Web 两条命令均以退出码 0 完成，输出为空。

### 架构与配置复核

使用已有的 TypeScript 解析器递归检查 Worker 和 Web 的生产文件、Web 运行产物、构建脚本及 Service Worker。最长文件 597 行，最长生产函数 118 行，均在任务限制以内。已核对 Wrangler 的新绑定及迁移条目。

```text
Checked 49 files and 1075 functions.
597 lines  web/runtime/app.js
596 lines  cloud/kiana-worker/src/durable_session.ts
596 lines  web/src/app.ts
469 lines  cloud/kiana-worker/src/mesh_hub.ts
118 lines  web/src/device_pairing.ts:193  mountDevicePairing
118 lines  web/runtime/device_pairing.js:194  mountDevicePairing
108 lines  cloud/kiana-worker/src/device_auth_gateway.ts:32  deviceGatewayFromEnv
103 lines  web/src/im_channels.ts:120  mountImChannels
103 lines  web/runtime/im_channels.js:121  mountImChannels
```
