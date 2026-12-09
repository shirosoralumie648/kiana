# W9-S8 执行结果

三条指定验收命令均退出 `0`，Web 全量测试通过 35 项，其中新增治理测试 5 项。完成了精选目录及本地便携档案、临时配对审批与吊销、IM 绑定前端、运行产物和离线预缓存。当前 Worker 缺少账号级 Bot 绑定接口和账号级活跃临时会话列表，限制了在线 Bot 配置和全账号访客查看。

## 交付与运行边界

| 项目 | 实现与验证 |
| --- | --- |
| 精选 MCP 与 Skill | 配置页提供 6 个官方 MCP 和 1 个官方 Skill。条目含「零容器原生可用」或「需云沙箱/本机环境」标签、最小权限及官方资料。目录可按环境和权限筛选，访客只可查看公共原生条目。持久主控经 Worker 验证后，可一键启用或停用。浏览器按 Worker 源和账号隔离 `PortableProfile`，仅持久化白名单条目 ID。 |
| 临时配对 | Devices 与 Config 共用管理状态。支持六位码及 `KIAN-` 前缀、USD 额度上限、有效期及可选 `Account` 或授权项目 `Project`，明确排除 `DeviceLocal`。请求实际调用 Worker 的 `/api/auth/device/approve` 和 `/api/auth/device/revoke`。页面接受 Worker 签发的临时令牌，访客管理面板隐藏，客户端在发送前拦截访客的管理请求。 |
| IM Bot | 飞书、钉钉、Telegram、Slack 各有通知总开关，以及 Step-Up 审批和 Work 完成摘要开关。Webhook 和签名密钥使用仅写入的密码输入，提交后清空。回显仅接受严格校验后的四字符脱敏后缀，忽略返回中的明文地址及签名密钥，并以文本节点渲染。 |
| PWA 与新增测试 | 已用 Node 26 重新生成 13 个运行模块。构建从源码自动生成和检查 Service Worker 模块清单，缓存版本升至 `3`。新增 `web/tests/catalog_and_governance.test.ts`，覆盖目录权限与隔离、真实请求形状与阻断越权、IM 脱敏和 XSS 输入。PWA 测试验证所有生成的 JS 均在预缓存内。 |

- **目录执行与同步**。现行 Worker 的便携同步字段白名单未包含目录设置，因此启用状态保存在此浏览器的账号便携档案。条目启用记录用户偏好，MCP 注册、Skill 加载和执行授权由目标运行环境提供。本次未连接外部 MCP 服务，也未运行外部 Skill。
- **临时会话范围**。当前 Worker 提供批准和吊销接口，未提供账号级活跃访客查询。两处卡片展示本页批准且仍在有效期内的授权，其中可能有访客尚未领取的授权。页面重载后无法从 Worker 恢复这份列表。
- **IM 在线绑定与推送**。当前 Worker 从部署环境的 `IM_CHANNELS` 和各平台签名密钥变量读取渠道，`/api/im/notify` 用于单次发送，平台 Webhook 路由用于接收回调。Web 已实现 `GET` 和 `POST /api/im/channels` 客户端契约及带模拟响应的保存测试，实际 Worker 的这两种请求均返回 `404`，页面保持设置不可提交。当前版本中，用户无法在配置页在线保存 Bot 绑定及事件订阅，本次未实际向四个平台推送通知。

## 补充联调

- 以测试存储与模拟上游配额网关运行真实 Worker 模块和 Web 客户端。六位码批准返回 `200`、访客领取返回 `200`、服务端拒绝访客进行嵌套批准返回 `403`、吊销返回 `200`、吊销后原令牌访问返回 `401`。
- 使用带签名的测试主控令牌在当前 Worker 中直接探测缺失接口，输出如下。

```text
GET /api/im/channels 404 {"error":"not_found"}
POST /api/im/channels 404 {"error":"not_found"}
GET /api/auth/device/sessions 404 {"error":"not_found"}
Web IM client propagates HTTP status 404 without response details.
```

## 架构与修改范围

对 `web/src/`、`web/runtime/`、`web/build.mjs` 和 `web/sw.js` 的 28 个生产文件计算物理行数，并以 TypeScript AST 检查所有带函数体的节点。模块、文件和函数均符合任务行数上限。`web/src/app.ts` 为 595 行。只在 `web/` 与本报告写入，未执行 Git 写操作，未安装或添加 npm 依赖。

```text
web/src/catalog.ts 173 / 320
web/src/device_pairing.ts 253 / 260
web/src/im_channels.ts 220 / 220
{"files":28,"maxFile":{"path":"web/runtime/app.js","lines":596},"maxFunction":{"path":"web/src/api.ts","start":227,"name":"createApi","lines":119}}
```

## 验收命令及原始输出

使用系统 Node `v26.12.1`。构建和一致性检查均只输出 Node 关于实验性类型擦除 API 的警告。

### 重新生成运行产物

`node web/build.mjs` 退出 `0`。

```text
(node:3) ExperimentalWarning: stripTypeScriptTypes is an experimental feature and might change at any time
(Use `node --trace-warnings ...` to show where the warning was created)
```

### 运行产物一致性

`node web/build.mjs --check` 退出 `0`。

```text
(node:3) ExperimentalWarning: stripTypeScriptTypes is an experimental feature and might change at any time
(Use `node --trace-warnings ...` to show where the warning was created)
```

### Web 全量测试

`node --test --test-isolation=none web/tests/*.test.ts` 退出 `0`。

```text
✔ Worker auth headers are scoped per in-memory session, with no browser credentials or caching (49.509234ms)
✔ explicit Worker escalation maps two targets and retains the selected project on dispatch (9.598306ms)
✔ controller approval submission uses the one-time token and guest cleanup uses chat/end (2.907696ms)
✔ untrusted JWT claims are used only to select the in-memory role and session label (1.328133ms)
✔ catalog admits only curated permissions and keeps selections exclusively in the portable layer (4.510716ms)
✔ catalog waits for authenticated account confirmation and never restores a temporary profile (17.077212ms)
✔ pairing uses exact approval and revocation routes and refuses forbidden guest scopes before sending (4.39812ms)
✔ temporary session hides both pairing panels and blocks a synthetic submission (3.128552ms)
✔ IM channel controls submit switch state and render only safe masked suffixes (9.369234ms)
✔ SSE framing preserves split UTF-8, CRLF and multi-line data (13.371535ms)
✔ each session assembles its own split SSE reply while switching (4.306765ms)
▶ escalation waits for an explicit route and consumes either choice once
  ✔ cloud_container (0.992761ms)
  ✔ bound_device (0.364046ms)
✔ escalation waits for an explicit route and consumes either choice once (2.392417ms)
✔ expired escalation cannot dispatch a route (0.925158ms)
✔ temporary close, mode switches and logout never touch browser storage or preserve guest history (1.095736ms)
✔ clearing a temporary session aborts its request and drops late transport data (0.405668ms)
✔ portable settings synchronize only after opt-in, with machine-local data isolated by device (1.079777ms)
✔ Worker portable profile accepts prompts and hotkeys and blocks embedded sensitive values (0.439334ms)
✔ memory sharing requires an explicit project scope and always denies device and guest memory (0.44464ms)
✔ telemetry defaults to essential, applies every pipeline tier, and switches off in one action (0.449961ms)
✔ hydration accepts only portable fields and leaves per-device settings and both quotas intact (0.603191ms)
✔ device and approval snapshots show the consent details and retain the nonce internally (0.612505ms)
✔ only one submission is sent when approval controls are pressed concurrently (0.45537ms)
✔ remote rejection is submitted once and a failed submission cannot be replayed (0.369364ms)
✔ expired writes cannot be approved or rejected and remain expired on replay (0.325774ms)
✔ clearing the mesh aborts a pending decision and discards all display state and replay records (0.460653ms)
✔ chat text, incremental updates and status content never enter an HTML parser (0.309807ms)
✔ remote device names and approval paths and commands render literally (0.286281ms)
✔ a mobile guest write waits for its one-use step-up and relays opaque ciphertext both ways (88.527917ms)
✔ offline PWA reopens its static shell and online refresh syncs only the portable profile (106.63206ms)
✔ ordinary profile edits preserve account telemetry and one-click off keeps reconnect synchronization active (63.067143ms)
✔ the installable HTML shell includes the app controls, manifest and correctly sized icons (4.005673ms)
✔ precaching covers every linked asset and generated runtime module, and activation deletes only its old cache (10.886603ms)
✔ offline fallback restores the shell while API, private, cross-origin and non-GET traffic bypass the cache (3.852883ms)
ℹ tests 35
ℹ suites 0
ℹ pass 35
ℹ fail 0
ℹ cancelled 0
ℹ skipped 0
ℹ todo 0
ℹ duration_ms 674.971959
```

### TypeScript 类型检查

`desktop/ui/node_modules/.bin/tsc -p web/tsconfig.json --noEmit` 退出 `0`，标准输出和标准错误均为空。
