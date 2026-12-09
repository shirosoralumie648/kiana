# W2-S7 任务书（CLOUD-W5）：构建 Cloudflare Workers + Durable Objects 移动端开箱即用大脑 `cloud/kiana-worker/`

## 目标
本切片是纯 TypeScript / Node 26 工作区（**零 Rust 改动、零 Cargo 锁竞争、零外部 npm 网络安装**），落地 `kiana_cloud_mesh_and_telemetry_design.md` 的 **方案 B（移动端开箱即用对话大脑 + `new-api`/`sub2api` 配额中转 + 按需升级云容器/本机 `kiana connect` + 免 SSH 远控信令 + 四管道遥测接收端）**，并在本机 Node v26.12.1 下用原生 `node --test` 跑通完整自动化测试！

## 独占文件所有权（严禁修改此列表之外的任何文件！）
- NEW `cloud/kiana-worker/**`（所有配置、TS 源码、测试与 README）
- NEW `docs/plans/slices/W2-S7_result.md`

## 硬约束
1. **git 只读**：严禁运行 `git commit`、`git add`、`git checkout`、`git reset`、`git stash`、`git clean`。
2. **零外部网络依赖**：本机运行在离线沙箱，严禁运行 `npm install` 联网拉包！利用本机 Node v26.12.1 原生 TypeScript 类型剥离（`node --test` 直接运行 `.ts` 测试，采用纯 TypeScript 可剥离语法：避免 `enum` / `parameter properties`，使用 `as const` 对象与 `type`/`interface`！）编写零外部依赖、同时兼容 Cloudflare Workers Web Standards Runtime（`Request`/`Response`/`ReadableStream`/`WebSocket`/`crypto.subtle`）的干净工程代码！
3. **严禁触碰 `crates/`、`Cargo.toml`、`docs/plans/plan/`、`desktop/`、`web/`**。

## 必须交付的完整模块与功能（`cloud/kiana-worker/`）
1. `cloud/kiana-worker/wrangler.toml` & `package.json` & `tsconfig.json` & `README.md`：
   - 标准 Cloudflare Workers + Durable Objects 绑定配置（`SESSION_DO`、`MESH_HUB_DO`、`CONTAINERS` 可选按需绑定、环境变量 `UPSTREAM_GATEWAY_URL`/`UPSTREAM_GATEWAY_KIND`=`new-api|sub2api`）。
2. `cloud/kiana-worker/src/upstream_gateway.ts`：
   - 对接 `new-api` 与 `sub2api` 的薄适配层 `UpstreamQuotaGateway`：统一 `/v1/chat/completions` 与 `/v1/responses` 流式代理、配额/余额查询解析、主备 channel 故障切换与重试退避、请求头透传与敏感 key 脱敏。
3. `cloud/kiana-worker/src/escalation_router.ts`：
   - 移动端对话任务分级路由器：默认普通问答/分析/写作直接走云端轻量流式对话（ChatGPT 级开箱即用体验，零容器冷启动）；当检测到需要 Shell/Git/代码构建/本地文件系统操作时，返回结构化 `EscalationPrompt` 让用户二选一：**① 按需拉起隔离云容器** 或 **② 路由到用户账户已绑定的本机 `kiana connect` 设备**（绝不静默越权执行！）。
4. `cloud/kiana-worker/src/durable_session.ts`：
   - Durable Object 兼容会话大脑 `KianaSessionBrain`：维护多轮对话历史、经验记忆注入点（只同步 `UserGlobal`/`ProjectShared`，严禁写入 `EphemeralSession` 持久化状态）、支持 `--ephemeral` 访客零落盘 RAM-only 模式（会话结束立即清零内存状态）、流式 SSE 输出。
5. `cloud/kiana-worker/src/mesh_hub.ts`：
   - 免 SSH 设备互联中心 `DeviceMeshHub`：管理已绑定设备的出站连接会话与心跳、远控任务派发、对临时登录访客发起写操作强制要求手机/主控端 **Step-up Approval** 一次性令牌确认（防重放、超时失效）、透传可选 E2EE 密文信封（服务端不解密代码/终端帧）。
6. `cloud/kiana-worker/src/telemetry_ingest.ts`：
   - 四管道遥测分级接收与隐私过滤门禁（`off` / `essential` 默认 / `diagnostics` / `full`），对 Bearer token / API key / 本地绝对路径做强制服务端二次脱敏。
7. `cloud/kiana-worker/src/index.ts`：
   - 统一 Cloudflare Workers `fetch(request, env)` 入口路由：`/health`、`/api/v1/chat`（SSE）、`/api/v1/escalation/decide`、`/api/v1/quota`、`/api/v1/mesh/devices`、`/api/v1/mesh/dispatch`、`/api/v1/mesh/approve`、`/api/v1/telemetry/ingest`、`/api/v1/sync/memory`、`/api/v1/sync/config`。
8. `cloud/kiana-worker/tests/*.test.ts`：
   - 使用 `node:test` + `node:assert/strict` 编写完整端到端单元与 HTTP 路由测试（mock `fetch` 模拟 `new-api`/`sub2api` SSE 流，覆盖：移动端直接对话、触发容器/本机升级二选一、`new-api`/`sub2api` 配额与主备切换、`ephemeral` 零持久化、Mesh 远控 + Step-up 防重放 + E2EE 透传、4 管道遥测隐私档位过滤与脱敏）。

## 验证命令（必须逐条执行并贴原始输出到 `docs/plans/slices/W2-S7_result.md`）
```bash
node -v
node --test cloud/kiana-worker/tests/*.test.ts
wc -l cloud/kiana-worker/src/*.ts cloud/kiana-worker/tests/*.test.ts
git status --short -- cloud/kiana-worker/
```

完成后将中文结果报告（含架构接口摘要、文件清单与完整 `node --test` 原始输出）写入 `docs/plans/slices/W2-S7_result.md`。
