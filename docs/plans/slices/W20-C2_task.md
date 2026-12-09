# Slice `W20-C2`: `kiana-cloud` Phase 1B — 单容器 Node + SQLite 自托管运行时（打破 Cloudflare 单点依赖）

## 1. 严格边界与禁令
- **工作仓库**：`/home/ctyun/code/kiana-cloud`（独立零 npm 依赖 TypeScript/Node 仓库，**禁止修改 `/home/ctyun/code/kiana` 内任何代码文件**，仅将最终中文结果报告写入 `/home/ctyun/code/kiana/docs/plans/slices/W20-C2_result.md`）。
- **唯一可修改路径**：
  - `/home/ctyun/code/kiana-cloud/worker/src/self_host/**`（新建）
  - `/home/ctyun/code/kiana-cloud/worker/tests/self_host.test.ts`（新建）
  - `/home/ctyun/code/kiana-cloud/deploy/Dockerfile`（新建）
  - `/home/ctyun/code/kiana-cloud/deploy/docker-compose.yml`
  - `/home/ctyun/code/kiana-cloud/deploy/.env.example`
  - `/home/ctyun/code/kiana/docs/plans/slices/W20-C2_result.md`
- **绝对禁止修改**：`worker/src/index.ts`、`worker/src/upstream_gateway.ts`、`worker/src/hub/**`、`web/**`；禁止引入任何 npm 依赖（直接使用 Node 22+ 原生 `node:http`、`node:sqlite` `DatabaseSync`、`WebSocket`/`fetch` 标准 API）；禁止任何 `git` 写操作。
- **权威参考**：阅读 `/home/ctyun/code/kiana-cloud/worker/src/index.ts`、`worker/src/worker.ts`、`worker/src/durable_session.ts`、`deploy/docker-compose.yml` 与 `docs/ARCHITECTURE_AND_PRD.md`。

## 2. 核心设计清单
1. **基于 `node:sqlite` 的 Durable Object Storage 适配层（`worker/src/self_host/sqlite_storage.ts`）**：
   - 实现与 Cloudflare `DurableObjectStorage` 兼容的持久化 KV/Transaction/Alarm 接口（WAL 模式、事务原子性、按 DO Namespace + Object ID 严格分表/分前缀隔离，支持 `:memory:` 与磁盘 SQLite 文件路径，支持单测重启复读验证持久化！）。
2. **本地 DO Namespace 路由与 Node HTTP/SSE 自托管入口（`worker/src/self_host/server.ts`）**：
   - 将现有 `worker/src/index.ts` 默认导出的 `fetch(request, env, ctx)` 无缝托管在标准 `node:http` 服务器上（支持流式 SSE 响应、优雅关停 `SIGINT`/`SIGTERM`、健康检查 `/healthz`、严格脱敏错误日志、从环境变量读取 `PORT`/`HOST`/`KIANA_SQLITE_PATH` 及全部 Worker Env）；
   - 兼容现有全部路由（`/api/v1/*`、`/api/auth/device/*`、`/api/im/*`、`/api/v1/quota`）并持久化重启不丢会话/设备/IM 配置状态！
3. **完善单容器自托管部署包（`deploy/Dockerfile`、`deploy/docker-compose.yml`、`deploy/.env.example`）**：
   - 提供精简 Node 22+ Alpine `deploy/Dockerfile`（非 root 用户运行、内置 `/healthz` HEALTHCHECK、挂载 `/data/kiana.sqlite`）；
   - 在 `deploy/docker-compose.yml` 中补齐 `kiana-worker-local` 服务与卷定义，使其与 `caddy` + 原版 `new-api` + 可选 `easytier-bootstrap` 开箱闭环协同。
4. **端到端自托管集成测试（`worker/tests/self_host.test.ts`）**：
   - 启动真实 SQLite 文件支持的本地实例（支持双工或本机回环 HTTP 测试，若沙箱禁止回环 TCP 则同时提供内存 Request/Response 路径验证 + 真实 HTTP 路径测试供宿主机复跑！），验证：
     - 写入会话/便携配置/设备配对数据 → 关闭并重建 SQLite 存储实例 → 数据 100% 持久留存；
     - SSE 流式透传与优雅关停正常；
     - 不同 DO Namespace/ID 之间零串库污染。

## 3. 验收命令（全部必须退出 0）
```bash
cd /home/ctyun/code/kiana-cloud && npm test
cd /home/ctyun/code/kiana-cloud && node --test worker/tests/self_host.test.ts
```
- 完成后将中文结果报告写入 `/home/ctyun/code/kiana/docs/plans/slices/W20-C2_result.md`。
