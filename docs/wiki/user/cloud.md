# 账号与设备

Kiana 的本机 Agent 和 Work 默认可以独立运行。使用多设备功能前，先取得你信任的 Kiana 账号服务地址。[自托管步骤](../../../cloud/README.md) 包含本地测试和部署方法。

## 从零部署

如果发行包没有默认账号地址，你可以使用可信管理员提供的地址，也可以自己部署。自托管会在 Cloudflare 上公开服务并使用 D1、R2 和 Durable Objects，可能产生费用。先确认账号已开通 R2，准备一个 GitHub OAuth App，并安装 Node.js 24.2 或更高版本；不需要安装 Rust 或 `worker-build`。

装有 kiana 时，一条命令即可部署：

```sh
npx wrangler login
kiana cloud deploy
```

它会从 GitHub Release 下载与本机 kiana 同版本的 `kiana-cloud-<版本>.tar.gz`，用同目录的 `SHA256SUMS` 校验后才解压，再运行 `node scripts/deploy.mjs`。可用 `--name <Worker>` 指定 Worker 名称，`--yes` 跳过确认，`--push` 开启推送，`--force` 强制重新发布。它会把服务地址保存到本机，不能与 `--ephemeral` 或 `--no-config` 一起使用。发行包内的 `VERSION` 与本机 kiana 版本不一致时会先打印警告；没有 `--yes` 时询问是否继续，默认不继续。部署成功后服务地址保存在本机 `cloud-origin` 文件，接着进入 `kiana login --device-code`，之后可用 `kiana devices list` 查看设备。`kiana cloud deploy` 只支持正式版本 tag（`vX.Y.Z`），预发布 tag 的发行包不会被下载。

也可以从 [Releases](https://github.com/shirosoralumie648/kiana/releases) 下载 `kiana-cloud-<版本>.tar.gz`，解压后在目录里运行 `node scripts/deploy.mjs` 和 `node scripts/doctor.mjs`。从仓库部署的方法见[部署说明](../../../cloud/README.md#从零部署)。

脚本会显示目标账号和回调地址。把这个地址完整复制到 GitHub OAuth App，确认后再输入客户端 ID 和密钥。推送可以暂时关闭。脚本会创建缺少的资源、应用迁移、部署服务并打印访问地址。脚本默认把当前发行版写入 `PUBLIC_LATEST_VERSION` 供客户端检查新版本；需要指定其他版本时可在部署前设置同名环境变量覆盖。再次执行时保留同一套账号和数据，版本未变时跳过重复发布。自检会报告缺少的迁移、OAuth 配置、R2 写入、推送状态和规划模型配置。最后用下节的设备登录验证 GitHub 的实际授权。

`kiana cloud deploy` 会清理临时目录。要再次自检，请另行下载并解压同版本的账号服务包，进入 `kiana-cloud-<版本>` 目录。从源码部署时进入 `cloud/` 目录。

运行 `node scripts/doctor.mjs` 检查默认的 `kiana-account`。如果部署时指定了 Worker 名称，自检时也要传同一个名称。例如，运行 `kiana cloud deploy --name my-worker` 部署后，用 `node scripts/doctor.mjs --name my-worker` 检查该服务。

自检显示最近 15 分钟的 Worker CPU 用量。P99 从微秒换算为毫秒，保留阈值附近的小数。例如，39,999.9 微秒显示为 39.9999 毫秒，仍低于 50 毫秒上限的 80%。若提示接近上限，请到 Cloudflare 后台核对超限错误。看不到数据时，先检查最近是否有请求及账号分析读取权限。自检不会开通付费服务。当前没有足够的线上样本来确定日常所需套餐和月费。估算时应计入 Worker 请求、D1、R2 和 Durable Objects 用量，另计模型费。参见[真实账号验收清单](../maintainer/cloud-operations.md#真实账号验收)。

`deploy:setup` 还会问要不要给管家配一个规划模型（可跳过）。选协议、填模型 ID 和地址，再隐藏输入密钥；脚本把模型写入 `MODEL_CATALOG`、把默认规划模型写入 `PM_DEFAULT_MODEL`，密钥只存在 Worker Secret（`MODEL_KEY_…`），不写进配置或日志。跳过时部署照常完成，管家按规则派工，之后可在网页管家设置或 `kiana work pm model` 里选。`npm run doctor` 会按实际生效的模型列表（`MODEL_CATALOG` 加上管理后台的托管模型，以及管理员的 `config.models` 白名单）检查规划模型配置；设置可选的 `DOCTOR_TOKEN` 后还会探测上游连通性。`MODEL_CATALOG` 缺失或解析失败按“地址/配置不对”报错，不算通过；读取管理员配置（`admin_revisions`）失败也会报错。本地 `npm run doctor -- --local http://127.0.0.1:8787` 从 `.dev.vars` 读取绑定和 Secret 名（可用 `--dev-vars <文件>` 指定），只探测本地回环地址；文件不存在或读不了会直接报错。

管理员可另行配置[签名模型目录](../../../cloud/README.md#发布模型目录)。它只提供模型参考资料，无需登录账号。自托管时，模型目录与设备备份使用不同的 R2 桶。

发行包可在编译时用 `KIANA_DEFAULT_CLOUD_ORIGIN` 指定默认地址。优先级从高到低：运行时设置的 `KIANA_API_BASE_URL`、`kiana cloud deploy` 保存的本地地址、`KIANA_DEFAULT_CLOUD_ORIGIN`。已有设备令牌仍绑定原账号服务。未配置时 `kiana login` 会显示设置指引，本地会话可照常使用。

## 登录与撤销

```sh
export KIANA_API_BASE_URL=https://kiana.example.org
kiana login --device-code --name "工作电脑"
kiana devices list
kiana connect --dry-run --json
kiana connect
```

已有默认服务地址时也可以直接运行 `kiana login`。终端会给出短码和网页链接。在浏览器用 GitHub 登录，核对设备名称、系统和短码再确认。SSH 会话可在手机打开链接。短码只有效 3 分钟，只能使用一次。请拒绝任何你没有发起的配对。

- `kiana devices list --json` 显示同一账号设备、在线状态、项目别名和能力上限。
- `kiana devices revoke <ID>` 吊销该设备，断开它的连接。再次接入须重新登录。
- `kiana devices logout` 吊销并移除本机凭据。设备离线时可用 `kiana devices logout --local` 只移除本机副本，之后从另一端吊销。
- `kiana auth device-code` 和 `kiana login --ephemeral --device-code` 只做进程内临时配对，退出不保留账号凭据。
- 配置模型厂商密钥仍使用 `kiana auth login --provider …`。

持久凭据保存在用户 Agent 目录的 `device-session.json`，Unix 权限为 0600。请勿分享该文件或复制到其他设备。它只发往登记时的服务地址。用户临时指定另一中继、设备或令牌变量时，需要另行提供该中继的凭据。浏览器登录 8 小时后失效，持久设备需在 90 天内重新登录。离线模式不登录、不建连接。

管理者配置了[托管模型](models-and-providers.md#使用账号中的托管模型)时，登录后可以在 `/model` 里选择 `kiana` 渠道。用 `kiana devices usage` 或浏览器访问账号服务的 `/usage` 查看每日额度。

## 连接权限

需要从笔记本指挥工作机时，按[多设备管家](account-pm.md)配置云端或自托管 PM。

工作电脑要接收 PM 工单时，请先登记别名，再用 [kiana daemon --executor](daemon.md#在另一台电脑上接单) 开放相应目录。执行者支持暂停接单、审批和断线补报。

`kiana connect` 默认没有允许读取的项目目录。在测试目录中加上 `--allow-root . --auto-approve-readonly` 才会自动批准该目录内符合条件的只读请求。仅开放必要范围，按 Ctrl+C 结束。普通连接不会执行项目命令。通过 WebSocket 的加密信封由两个端点处理，中继仅转发密文，校验方向并拒绝在同一加密任务中传送明文结果。登录、设备状态和路由元数据由账号服务读取。

账号服务不可用时仍可直接通过已配置的模型使用本机 Agent。设置新服务地址不会把旧账号下的令牌转过去。

云端新消息在等待时显示带“本次正在提交”状态的独立行；重试同一请求时提示正在核对上次提交，不根据正文或时间猜测历史记录是否属于本次。未确认时保留草稿，刷新后不自动重发。

## 云端请求失败时

云端请求、设备登录和账号操作失败时，终端会先说明属于哪一类失败（离线、未登录、登录已过期、没有权限、被限流、服务端出错、超时、网络不通、响应中断或过大、凭据文件损坏等），再给出下一步。凭据文件损坏或读写失败时会带出文件路径。中文和英文界面各有一套文字，原来的错误文字保留在说明里。

## 换设备继续对话

备份默认关闭。开启前先查看[范围和密钥保管说明](backup.md)。设备登录后可在控制台的 `/backups` 页面查看完整备份时间。
