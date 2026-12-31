# Kiana 账号与设备服务

本目录是独立的 Rust 工作区。客户端和 Worker 从同一个 [kiana-protocol](../crates/kiana-protocol) 读写 Mesh 帧。账号和设备凭据摘要在 D1，每个账号一个 Durable Object，浏览器通过同源会话访问。Worker 不持有设备工作目录。

## 从零部署

### 用发行包部署（只需 Node.js）

[![Deploy to Cloudflare](https://img.shields.io/badge/Deploy%20to%20Cloudflare-kiana--cloud-blue)](https://github.com/shirosoralumie648/kiana/releases)

从 [Releases](https://github.com/shirosoralumie648/kiana/releases) 下载与本机 kiana 同版本的 `kiana-cloud-<版本>.tar.gz`，解压后运行：

```sh
npx wrangler login
cd kiana-cloud-<版本>
node scripts/deploy.mjs
node scripts/doctor.mjs
```

只需要 Node.js 24.2 或更高版本、已开通 R2 的 Cloudflare 账号和一个 GitHub OAuth App；不需要安装 Rust、`worker-build` 或运行 `npm ci`。发行包根目录的 `VERSION` 是构建时的 kiana 版本。脚本会在选中的账号里创建资源，并公开一个 `workers.dev` 地址。先核对账号 ID、费用和数据归属。

装有 kiana 时也可以一条命令完成下载、校验、部署和登录：

```sh
kiana cloud deploy
```

它从同一 Release 下载 `kiana-cloud-<版本>.tar.gz`，用同目录的 `SHA256SUMS` 校验后才解压。`--name <Worker>`、`--yes`、`--push`、`--force` 会原样传给 `scripts/deploy.mjs`。发行包的 `VERSION` 与本机 kiana 版本不一致时会先警告，没有 `--yes` 时询问 `[y/N]`。部署成功后服务地址保存在本机（`KIANA_API_BASE_URL` 仍优先），随后进入 `kiana login --device-code`。`kiana cloud deploy` 只支持正式版本 tag（`vX.Y.Z`），预发布 tag 的发行包不会被下载。

### 从仓库部署

以下命令从仓库的 `cloud` 目录执行。准备仓库指定的 Rust 工具链、Node.js 24.2 或更高版本、已开通 R2 的 Cloudflare 账号和一个 GitHub OAuth App。首次开通 R2 可能需要在控制台确认计费。

```sh
rustup target add wasm32-unknown-unknown
cargo install worker-build --version 0.8.7 --locked
npm ci
npx wrangler login
npm run deploy:setup
npm run doctor
```

1. 多账号环境先设置 `CLOUDFLARE_ACCOUNT_ID`。也可在运行环境中注入 `CLOUDFLARE_API_TOKEN`，权限需覆盖 Worker 和子域名的读写、D1 的读写以及 R2 的存储桶和对象读写。未注册 `workers.dev` 子域时，脚本会请你选择子域前缀。脚本仅在你确认后开始修改远端。
2. 将脚本显示的完整回调地址填入 [GitHub OAuth App 设置](https://github.com/settings/developers)，格式为 `https://<Worker>.<子域>.workers.dev/api/auth/github/callback`。按提示输入客户端 ID 和密钥，输入时不回显。脚本在首次发布时将两者写入 Worker Secrets。需要推送时选择启用并提供 `mailto:` 或 HTTPS 联系方式。缺少密钥时才会生成 VAPID 私钥。
3. 脚本先预演构建，再按名称查询或创建 D1、R2，使用 Wrangler 的迁移记录补齐 `migrations/` 中的 SQL 文件。默认 Worker 与 D1 名为 `kiana-account`，存储桶名为 `kiana-backups`。其他部署可使用 `npm run deploy:setup -- --name my-kiana`，对应数据库为 `my-kiana`，存储桶为 `my-kiana-backups`。`--yes` 跳过确认，`--push` 启用推送，`--force` 强制重新发布；重复运行复用已创建的 D1 和 R2 资源。为避免误接现有数据，已有同名 Worker 必须匹配服务地址和两个数据绑定。
4. 脚本保留仓库里的 `wrangler.toml`，另写入忽略提交的 `.wrangler-setup-<Worker>.toml`。该配置引用预演生成的构建产物。`[vars]` 中的 `PUBLIC_LATEST_VERSION` 默认取仓库根 `Cargo.toml` 的 `[workspace.package]` 版本，默认部署和 `--name` 自定义部署相同，客户端据此检查新版本。需要指定其他版本时，在运行部署命令前设置环境变量 `PUBLIC_LATEST_VERSION` 覆盖；取值须不超过 64 字节、至少三段点分、以 ASCII 数字开头且只含 ASCII 字母数字和 `.-+`，否则脚本会在修改远端资源前退出。密钥通过仓库外受限临时 JSON 文件交给 [Wrangler 的发布命令](https://developers.cloudflare.com/workers/configuration/secrets/)，调用结束即删除。不要将令牌写进参数、仓库文件或终端记录。重复运行会保留已配置的密钥，配置（包括 `PUBLIC_LATEST_VERSION`）、静态文件和构建产物均无变化时跳过发布；版本变化时会重新发布。如需重新发布可传 `--force`。轮换密钥请使用 `npx wrangler secret put GITHUB_CLIENT_SECRET --name kiana-account`。
5. 部署末尾还会询问是否给管家配一个规划模型（可跳过）。选协议、填模型 ID 和地址，再隐藏输入密钥；脚本把模型写入 `MODEL_CATALOG`、把默认规划模型写入 `PM_DEFAULT_MODEL`，密钥只放进名为 `MODEL_KEY_…` 的 Worker Secret，不写进配置文件或日志。跳过时部署照常完成，管家按规则派工。无人值守时设置 `KIANA_MODEL_API`、`KIANA_MODEL_ENDPOINT`、`KIANA_MODEL_ID`、`KIANA_MODEL_KEY`（可选 `KIANA_MODEL_NAME`、`KIANA_MODEL_SECRET`、`KIANA_MODEL_CONTEXT_WINDOW`、`KIANA_MODEL_MAX_TOKENS`）再运行 `--yes`；没有提供就跳过。
6. 使用输出的 `export KIANA_API_BASE_URL=…` 设置地址，执行 `kiana login --device-code` 并在浏览器核准，再运行 `kiana devices list`。`kiana cloud deploy` 成功后会把服务地址保存到本机 `cloud-origin` 文件，之后不用再设环境变量；运行时设置的 `KIANA_API_BASE_URL` 仍优先。新子域名刚注册时可能需要等待 DNS 生效。

### 自检与故障定位

`npm run doctor` 使用当前 Cloudflare 身份读取部署信息。自定义名称请传 `-- --name my-kiana`。自检会检查健康响应、实际绑定的 D1 迁移版本、OAuth Secrets 名称和授权跳转中的回调地址，在 R2 的 `doctor/` 前缀下写入并删除唯一测试对象，并按 Worker 发送推送时的规则检查 VAPID 配置。关闭推送是有效状态。自检返回非零时可按每项提示分别排查。OAuth 检查不会跟随到 GitHub，确认客户端密钥有效及 GitHub 后台的回调设置仍需实际完成一次登录。

远程自检还会读取这个 Worker 最近 15 分钟的 CPU P99。达到配置上限的 80% 时显示提醒。没有可用上限时按 [Workers Free 的 10 毫秒](https://developers.cloudflare.com/workers/platform/limits/)标注参考值。缺少样本、[账号分析读取权限](https://developers.cloudflare.com/analytics/graphql-api/getting-started/authentication/api-token-auth/)或查询失败时显示未测，仍继续其他检查。本地模式不查询云端分析。自检提示不会变更套餐或调整上限。

免费版能否覆盖日常使用和每月的实际费用，还需要真实流量及 D1、R2、Durable Objects 的用量记录。请按[真实账号验收清单](https://github.com/shirosoralumie648/kiana/blob/master/docs/wiki/maintainer/cloud-operations.md#真实账号验收)记录，再对照 [Workers 价格](https://developers.cloudflare.com/workers/platform/pricing/)核算。

自检还检查规划模型：按实际生效的模型列表（`MODEL_CATALOG` 加上管理后台的托管模型，以及管理员的 `config.models` 白名单）检查；没有 `MODEL_CATALOG` 且管理员也没有托管模型、`MODEL_CATALOG` 空白或解析失败、地址或模型配置错误、密钥 Secret 缺失或上游拒绝、协议不能规划会分别报告。`MODEL_CATALOG` 缺失或解析失败按“地址/配置不对”报错，不算通过；读取管理员配置（`admin_revisions`）失败也会报错。设置可选的 `DOCTOR_TOKEN` 后，`npm run doctor` 会通过管理员探测接口 `POST /api/admin/models/probe` 做上游连通性探测；未设置时明确说明跳过，只做静态校验，不算失败。

本地运行 `npm run dev` 后可在另一终端执行 `npm run doctor -- --local http://127.0.0.1:8787`。本地数据目录改过时，追加相同的 `--persist-to <目录>`，不要指向生产凭据。本地检查从 `.dev.vars` 读取绑定和 Secret 名（可用 `--dev-vars <文件>` 指定路径），只探测本地回环地址；文件不存在或读不了会直接报错。

无人值守部署可从密钥管理器提供 `CLOUDFLARE_API_TOKEN`、`CLOUDFLARE_ACCOUNT_ID`、`GITHUB_CLIENT_ID`、`GITHUB_CLIENT_SECRET` 后，显式执行 `npm run deploy:setup -- --yes`。账号仍缺子域时另设 `KIANA_WORKERS_SUBDOMAIN`。可选的 `PM_VAPID_SUBJECT` 会开启推送。需要覆盖默认的版本检查版本号时另设 `PUBLIC_LATEST_VERSION`。脚本没有绑定到分支推送，只有执行部署命令才会发布。

### 给发行包设置默认账号地址

发布前可设置仓库 Actions 变量 `KIANA_DEFAULT_CLOUD_ORIGIN`。CLI 及发布版 IDE 的编译步骤读取该公开 HTTPS 源。自行编译时可在仓库根目录执行以下命令，先替换示例域名。

```sh
KIANA_DEFAULT_CLOUD_ORIGIN=https://kiana.example.org cargo build --locked --release -p kiana-coding-agent --bin kiana
```

运行时设置的 `KIANA_API_BASE_URL` 优先，旧编译变量 `KIANA_CLOUD_ORIGIN` 继续兼容。未配置时没有公共服务兜底。账号地址只接受 HTTPS 源或本机回环 HTTP 源，不能包含凭据、路径、查询或片段。设备凭据仍绑定到签发地址。

### 发布模型目录

首次部署或升级用 `npm run deploy:setup`，再运行 `npm run doctor`。新绑定 `CATALOG` 使用独立 R2 桶 `kiana-model-catalog`，自定义服务使用 `<name>-model-catalog`。`BACKUPS` 始终单独保存加密备份。`MODEL_CATALOG` 继续控制管理员允许调用的托管模型。更新公共资料不会增加托管额度或开放新模型。

1. 在受控的管理环境生成一对 Ed25519 密钥。私钥使用无口令 PEM，仅交给有审批保护的 GitHub Environment `model-catalog`，Secret 名为 `CATALOG_SIGNING_KEY`。不要将私钥放入仓库、客户端配置或 Worker。
2. 在同一环境中存放只可操作该目录桶的 `CATALOG_R2_ACCESS_KEY_ID` 与 `CATALOG_R2_SECRET_ACCESS_KEY`。设置变量 `CATALOG_R2_ACCOUNT`，自定义桶还需 `CATALOG_R2_BUCKET`。发布使用 [R2 S3 API](https://developers.cloudflare.com/r2/api/s3/api/) 和 AWS CLI。
3. 在仓库设置公开变量 `KIANA_DEFAULT_CLOUD_ORIGIN` 和 `KIANA_CATALOG_PUBLIC_KEY`。后者是原始的 32 字节公钥，编码为 64 位小写十六进制，不能填 PEM。工具会检查签名密钥是否匹配。`KIANA_CATALOG_PUBLIC_KEY` 格式不对（例如填了 PEM、大写或首尾带空白）时会在签名前失败，报错会指出变量名和当前值的字符数，不会打印变量内容。客户端只使用编译期公钥，切换地址不会降低验证要求。
4. 上面几项一个都没配时，`Publish reviewed model catalog` 照常检查数据，然后写明“还没配置，没有发布”，不算失败。只配了一部分会失败，并列出还缺哪几项。配齐后在默认分支手动触发一次，确认 `/api/models/catalog/manifest.json` 可读取，再编译带上述变量的客户端。发布成功后，步骤摘要会写明 manifest 地址（`<KIANA_DEFAULT_CLOUD_ORIGIN>/api/models/catalog/manifest.json`）和目录版本号；未设置 `KIANA_DEFAULT_CLOUD_ORIGIN` 时只写版本号并说明未配置地址。之后合入目录更新会自动发布，详见[每周更新与验签](../docs/wiki/reference/model-catalog-data.md)。换签名前要先安排旧版本的兼容和客户端升级，旧客户端会拒绝陌生公钥的签名。

从已有 PEM 导出公钥的命令如下。命令只输出公钥。

```sh
openssl pkey -in /secure/path/catalog.pem -pubout -outform DER | tail -c 32 | od -An -v -tx1 | tr -d ' \n'
```

## 本地开发

安装仓库指定的 Rust 工具链、Node.js 24.2 或更高版本，以及构建工具所需的系统开发包。Linux 可使用 libssl-dev 和 pkg-config。以下命令在本目录运行。

```sh
rustup target add wasm32-unknown-unknown
cargo install worker-build --version 0.8.7 --locked
npm ci
npm run db:local
npm run dev
```

在 GitHub 新建 OAuth App，把回调设置为 `http://127.0.0.1:8787/api/auth/github/callback`。把客户端 ID 和密钥写入本机的 `.dev.vars` 文件。这个文件不提交。

```dotenv
GITHUB_CLIENT_ID=本地应用的客户端ID
GITHUB_CLIENT_SECRET=本地应用的客户端密钥
```

在另一终端设置 `KIANA_API_BASE_URL=http://127.0.0.1:8787`，运行 `kiana login --device-code`。对照 [账号与设备](../docs/wiki/user/cloud.md) 确认登录。终端凭据与此源绑定。若要保留自托管数据，请备份 Wrangler 的本机存储目录。

## 账号 PM

同一账号的管家和中继共用一个 SQLite Durable Object。现有 `ACCOUNTS` 绑定即可支持 `GET /api/pm` 和 `POST /api/pm`。无需额外的目录挂载或执行权限。部署后按[多设备管家](../docs/wiki/user/account-pm.md)登记执行者，选择云端或自托管 PM。模型规划默认关闭，仅在设置 `PM_DEFAULT_MODEL` 时新账号默认生效。

本地验收时设置 `KIANA_TEST_BIN` 为本次构建的 kiana 绝对路径，构建 Worker 后运行 `node --test --test-concurrency=1 test/pm_wire.test.mjs test/pm_cli.test.mjs test/pm_planner.test.mjs`。测试使用本地模拟的 OAuth 和模型响应，实际启动终端、执行者、账号服务和自托管 PM。规划测试需要能运行项目沙箱，在 Linux 上安装 bubblewrap。

## 浏览器推送

管家设置中的“通过验收的工单”默认逐项提醒。选择“减少这类提醒”后，同一浏览器在首条交付起的两分钟内合并通过验收的工单，每个工单只计一次。选择“稍后看”会将普通交付推迟十分钟。审批、失败和待复核仍立即通知。退订或退出登录会清除本次订阅的待发内容。未打开通知不计为拒绝。

服务器只向推送服务发送空载荷。已授权的浏览器回读类别和数量，项目内容留在工作台。测试以回环推送服务缩短等待时间，运行 `node --test test/push.test.mjs` 可比较同一账号的两个浏览器，并检查审批、完成回执重复、退订和推送授权失效。


浏览器登录后打开 `/pm`。同一账号的浏览器只从 `/api/pm/watch` 接收刷新信号，读写数据仍需经过鉴权。应用 D1 迁移至 `0007_pm_push_digest.sql`。无需推送时可省去以下密钥设置，网页仍能同步进度和审批。

1. 在部署配置的 `[vars]` 下设 `PM_VAPID_SUBJECT`，取值为管理员的 `mailto:` 联系地址或 HTTPS 联系页面。
2. 仅在首次配置时运行下列命令。申请新的 P-256 应用密钥会使原浏览器订阅需要重新授权。不同环境分开管理。私钥应保存在受信任的密钥管理器，避免进入仓库和日志。
3. 在用户设备的管家设置中开启通知，确认浏览器能收到一次审批和一次完成通知。浏览器需要安全上下文和系统权限。

```sh
node scripts/vapid.mjs | npx wrangler secret put PM_VAPID_JWK
```

`pm_push` 最多保留每个账号八个有效浏览器会话的订阅。订阅地址属于敏感凭据。会话删除会级联移除订阅，推送网关返回 404 或 410 时也会移除。服务只向支持的 HTTPS 推送网关发送空请求，禁止跟随重定向。应用密钥使用 Web Crypto 签名。Service Worker 收到唤醒后凭浏览器会话取回最新通知类别，不缓存账号数据。失败不影响账本提交或设备回执。

测试使用 `LOCAL_PUSH_ORIGIN` 指向回环地址，已设置 `PUBLIC_ORIGIN` 的部署拒绝该模式。进入 `cloud` 后，在已构建 Worker 的环境运行 `node --test --test-concurrency=1 test/push.test.mjs test/pm_web.test.mjs`。设置 `KIANA_PLAYWRIGHT=playwright` 和 `KIANA_TEST_BIN` 才会启动浏览器、终端和执行者。测试在本地验证实际 VAPID 签名，再用 Chromium 的调试协议投递唤醒，避开外部网关。

实现依据包括 [Web Push 协议](https://www.rfc-editor.org/rfc/rfc8030.html)、[VAPID](https://www.rfc-editor.org/rfc/rfc8292.html)、[Workers Web Crypto](https://developers.cloudflare.com/workers/runtime-apis/web-crypto/) 和 [PushManager 订阅](https://developer.mozilla.org/en-US/docs/Web/API/PushManager/subscribe)。

## 托管模型

公开目录 `GET /api/models/providers/{provider}` 支持 `?types=chat,image,classifier`。除 `kiana` 外，构建时从 `crates/kiana-ai/data/.manifest.json` 校验并导入渠道参考资料，剔除请求头，用生成时间和 ETag 控制更新。旧客户端可以获取新版资料。渠道账号能用哪些型号仍由用户自己的上游决定。

默认不提供托管模型。管理员在 Worker 的 `MODEL_CATALOG` 字符串变量中配置 JSON 数组，用独立的 Secret 绑定保存真正的上游密钥。示例地址和数值仅用于说明配置格式。按上游实际模型 ID、价格和可用能力填写。管理员也可以在 `/admin` 管理后台新增、修改或删除托管模型：它们存进 `admin_revisions` 的 `config.hostedModels`，与 `MODEL_CATALOG` 合并后立即生效，不必重新部署；密钥值仍只能通过 `npx wrangler secret put MODEL_KEY_…` 或 `deploy:setup` 写入 Worker Secret。管理响应（含审计记录）不回显托管模型的 endpoint 和 secret 名，只显示 `keyConfigured`，编辑时需要重新输入完整 endpoint 和 secret 名。`config.hostedModels` 为空时配置里省略该字段，旧版 Worker 能读；添加托管模型后旧版 Worker 的 `Config` 因 `deny_unknown_fields` 读不了，回滚 Worker 前要先在管理后台清空托管模型。管理后台的“测试连接”调用 `POST /api/admin/models/probe`。

```json
[
  {
    "id": "example-chat",
    "name": "Example Chat",
    "api": "openai-completions",
    "endpoint": "https://provider.example/v1/chat/completions",
    "secret": "MODEL_KEY_CHAT",
    "contextWindow": 65536,
    "maxTokens": 4096,
    "cost": { "input": 1, "output": 3 },
    "thinkingLevelMap": { "off": null, "low": "low", "high": "high" }
  }
]
```

- `endpoint` 是运营方配置的完整 POST 地址。生产环境只接受 HTTPS。开发时，本机 Worker 也接受回环 HTTP 测试地址。一个公开 ID 只绑定一个协议，网关保留该协议的请求与响应格式。
- Chat Completions、Messages、Responses 分别设为 `openai-completions`、`anthropic-messages`、`openai-responses`。请求体里的模型 ID 原样传给后端。Responses 会强制 `store: false`，不接受后台任务、外部会话引用或需要访问共享供应商资源的工具。
- Gemini 设为 `google-generative-ai`，例如 `endpoint` 填 `https://generativelanguage.googleapis.com/v1beta/models/UPSTREAM_ID:generateContent`。公开 ID 和上游 ID 只能包含 ASCII 字母、数字、点、短横线和下划线，不能是单独的 `.` 或 `..`。网关根据请求选择同步方法或 `:streamGenerateContent?alt=sse`，用 `x-goog-api-key` 向上游认证。客户端无需知道上游 ID。调用路径和字段见[托管模型说明](../docs/wiki/user/models-and-providers.md#使用账号中的托管模型)。
- 升级已有服务时先应用包含 `0006_model_protocol.sql` 在内的全部迁移。历史记录标为 `legacy`，调整目录不会改变已发生请求的协议归属。
- 密钥变量名必须以 `MODEL_KEY_` 开头。用 `npx wrangler secret put MODEL_KEY_CHAT` 保存，开发时可写入忽略提交的 `.dev.vars`。客户端的凭据只用于账号鉴权。网关自行构造上游认证头，拒绝重定向。
- `cost` 为每百万 token 美元参考价，可补充 `cacheRead`、`cacheWrite`；Anthropic 的缓存写还可按保留时长设 `cacheWrite5m`、`cacheWrite1h`（没设就按 `cacheWrite`）。支持图片时设 `images` 为 true。公开的 `GET /api/models/providers/kiana` 包含 ID、显示名和这些元数据，支持 ETag。后端地址、密钥绑定名和密钥不在此目录内。
- `MODEL_REQUESTS_PER_DAY` 为每个账号允许的每日请求数，默认 100，可设 0 暂停服务。D1 采用条件写入，开始转发即计入请求次数，失败或断开仍计一次。每日按 UTC 重置。D1 记录账号、模型、接口、时间、状态和上游返回的 token 数，不存储请求或回答正文。正常使用期间清理超过 31 天的用量记录。
- 登录后访问 `/usage` 或调用 `GET /api/usage`。接口返回 `today` 总计和 `byProtocol` 分组，包括请求次数、成功次数、token 和上游未报告用量的次数。限额按请求数量计算。建议同时设置供应商侧预算。
- 计费按受理时的价格快照锁定，它的摘要即 `priceVersion`；之后改价不影响进行中请求和历史账单。仅成功的非流式 200 响应带 `X-Kiana-Cost-Micros`（含搜索费的合计）、`X-Kiana-Price-Version`，按已收到内容估算时带 `X-Kiana-Cost-Estimated: 1`；错误响应只有 `X-Kiana-Request-Id`；200 响应里合计不可算时不带 `X-Kiana-Cost-Micros`（仍带 `X-Kiana-Price-Version`）；流式响应只带 `X-Kiana-Request-Id`，结束后用请求编号到 `/api/requests/{id}` 明细查费用。`0027_request_cost_estimate.sql` 加入 `cost_estimated`、`cache_write_5m_tokens`、`cache_write_1h_tokens` 列，估算标记和缓存写入分桶随明细返回（`costEstimated`、`cacheWrite5mTokens`、`cacheWrite1hTokens`）。收费规则见[云端设备、用量与请求记录](../docs/wiki/user/cloud-usage-devices.md#收费规则)。

- `PM_DEFAULT_MODEL` 是部署默认的规划模型 id。账号从未设置规划模型时回退到它（仍须在可用模型中且能规划）；用户在管家设置里显式关闭规划后不回退。未设置时行为与过去一致。

网关处理流式用量时读取 [OpenAI Chat Completions](https://developers.openai.com/api/reference/resources/chat/subresources/completions/methods/create/) 的 usage 和 [Anthropic Messages](https://platform.claude.com/docs/en/build-with-claude/streaming) 的累计用量事件。[OpenAI Responses](https://developers.openai.com/api/reference/python/resources/responses/methods/create) 从完成事件的 `response.usage` 取值，[Gemini](https://aistudio.google.com/api-reference/generate-content) 从 `usageMetadata` 读取输入、候选输出和思考用量。使用 [Workers 的 waitUntil](https://developers.cloudflare.com/workers/runtime-apis/context/) 结算，不等待结算完成就可以显示回答。

## 加密备份

应用 `0004_backup.sql`，保留 `BACKUPS` R2 绑定。设备调用 `GET /api/backups` 获取有序分片进度，通过 `PUT` 和 `GET /api/backups/{stream}/{index}` 保存和读取密文。网页会话只能读取完整备份的时间列表。服务端按账号隔离对象，校验前序分片标记后原子登记新版本。重复写入会得到 409，设备重新读取进度再继续。每片明文最多 256 KiB，每个版本上限 128 MiB，每个账号上限 1 GiB。D1 保存账号、不可读标识、顺序、大小和时间等元数据。R2 对象名独立随机生成。数据库和存储桶应配对做灾备。

终端使用 [ring 的 HKDF](https://docs.rs/ring/0.17.14/ring/hkdf/) 从设备生成的随机恢复密钥按服务与账号派生独立用途的密钥。[AES-256-GCM](https://docs.rs/ring/0.17.14/ring/aead/) 逐片认证加密，关联数据包含版本、项目及会话标识、顺序、前序标记和完整性边界。项目和内容进度使用带密钥的标识。密钥导出和跨设备操作见[用户指南](../docs/wiki/user/backup.md)。[R2 绑定接口](https://developers.cloudflare.com/r2/api/workers/workers-api-reference/) 只接收密文对象。

## 无账号验收

```sh
cargo test --locked --lib
npm run build
npx playwright install chromium
KIANA_PLAYWRIGHT=playwright KIANA_TEST_BIN=/absolute/path/to/kiana npm test
```

构建命令使用 Wrangler 的 dry-run。测试为每个用例启动独立的本地 Worker、SQLite/D1、Durable Objects 和 R2。GitHub 授权服务由回环 HTTP 测试进程提供，经过状态校验、PKCE、授权码交换和身份读取全流程。只有本地回环请求才可使用 `LOCAL_GITHUB_ORIGIN`，该选项不会读取真实 OAuth 密钥。未指定 `KIANA_TEST_BIN` 或 `KIANA_PLAYWRIGHT` 会分别跳过终端联调或浏览器测试。CI 同时运行两类测试。若更新 SDK，保持 worker、worker-build、wasm-bindgen 的版本匹配。

## 手动部署到自己的账号

1. 使用 `npx wrangler login` 授权，运行 `npx wrangler d1 create kiana-account` 和 `npx wrangler r2 bucket create kiana-backups`。在自己的配置副本中替换 `database_id` 占位值、Worker 名和存储桶名。
2. 在配置副本的 `[vars]` 中设置 `PUBLIC_ORIGIN` 为该部署唯一的 HTTPS 源，例如 `https://kiana.example.org`，以及 `GITHUB_CLIENT_ID`。把 GitHub 回调改为同一源的 `/api/auth/github/callback`。通过 `npx wrangler secret put GITHUB_CLIENT_SECRET` 写入密钥。
3. 对目标配置运行 `npx wrangler d1 migrations apply DB --remote`，检查 `npm run build` 的绑定与体积，确认后用 `npx wrangler deploy` 发布。使用独立配置文件时，每条 Wrangler 命令都带相同的 `--config` 参数。首次发布须保留 Durable Object migration。
4. 运行客户端前设置 `KIANA_API_BASE_URL`，或为自己打包的 CLI 在编译期设置 `KIANA_DEFAULT_CLOUD_ORIGIN`。先用两个测试用户确认设备隔离和吊销，再接入实际项目。禁止代理记录 Authorization、Cookie、查询字符串和请求正文。

实现与运维参考 [Rust Workers](https://developers.cloudflare.com/workers/languages/rust/)、[Durable Object WebSocket](https://developers.cloudflare.com/durable-objects/best-practices/websockets/)、[D1 预编译语句](https://developers.cloudflare.com/d1/worker-api/prepared-statements/) 和 [GitHub OAuth](https://docs.github.com/en/apps/oauth-apps/building-oauth-apps/authorizing-oauth-apps)。
