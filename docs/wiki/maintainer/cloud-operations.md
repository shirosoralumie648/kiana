# Cloud 发布与运维

| 页面字段 | 内容 |
| --- | --- |
| 页面范围 | 账号服务探针、日志、状态页、预览、回滚和恢复 |
| 负责维护者 | `cloud/` 服务与发布运维维护者 |
| 最后核对 | 2027-01-01 |
| 权威性 | 部署行为以 Cloud 源码、配置、迁移和运维脚本为准 |

## 探针和告警

远程 `npm run doctor` 通过 [Cloudflare GraphQL Analytics](https://developers.cloudflare.com/analytics/graphql-api/tutorials/querying-workers-metrics/) 查询目标账号和 Worker 最近 15 分钟的请求数和 CPU P99。P99 是 99% 请求的 CPU 时间不超过的值，单位换算为毫秒。它不包含等待网络的时间。优先使用[当前版本配置](https://developers.cloudflare.com/api/workers/legacy/scripts/script-and-version-settings/methods/get/)的 `limits.cpu_ms`。没有有效值时，按 [Workers Free 的 10 毫秒](https://developers.cloudflare.com/workers/platform/limits/)提供参考，不据此判断套餐。

达到上限或参考值的 80% 时自检会提醒。达到或超过 100% 时，请到该 Worker 的 [Metrics](https://developers.cloudflare.com/workers/observability/metrics-and-analytics/) 核对超限错误和请求时间。单凭 P99 不能判定请求失败，也不能证明所有请求都成功。分析权限不足时核对 [Account Analytics 读取权限](https://developers.cloudflare.com/analytics/graphql-api/getting-started/authentication/api-token-auth/)。缺少样本、权限不足或查询异常会标为未测。该提示不改变其他自检的退出状态。`--local` 不查云端分析。

CPU 显示值在阈值附近保留必要精度。发行检查和 `kiana cloud deploy` 会在部署前检查自检依赖的 `scripts/worker-cpu.mjs`，缺少该文件的发行包无法通过检查。

## 真实账号验收

每项单独记录 UTC 起止时间、代码和部署版本、套餐、请求量、CPU P99、超限次数、D1 读写行数、R2 操作和存储量、Durable Objects 请求和时长。使用隔离的测试账号和无敏感内容的项目。不要保存凭据、登录码或完整会话。若时间窗口内还有其他流量，注明混合样本，不能直接归因给单个操作。

| 验收项 | 实际操作和通过条件 | 实测日期和结果 |
| --- | --- | --- |
| 登录 | 从空账号完成部署。网页用 GitHub 登录，终端运行 `kiana login --device-code`，两端显示同一账号 | 未测 |
| 两台执行者 | 登记两台设备，双向核对中继。撤销一台，确认原连接失效且另一台仍可用 | 未测 |
| 云端管家 | 一句话拆成两单，分别派给两台设备。在手机端批准一次写操作，核对执行记录和两单的验收结论 | 未测 |
| 备份与恢复 | 在设备 A 备份，在设备 B 恢复同一会话，核对历史并追加一轮 | 未测 |
| 模型用量 | 分别运行 OpenAI Completions、OpenAI Responses、Anthropic Messages 和 Google Generative AI。逐笔核对上游记录、`/usage` 和管理后台 | 未测 |
| 审批推送 | 分别在 Chrome、Firefox 和 iPhone 主屏应用允许通知，后台收到测试审批，点开后回到对应工单 | 未测 |
| 定时唤醒 | 跨过 15 分钟调度点，核对定时事件与 Durable Object 闹钟，确认过期工单按时转复核且没有重复派工 | 未测 |

每日用量按实测操作次数计算，另计空闲调度与存储。用代表性工作日和休息日的数据估算一个月，再按各服务的免费额度和超出部分单价计算。模型费用另计。保留计价日期和官方价目链接。没有线上数据时，套餐结论和月费保持未测。

`GET /api/health` 只检查 Worker 能否接收请求。`GET /api/ready` 并行读取 D1 账号表，列出两个 R2 桶的至多一个对象，并通过内部绑定检查预留 Durable Object 的存储。可在 Worker 配置 `KIANA_UPSTREAM_READINESS_URL`，指向固定的 HTTPS 无凭据健康地址。上游配置缺省时报告 `null`，它表示未验证。探针在单个 Worker 隔离实例内共用一分钟缓存，并发首次刷新可得到 429。每项检查三秒截止。公开端点可另在边缘按路由部署流量限制。

运行日志由固定的服务端事件生成。过滤 `ops_http` 统计接口组、HTTP 状态和响应头前的耗时，`ops_dependency` 统计 D1、上游和推送结果，`ops_relay_connected` 统计终端中继连接成功事件。日志字段包含固定标签、数字、布尔值和随机错误请求编号。运维平台的请求访问日志另有独立配置。关闭自动请求、正文和追踪采集，只保留应用事件。错误响应统一使用 `X-Kiana-Request-Id`，托管推理已生成的编号会保持不变。

连续三次就绪失败时，先看独立状态页和 `dependencies`。D1 故障会影响大部分操作，检查账号表、迁移及 D1 容量。R2 故障分别核对备份桶与公开目录桶绑定。中继故障检查 DO 版本、存储调用和连接成功事件。上游故障依次核对健康地址、流首字与流结束失败，必要时停止放量。推送 404/410 触发订阅清理，其他持续失败核对推送供应商与 VAPID。只有告警统计允许跨请求关联编号，避免在用户沟通或状态说明中公开编号。

## 独立状态页

`cloud/status/` 包含独立 Worker、静态站和 KV 配置模板。由独立项目、域名和 KV 命名空间部署，配置主站 HTTPS origin。每五分钟探测主站，展示网关、管家、中继和备份状态，以及 30 天内最多 120 条状态变化。如果主站无法访问，状态页继续提供最近历史，当前状态为未知。超过 20 分钟未采样同样切换到未知。季度演练要分别断开 D1、R2、上游和主站，验证独立访问及告警接收端。

## 预览环境

`cloud-preview.yml` 用 `pull_request` 事件（`opened`、`synchronize`、`reopened`、`closed`）触发。不能改回 `pull_request_target`：这是公开仓库，GitHub 默认策略直接拒绝该事件，任务开始前就失败，历史运行全部是 `startup_failure`。工作流先运行不需要任何密钥的 `guard` 任务，再决定是否运行带 `cloud-preview` environment 的 `deploy` 任务。`guard` 检查仓库变量 `KIANA_PREVIEW_PROJECT`（必须匹配 `kiana-preview-[a-z0-9-]+`）和 `KIANA_PREVIEW_ACCOUNT_ID`（32 位小写十六进制）；任一缺失或不合规时在运行摘要写“没配置，未发布预览”并以成功结束，`deploy` 显示为跳过而不是失败。`KIANA_PREVIEW_PROJECT` 必须是独立 Cloudflare Pages 预览账号下的项目，不能是生产项目；预览项目使用独立 DNS，保持无秘密、无数据和无服务绑定。GitHub `cloud-preview` environment 设审核规则，部署 Token 只允许该隔离账号的 Pages 操作，secret 名为 `KIANA_PREVIEW_TOKEN`。只有同仓库且非 Dependabot 的 PR 才允许部署；来自 fork 的 PR 拿不到任何密钥，也不部署预览，它们在无秘密的常规 CI 里运行真实本地 Worker 和合成服务。

`deploy` 只检出 PR 的 base 代码（`pull_request.base.sha`）并安装依赖，不执行 PR 里的任何 `.js`/`.mjs` 脚本。可信基线脚本从候选提交只提取 `cloud/web/` 下的白名单静态文件（`html`、`css`、`js`、`json`、`webmanifest`、`png`、`ico`、`svg`、`woff2`），加上只读假登录和固定模型响应，更新专属分支 `pr-N` 的预览部署；PR 关闭时清理该 PR 的预览部署。预览站只供验证界面，不录入真实账号、密钥或对话。

## 生产放量与回滚

每次发布应从受保护分支已审核构建取得候选 UUID，先配置 `KIANA_RELEASE_REVISION` 为本次完整 Git SHA，再通过 `wrangler versions upload` 上传版本。到生产切换前，演练从近期导出恢复到单独的新 D1，把对比结果绑定到候选 SHA。升级采用先扩展、兼容读写、最后收缩三个步骤。同一窗口的稳定版和候选版需要能共享 D1 schema、Durable Object 类和存储格式。禁止在同一轮放量中删除旧代码仍访问的列或表。迁移含破坏操作的版本应另设停机和恢复方案。

有权限的操作员在同一生产服务仅运行一个发布。设定 `KIANA_ROLLOUT_CONFIRM=apply-reviewed-rollout`、`KIANA_WRANGLER_CONFIG`、`KIANA_STABLE_VERSION`、`KIANA_CANDIDATE_VERSION`、`KIANA_RELEASE_REVISION`、`KIANA_PRODUCTION_ORIGIN`、`KIANA_ENCRYPTED_BACKUP_DIR`、`KIANA_RESTORE_REHEARSAL_SHA`，执行 `node cloud/scripts/rollout.mjs`。脚本在受保护的加密卷中导出 D1，再应用兼容迁移并按 5%、25%、100% 分批切换。每阶段等待 90 秒，检查实际候选已收到生产流量以及依赖仍健康。任何检查失败尝试切回稳定版本 100%。另监看真实错误率、p95、上游流错误和中继。扩大用户流量前应执行带在途对话、审批和自动重连的人工演练。

自动回滚失败时从已审阅的运行输出取稳定 UUID，在受控终端使用 `wrangler versions deploy <stable-uuid>@100 --yes --config <config>`，核对实际版本和探针，然后取消下一批发布。通常保留兼容的新列，避免在故障时对 D1 执行逆向删除。独立确认连接和审批仍可恢复。

## 数据恢复、密钥和容量

导出含账号与设备记录，保持在受控加密卷和最小权限的保留周期内。恢复到新环境运行 `wrangler d1 execute DB --remote --file <dump> --config <isolated-config>`，核对账号、设备、模型请求和每日用量的计数、外键及总量。勿从生产回滚流程覆盖在用数据库。D1 导出不含 R2 密文和 DO 存储本身；完整恢复需要另为 R2 对象和 DO 数据安排隔离实演。模拟恢复验证命令为 `python3 cloud/test/ops_restore_test.py`。

轮换 OAuth 或上游密钥时，先在隔离环境验证新凭据，再更新生产绑定和候选版，确认新旧流量兼容后撤销旧凭据。VAPID 轮换需要浏览器重新订阅，安排通知窗口后观察推送成功率。部署 Token、状态页资源和生产数据访问分别授权，及时撤销离岗权限。

使用 `node --test cloud/test/ops_load.mjs` 运行 1000 个合成用户登录与身份读取，输出本地 p50、p95、p99 和错误数。容量估算以测到的每次用户操作请求、D1 读写、R2 操作、DO 时长和模型 token 数乘以月活操作量，再套部署账号当期价格。独立状态页每月约 8640 次探测和 KV 写入（30 天，每五分钟一次），主业务月成本还取决于平均操作数及流持有时间。记录计费项及告警阈值，避免把本地计时外推为生产 SLO。

本地 Workerd 运行记录（1000 个不同假身份，并发 20）：79.7 秒内完成全部登录和身份读取，错误 0。单个用户流程 p50 1591 ms、p95 1810 ms、p99 1903 ms。每位用户访问 Kiana Worker 三次（登录入口、OAuth 回调、身份读取）。按 1000 名用户每月各登录一次并打开身份页估算，此流程产生 3000 次 Worker HTTP 请求。真实月度成本仍取决于模型、备份、推送和中继使用量。

本地控制逻辑和故障回退使用 `node --test cloud/test/ops_control.test.mjs`。Worker 集成依赖最新本地构建，执行 `cd cloud && node --test test/ops.test.mjs`。实际 Cloudflare 放量、跨版本连接及恢复演练需在部署侧验收。
