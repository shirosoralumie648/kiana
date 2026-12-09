# W20-C2 结果报告

## 实现结果

- `worker/src/self_host/sqlite_storage.ts` 使用原生 `node:sqlite`。磁盘数据库启用 WAL 和 `synchronous=FULL`，测试可用 `:memory:`。KV 和 Alarm 均按 Durable Object Namespace 和 Object ID 隔离，支持批量 KV、范围查询和原子事务。运行时会在重启后继续派发持久化的 Alarm。
- `worker/src/self_host/server.ts` 将现有 Worker 入口接入 Node HTTP，提供五个本地 Durable Object 绑定。现有 `/api/v1/*`、`/api/auth/device/*`、`/api/im/*` 和 `/api/v1/quota` 继续使用原有的路由和鉴权逻辑。Node 入口提供 `/healthz`、SSE 逐块转发和 Mesh WebSocket 升级，并在收到 `SIGINT` 或 `SIGTERM` 时排空进行中的请求，超时后取消请求并关闭 SQLite。运行时错误日志只输出固定事件描述。 [Node HTTP API](https://nodejs.org/api/http.html)
- 部署入口选用 `node:22-alpine`，以 `node` 用户运行，由容器直接探测 `/healthz`。Compose 将 `/data/kiana.sqlite` 放在 `kiana_worker_data` 命名卷中，Caddy 通过内网转发给 Worker，Worker 默认调用原版 `new-api:3000`，EasyTier 由 `p2p` 配置按需启用。代理转发头只在开启 `KIANA_TRUST_PROXY` 时使用，Compose 在内网启用该选项，直接启动默认关闭。可选内部服务使用 `CONTAINERS_URL` 和 `TELEMETRY_SINK_URL`。

## 验收

| 命令（工作目录 `/home/ctyun/code/kiana-cloud`） | 结果 |
| --- | --- |
| `npm test` | 退出码 0，21 个测试文件通过 |
| `node --test worker/tests/self_host.test.ts` | 退出码 0 |
| `node --test --test-isolation=none worker/tests/self_host.test.ts` | 退出码 0，5 项通过，1 项因回环监听 `EPERM` 跳过 |
| `docker compose --env-file deploy/.env.example -f deploy/docker-compose.yml config --quiet` | 退出码 0 |
| 设置测试用 `EASYTIER_NETWORK_SECRET` 后执行同一 Compose 校验并启用 `--profile p2p` | 退出码 0 |
| `node web/build.mjs --check` | 退出码 0 |

集成测试使用磁盘 SQLite 重开实例，复读会话历史、便携配置、同步记忆、设备配对与授权状态、Mesh 设备绑定和 IM 渠道配置。另验证了并发领取设备令牌只成功一次，重启后仍可用该令牌查询配额。存储测试覆盖了 Namespace 和 ID 隔离、并发事务、回滚及重启后的 Alarm 派发。临时访客会话继续由现有 Worker 在内存中管理。

## 验证条件

本地测试使用 Node `v26.12.1`。沙箱内执行了内存 `Request` / `Response` 流程和基于双工连接的 Node HTTP 验证，确认 SSE 首块在上游结束前到达，关停会等待流结束。Mesh 双工用例验证了无效令牌返回 `401`、有效连接返回 `101`，以及设备问候和心跳应答。允许监听回环的宿主机可重跑 `node --test worker/tests/self_host.test.ts` 验证实际 TCP 连接。

Docker 守护进程套接字在当前沙箱内无法连接，因此镜像构建和 Compose 实容器联调未验证。默认部署环境的网关配置已通过本地加载检查，设备授权和配额测试使用模拟 `new-api` 上游。入口故障探针传入了带模拟密码的非法内部服务 URL，进程只输出固定的启动失败信息。
