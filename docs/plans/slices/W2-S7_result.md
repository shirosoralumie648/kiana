# W2-S7 结果报告

已完成 `cloud/kiana-worker/` 的 Cloudflare Worker 和两个 Durable Object。Node v26.12.1 下，任务书列出的四条验收命令均以状态码 0 退出。原样执行 `node --test` 通过 5 个测试文件，逐用例运行确认 29 项通过。工作区使用原生 TypeScript 类型剥离和 Web 标准 API，验收未安装 npm 依赖或调用 Rust/Cargo。

## 架构与接口

| 组件 | 已交付内容 |
| --- | --- |
| Worker 入口 | `GET /health`、`POST /api/v1/chat`、`POST /api/v1/escalation/decide`、`GET /api/v1/quota`、设备与遥测路由、记忆与配置同步。部署入口绑定 `SESSION_DO` 和 `MESH_HUB_DO`，通过签名凭据隔离账号和角色。 |
| 会话与升级 | 默认轻量对话透传 `/v1/chat/completions` 或 `/v1/responses` 的 SSE，完整对话轮次进入持久历史。识别常见中英文执行请求后发出 `escalation` 事件，确认一次后才请求 `CONTAINERS` 或派发给已绑定设备。持久会话按账号和项目隔离，项目访问受签名白名单约束。 |
| 上游配额网关 | `new-api` 默认查询 `/api/usage/token/`，`sub2api` 默认查询 `/v1/usage`。标准化配额与余额，支持扩展查询路径、主备重试退避、敏感请求头隔离和流式凭据脱敏。 |
| 会话记忆与配置 | `/api/v1/sync/memory` 同步 `UserGlobal` 与明确授权项目的 `ProjectShared`，聊天可注入匹配条目。`/api/v1/sync/config` 限于便携配置。访客的对话、临时记忆和待升级任务保存在 RAM，结束时清空并取消进行中的流。 |
| 设备 Mesh | `/api/v1/mesh/devices` 管理注册与状态，设备从 `/api/v1/mesh/connect` 主动建立出站 WSS 并发心跳。`dispatch` 派发及查询结果，`approve` 由持久主控审批访客写入。审批绑定任务、一次性消费并限时失效。E2EE 密文信封原样透传，按发送会话和回复任务检查序号。 |
| 四管道遥测 | `/api/v1/telemetry/ingest` 按服务端上限、账号设置和请求档位过滤 Product Metrics、Crash Diagnostics、Usage Billing、Agent Audit。`essential` 默认只通过经脱敏的崩溃与计费汇总，`diagnostics` 增开产品指标，`full` 增开审计，`off` 关闭全部。送达可选 `TELEMETRY_SINK` 前再次脱敏。 |

仓库中未找到任务书引用的 `kiana_cloud_mesh_and_telemetry_design.md`。实现以 W2-S7 任务书为准，使用 W2-S2 的遥测准入矩阵和 W2-S6 的同步范围、E2EE 字段核对。任务分级使用确定性规则覆盖常见中英文表达。部署采用签名 JWT 接入身份签发方，配额接口显示配置凭据的上游余额。

验收使用模拟上游 SSE、内存 Durable Object 命名空间、模拟 WSS 和服务绑定。真实 Cloudflare 部署、`kiana connect` 客户端、容器实例、实际网关与遥测接收服务的联调仍需部署环境。可选容器运行服务须实现隔离、幂等提交、访客到期和退出清理。访客内容退出后从 Worker 内存清除，平台实例重启后的凭据撤销由签发方控制。

## 文件清单

下表路径以 `cloud/kiana-worker/` 为基准。

| 路径 | 职责 |
| --- | --- |
| `wrangler.toml`、`package.json`、`tsconfig.json`、`README.md` | 部署绑定与迁移、零依赖包配置、TypeScript 配置、接口与部署说明。 |
| `src/index.ts`、`src/worker.ts`、`src/cloudflare_workers.d.ts` | HTTP 路由、Cloudflare 平台入口和最小类型声明。 |
| `src/http.ts`、`src/identity.ts` | HTTP 辅助、限量请求解析和 JWT 身份校验。 |
| `src/upstream_gateway.ts` | 两种网关的 SSE、配额格式和主备故障切换。 |
| `src/escalation_router.ts`、`src/escalation_targets.ts` | 执行请求识别、升级提示和确认后的目标派发。 |
| `src/durable_session.ts` | 持久会话、临时会话、同步资料及流式输出。 |
| `src/mesh_hub.ts`、`src/mesh_protocol.ts` | 控制中枢、设备协议、心跳、审批及密文信封。 |
| `src/telemetry_ingest.ts` | 遥测准入、字段过滤及脱敏批次交付。 |
| `tests/http_routes.test.ts`、`tests/mesh_hub.test.ts`、`tests/session.test.ts`、`tests/telemetry_ingest.test.ts`、`tests/upstream_gateway.test.ts` | 端到端 HTTP 测试和各模块专项测试。 |

中文结果报告位于 `docs/plans/slices/W2-S7_result.md`。

## 验收命令与原始输出

`node -v`

```text
v26.12.1
```

`node --test cloud/kiana-worker/tests/*.test.ts`

```text
✔ cloud/kiana-worker/tests/http_routes.test.ts (420.393069ms)
✔ cloud/kiana-worker/tests/mesh_hub.test.ts (291.267664ms)
✔ cloud/kiana-worker/tests/session.test.ts (332.086161ms)
✔ cloud/kiana-worker/tests/telemetry_ingest.test.ts (300.281332ms)
✔ cloud/kiana-worker/tests/upstream_gateway.test.ts (281.65505ms)
ℹ tests 5
ℹ suites 0
ℹ pass 5
ℹ fail 0
ℹ cancelled 0
ℹ skipped 0
ℹ todo 0
ℹ duration_ms 438.85491
```

`wc -l cloud/kiana-worker/src/*.ts cloud/kiana-worker/tests/*.test.ts`

```text
     5 cloud/kiana-worker/src/cloudflare_workers.d.ts
   586 cloud/kiana-worker/src/durable_session.ts
    90 cloud/kiana-worker/src/escalation_router.ts
    61 cloud/kiana-worker/src/escalation_targets.ts
    99 cloud/kiana-worker/src/http.ts
   100 cloud/kiana-worker/src/identity.ts
   214 cloud/kiana-worker/src/index.ts
   448 cloud/kiana-worker/src/mesh_hub.ts
   101 cloud/kiana-worker/src/mesh_protocol.ts
   218 cloud/kiana-worker/src/telemetry_ingest.ts
   410 cloud/kiana-worker/src/upstream_gateway.ts
    34 cloud/kiana-worker/src/worker.ts
   369 cloud/kiana-worker/tests/http_routes.test.ts
   183 cloud/kiana-worker/tests/mesh_hub.test.ts
   216 cloud/kiana-worker/tests/session.test.ts
   143 cloud/kiana-worker/tests/telemetry_ingest.test.ts
   229 cloud/kiana-worker/tests/upstream_gateway.test.ts
  3506 总计
```

`git status --short -- cloud/kiana-worker/`

```text
?? cloud/kiana-worker/
```

## 补充验证

使用仓库现有 TypeScript 编译器运行 `node desktop/ui/node_modules/typescript/bin/tsc --project cloud/kiana-worker/tsconfig.json`，退出码为 0，无输出。使用本机 Bun 解析 `wrangler.toml`，确认了 TOML 语法、两项绑定、迁移类名和入口文件。

关闭测试隔离可在此 Node 版本下显示全部命名用例。以下为补充运行的原始输出。

`node --test --test-isolation=none cloud/kiana-worker/tests/*.test.ts`

```text
✔ public HTTP health and CORS work while account routes require a valid access token (60.910795ms)
✔ mobile HTTP chat streams through both generation formats and carries completed turns across requests (26.351632ms)
✔ public quota route returns new-api and sub2api balances without reflecting caller credentials (4.610101ms)
✔ execution chat offers both escalation choices and invokes an isolated container only after the explicit decision (7.20378ms)
✔ device escalation waits for a persistent controller’s one-time guest write approval (41.190407ms)
✔ account sync exposes only portable config and authorized global or project memories (18.354976ms)
✔ HTTP telemetry applies saved privacy, server ceiling, redaction and guest exclusion before delivery (9.938212ms)
✔ ephemeral HTTP chat keeps context in RAM and end clears access with zero session storage calls (14.703915ms)
✔ Mesh enrolls and revokes the credential revision, with heartbeat and online expiry (5.609099ms)
✔ Guest writes wait for a controller token and an approval can dispatch only once (4.506444ms)
✔ Expired and denied approvals never dispatch, and session end drops RAM state (5.698427ms)
✔ Mesh relays E2EE ciphertext unchanged and enforces independent monotonic reply sequences (4.924055ms)
✔ Mesh enforces the declared device policy and marks an oversized result as truncated (3.802216ms)
✔ session streams mobile SSE unchanged and restores complete pairs across object reloads and API modes (5.559606ms)
✔ execution detection covers both languages without escalating technical explanation or writing (10.952553ms)
✔ escalations require an explicit one-time choice, survive durable reload and expire (4.788733ms)
✔ ephemeral sessions keep turns, memories and pending choices in RAM; end cancels active SSE (5.766664ms)
✔ memory sync rejects local and ephemeral scopes, keeps projects separated, and config permits portable data only (7.210694ms)
✔ telemetry accepts all four pipelines according to the configured privacy tier (1.372566ms)
✔ telemetry defaults to essential, and clients may lower but cannot raise the trusted tier (1.251215ms)
✔ essential crash and billing expose only allowlisted summary fields, even if clients send raw details (1.037644ms)
✔ full telemetry redacts nested bearer and API credentials and absolute paths before the sink (0.759744ms)
✔ telemetry rejects bad or oversized batches without partial delivery and hides sink errors (2.193002ms)
✔ gateway proxies chat and responses SSE with bounded credential and header propagation (2.770926ms)
✔ quota normalization reads native new-api token allowance and sub2api usage formats (2.296567ms)
✔ retryable streaming failures fail over in channel order with exponential backoff and bounded Retry-After (1.821979ms)
✔ authentication stays isolated when quota fails over to a different gateway and quota path (1.170044ms)
✔ non-retryable errors are sanitized and an opened stream never gets replayed (2.259753ms)
✔ an upstream that stalls before headers times out and client abort stops failover (6.886158ms)
ℹ tests 29
ℹ suites 0
ℹ pass 29
ℹ fail 0
ℹ cancelled 0
ℹ skipped 0
ℹ todo 0
ℹ duration_ms 413.253707
```
