# W7-P7 Cloud Worker 与 Mobile PWA 联调结果

2026 年 12 月 2 日在仓库根目录完成验收，使用 Node.js v26.12.1 和仓库现有的 TypeScript 6.0.3。新增 3 个端到端测试文件、13 个用例。任务书指定的 3 条命令均退出 0，按用例展开运行共 69 项通过。

## 五条链路的验证结果

| 链路 | 已验证结果 |
| --- | --- |
| 网关配额与故障切换 | PWA 对话经过 Worker 和 Session 对象。主 `new-api` 分别返回 429、503 时，备用 `sub2api` 接收相同请求体及请求幂等键，备端 SSE 结果进入移动端对话。401、403 在主端停止，对话和配额调用均收到通用 502，响应体和响应头没有附带上游错误原文、凭据或私有路径。`new-api /api/usage/token/` 和 `sub2api /v1/usage` 的余额、用量、单位及限速正确映射到统一响应，移动端可读取归一化余额。 |
| 临时登录与清理 | 测试了 JWT 固定会话 ID 的访客和使用 `X-Kiana-Mode: ephemeral` 的主控临时会话。会话内可连续聊天、使用临时记忆并列出绑定设备。显式退出后对话、设备列表和迟到审批请求返回 410，令牌到期后相关请求返回 401。退出及未主动退出而到期均取消进行中的 SSE 与上游生成。临时会话无持久存储读写，Mesh 持久数据没有随访客操作增加，同账号的新临时会话及相同 ID 的持久会话都没有继承旧历史或记忆。遥测提交被拦截，接收服务调用次数为 0。 |
| 免 SSH 远控、Step-Up 与 E2EE | 移动端访客提交加密写入任务，设备 WebSocket 在持久主控批准前收不到任务。挑战令牌仅向持久主控发放，批准返回 200，原样重放返回 410 `approval_unavailable`，设备只接收一次派发。请求及回执的信封字段序列化结果逐字节相同，测试端点使用 X25519 与 ChaCha20-Poly1305 解密验证，Worker 侧 HTTP、WebSocket 和持久存储没有发现测试明文。重复密文回执序号被忽略。退出后持久主控也无法查询该访客的任务及其待审批项。 |
| 四管道遥测隐私 | 默认 `essential` 向接收服务交付 Crash Diagnostics 的崩溃次数、耗时和 Usage Billing 用量汇总，丢弃 Product Metrics 和 Agent Audit 的内容级事件。覆盖 `off`、`diagnostics`、`full`、账号档位、部署上限和请求主动降档。核对接收服务实际收到的请求，验证本机绝对路径、Bearer 值、带标签的 Token 和 API Key 被擦除，计费在 `full` 下仍只有汇总。移动端临时模式将遥测显示为关闭。普通配置保存保留已关闭的账号遥测，一键关闭后跨端配置仍能重连同步。 |
| PWA 离线、重连与配置隔离 | 执行真实 `sw.js` 安装和请求处理逻辑，断网时从缓存打开静态页面，配置、对话和其他 API 流量不进入静态缓存。挂载实际 PWA 入口，在浏览器 `online` 事件后重新加载另一端保存的模型和主题。用户全局记忆和授权项目记忆可读，非便携配置和 `DeviceLocal` 记忆写入被拒绝或在客户端保留在本地。测试进一步检查 Worker 持久数据没有本机路径、凭据或设备局部记忆，其他账号也未取得便携档案。 |

新增用例分布在以下文件。

- 8 项网关及临时会话测试。[e2e_gateway_session.test.ts](../../../cloud/kiana-worker/tests/e2e_gateway_session.test.ts)
- 2 项遥测准入与脱敏测试。[e2e_telemetry_privacy.test.ts](../../../cloud/kiana-worker/tests/e2e_telemetry_privacy.test.ts)
- 3 项远控、离线重连及隐私设置测试。[e2e_worker_flow.test.ts](../../../web/tests/e2e_worker_flow.test.ts)

## 实现与范围

- Worker 停止对上游 401、403 重试，保留通用错误响应。遥测脱敏补齐自由文本中的 `token:<值>`，临时会话关闭时释放已取消的到期计时器。
- PWA 在重连时刷新设备和正在查看的配置，移动 API 支持发送已加密的信封及读取任务结果。临时模式禁用遥测控制。普通配置保存只在用户调整档位时发送新的遥测值，并跟踪配置版本以免旧读取覆盖并发保存。
- 新增严格的 Web TypeScript 工程配置。将 PWA 启动逻辑拆为短方法，拆分基线 1,067 行的样式并保持级联顺序与原有字节。Service Worker 更新了缓存版本和静态清单，浏览器运行模块已重新生成。
- 行数检查覆盖两端 36 个生产文本和其中 718 个函数体，包含生成模块、静态 HTML、CSS 和 Service Worker。最大文件为 `web/runtime/app.js` 的 600 行，最长函数为 `createApi` 的 108 行。
- 实施仅写入 `cloud/kiana-worker/`、`web/` 和本报告。未执行 Git 写操作、Cargo 命令或 npm 安装，未修改 Rust、Cargo 配置、锁文件或 `desktop/`。

## 验收命令与实际输出

### 1. Worker 与 Web 测试

```bash
node --test cloud/kiana-worker/tests/*.test.ts web/tests/*.test.ts
```

退出码 0。Node 默认隔离模式按测试文件汇总。

```text
✔ cloud/kiana-worker/tests/e2e_gateway_session.test.ts (1120.384804ms)
✔ cloud/kiana-worker/tests/e2e_telemetry_privacy.test.ts (805.253233ms)
✔ cloud/kiana-worker/tests/http_routes.test.ts (951.809887ms)
✔ cloud/kiana-worker/tests/mesh_hub.test.ts (724.522321ms)
✔ cloud/kiana-worker/tests/session.test.ts (706.114625ms)
✔ cloud/kiana-worker/tests/telemetry_ingest.test.ts (469.015907ms)
✔ cloud/kiana-worker/tests/upstream_gateway.test.ts (518.881865ms)
✔ web/tests/api.test.ts (489.27786ms)
✔ web/tests/chat_store.test.ts (499.172222ms)
✔ web/tests/config_center.test.ts (452.473508ms)
✔ web/tests/device_mesh.test.ts (488.96837ms)
✔ web/tests/dom.test.ts (452.030099ms)
✔ web/tests/e2e_worker_flow.test.ts (991.291529ms)
✔ web/tests/pwa.test.ts (591.977986ms)
ℹ tests 14
ℹ suites 0
ℹ pass 14
ℹ fail 0
ℹ cancelled 0
ℹ skipped 0
ℹ todo 0
ℹ duration_ms 1154.263433
```

### 2. Worker 严格类型检查

```bash
desktop/ui/node_modules/.bin/tsc -p cloud/kiana-worker/tsconfig.json --noEmit
```

退出码 0。标准输出和标准错误均为空。

### 3. Web 严格类型检查

```bash
desktop/ui/node_modules/.bin/tsc -p web/tsconfig.json --noEmit
```

退出码 0。标准输出和标准错误均为空。

### 补充核验

按用例展开的补充运行命令和汇总如下，退出码 0。

```bash
node --test --test-isolation=none cloud/kiana-worker/tests/*.test.ts web/tests/*.test.ts
```

```text
ℹ tests 69
ℹ suites 0
ℹ pass 69
ℹ fail 0
ℹ cancelled 0
ℹ skipped 0
ℹ todo 0
ℹ duration_ms 1672.51367
```

`node web/build.mjs --check` 退出 0，仅输出 Node 的 `stripTypeScriptTypes` 实验特性警告。另以字节比较确认两份 CSS 按 HTML 加载顺序拼接后与原 CSS 完全一致。

## 验收边界

- 测试串联真实 PWA 源码、Worker 公共 HTTP 路由、Session 与 Mesh 对象逻辑。上游 HTTP、Cloudflare 存储绑定、设备 WebSocket、浏览器 DOM 和 Cache Storage 由本地测试替身提供。实际部署、真机交互和真实设备写盘或命令执行未运行。
- 按现有权限约定，Step-Up 覆盖临时会话的写入或执行请求，由持久主控批准。PWA API 测试使用端点预先加密的信封验证透传。页面远控表单仍使用现有明文请求，密钥配对与表单内加密未纳入本次交付。
- 临时清理以流取消、旧请求拒绝、新会话无旧上下文和存储无读写来验证，范围为应用状态与绑定访问。实例内保留最小关闭标记以拒绝迟到请求。独立配额接口仍按 JWT 的有效期鉴权，实例回收后的显式撤销取决于签发端。
