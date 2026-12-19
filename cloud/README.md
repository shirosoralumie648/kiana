# Kiana 账号与设备服务

本目录是独立的 Rust 工作区。客户端和 Worker 从同一个 [kiana-protocol](../crates/kiana-protocol) 读写 Mesh 帧。账号和设备凭据摘要在 D1，每个账号一个 Durable Object，浏览器通过同源会话访问。Worker 不持有设备工作目录。

## 本地开发

安装仓库指定的 Rust 工具链、Node.js 24 或更高版本，以及构建工具所需的系统开发包。Linux 可使用 libssl-dev 和 pkg-config。以下命令在本目录运行。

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

## 无账号验收

```sh
cargo test --locked --lib
npm run build
npx playwright install chromium
KIANA_PLAYWRIGHT=playwright KIANA_TEST_BIN=/absolute/path/to/kiana npm test
```

构建命令使用 Wrangler 的 dry-run。测试为每个用例启动独立的本地 Worker、SQLite/D1、Durable Objects 和 R2。GitHub 授权服务由回环 HTTP 测试进程提供，经过状态校验、PKCE、授权码交换和身份读取全流程。只有本地回环请求才可使用 `LOCAL_GITHUB_ORIGIN`，该选项不会读取真实 OAuth 密钥。未指定 `KIANA_TEST_BIN` 或 `KIANA_PLAYWRIGHT` 会分别跳过终端联调或浏览器测试。CI 同时运行两类测试。若更新 SDK，保持 worker、worker-build、wasm-bindgen 的版本匹配。

## 部署到自己的账号

1. 使用 `npx wrangler login` 授权，运行 `npx wrangler d1 create kiana-account` 和 `npx wrangler r2 bucket create kiana-backups`。在自己的配置副本中替换 `database_id` 占位值、Worker 名和存储桶名。
2. 在配置副本的 `[vars]` 中设置 `PUBLIC_ORIGIN` 为该部署唯一的 HTTPS 源，例如 `https://kiana.example.org`，以及 `GITHUB_CLIENT_ID`。把 GitHub 回调改为同一源的 `/api/auth/github/callback`。通过 `npx wrangler secret put GITHUB_CLIENT_SECRET` 写入密钥。
3. 对目标配置运行 `npx wrangler d1 migrations apply DB --remote`，检查 `npm run build` 的绑定与体积，确认后用 `npx wrangler deploy` 发布。使用独立配置文件时，每条 Wrangler 命令都带相同的 `--config` 参数。首次发布须保留 Durable Object migration。
4. 运行客户端前设置 `KIANA_API_BASE_URL`，或为自己打包的 CLI 在编译期设置 `KIANA_CLOUD_ORIGIN`。先用两个测试用户确认设备隔离和吊销，再接入实际项目。禁止代理记录 Authorization、Cookie、查询字符串和请求正文。

实现与运维参考 [Rust Workers](https://developers.cloudflare.com/workers/languages/rust/)、[Durable Object WebSocket](https://developers.cloudflare.com/durable-objects/best-practices/websockets/)、[D1 预编译语句](https://developers.cloudflare.com/d1/worker-api/prepared-statements/) 和 [GitHub OAuth](https://docs.github.com/en/apps/oauth-apps/building-oauth-apps/authorizing-oauth-apps)。
