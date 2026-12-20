# 遥测、离线与外部服务

本页讲什么：Kiana 会访问哪些外部服务、安装遥测与匿名用量开关分别控制什么、`/share` 的查看器链接如何生成，以及如何用离线模式关闭启动期网络操作。

> 版本说明：`kiana --version` 与安装遥测上报使用 workspace 包版本，在编译期取自 `CARGO_PKG_VERSION`。`kiana-ai` 的 detailed User-Agent 使用从 crate 包版本取得的 `KIANA_AI_VERSION`，随工作区一起更新。

## 先看本次会话的实际配置

在交互终端输入 `:runtime`，无界面使用 `kiana --app agent -p '/status --runtime --json'`。结果显示当前模型、API、模型目录来源、窗口和输出上限、[适配器生效选项](../05-agent-model-and-tools.md#确认实际模型和遥测)、遥测记录与导出信号、内容采集及 Work 派工策略。普通 `/status --json` 保持原有结构。这个查询不打印凭据或完整端点。导出开启只表明本地已配置发送，不能证明接收方已收到。

分别检查安装上报、匿名用量偏好与运行期 OpenTelemetry。设置 `KIANA_TELEMETRY=0`、`OTEL_SDK_DISABLED=1`、离线开关或用户设置可能作用于不同环节。请使用明确的开关值，并核对实际会话。模型请求和已授权工具有自己的联网行为。

## 快速开始

```bash
# 本次关闭安装上报、请求归因和 OTLP 导出，保留原有配置
KIANA_TELEMETRY=0 kiana

# 离线启动：跳过启动期网络操作
KIANA_OFFLINE=1 kiana
# 与上面等价
kiana --offline

# 使用自建 Kiana 服务（Kiana 不内置任何上游服务域名）
export KIANA_API_BASE_URL="https://kiana.example.com"
kiana
```

`KIANA_TELEMETRY` 控制安装遥测和归因请求头，显式关闭时也会停用 OTLP 导出。`KIANA_OFFLINE` 关闭启动期网络操作。`KIANA_API_BASE_URL` 指定自建 Kiana 服务与远端模型目录的地址。

## 匿名产品事件

默认关闭。首次在交互终端用 `kiana login --device-code` 保存设备时会询问一次。回车默认为否。临时配对和管道输入不会弹出问题。也可以预先设置，不需要云端账号。Kiana 只读取用户目录下 `settings.json` 的 `telemetry.product`，项目设置无法代为同意。

在 Agent 或 Work 中输入 `/settings` 查看状态，输入 `/settings telemetry.product true` 或 `/settings telemetry.product false` 更改。命令行也支持以下操作。

```bash
kiana config set telemetry.product true
kiana telemetry show
kiana config set telemetry.product false
kiana telemetry clear
```

关闭后保留待发队列，停止追加和发送。重新开启前可以用 `clear` 删除待发事件。`show` 与 `clear` 自身不联网。`--offline`、非空的 `KIANA_OFFLINE`、`KIANA_TELEMETRY=0`、`OTEL_SDK_DISABLED=1`、`--ephemeral` 和 `--no-config` 均会临时停用产品事件。`KIANA_TELEMETRY=1` 本身无法打开产品事件。旧安装统计和 OTLP 由各自开关控制。

| 事件 | 除 `event` 外的全部字段 | 记录时机 |
| --- | --- | --- |
| `install` | `os` | 本机同意后的首次记录，平台限 Linux、macOS、Windows 或其他 |
| `first_turn` | `durationMs` | 首次成功完成对话，耗时从发出当轮请求开始计算 |
| `command` | `command`、`count` | 对话或斜杠命令，分类限 chat、work、model、settings、help、auth、session、tool、other |
| `error` | `category` | auth、network、timeout、quota、model、tool、permission 或 other |
| `crash` | `stack` | panic 钩子提取最多 16 个函数名的 SHA-256 前 8 字节，用十六进制表示 |
| `session` | `durationMs`、`turns` | 会话结束，从首次请求开始计时 |
| `tool` | `count` | 本轮启动工具的总次数 |
| `provider` | `provider`、`protocol` | 固定枚举中的渠道与协议，自定义值映射到 `other` |

[事件定义](../../../crates/kiana-telemetry/src/product_events.rs)不接受自由文本或额外字段。事件不保存提示词、回答、文件内容、路径、命令原文、密钥、请求地址、堆栈地址、设备或账号标识。接收服务仍能像其他 HTTPS 服务一样看到网络来源。

队列为 `<agentDir>/product-queue.json`，最多保留最近 512 条。安装和首次成功的记录标记只留在本机。普通会话退出时每次尝试发送一批，最多 64 条。请求体只有 `version` 和 `events`，不带登录凭据，不跟随重定向。接收端为 [Worker](../../../cloud/src/service/telemetry.rs) 的 `POST /v1/telemetry/product`，按日聚合。优先用 `KIANA_API_BASE_URL` 指定自托管地址，否则依次读取构建时的 `KIANA_DEFAULT_CLOUD_ORIGIN` 和兼容变量 `KIANA_CLOUD_ORIGIN`。未配置地址时只保存在本地。只有收到 HTTP 204 回执才移除该批，丢失回执后重试可能重复计数。

## 安装遥测

安装遥测默认关闭。开启后，交互和非交互启动共用安装版本上报流程，用于统计版本分布。

| 项目 | 行为 |
| --- | --- |
| 触发时机 | 启动时当前版本尚未成功上报，成功后写入本地标记 |
| 请求 | `GET {KIANA_API_BASE_URL}/api/report-install?version=<VERSION>` |
| 请求头 | `User-Agent: kiana/<version> (<platform>; <runtime>; <arch>)` |
| 请求体 | 无 |
| 超时 | 5 秒，发送失败后可在后续启动时重试 |
| 发送的数据 | 版本号（query）与 User-Agent 中的版本/平台/运行时/架构；不含会话内容、提示词、文件路径或 `trackingId` |
| 跳过条件 | `--offline`、非空的 `KIANA_OFFLINE`、安装遥测关闭或未配置 `KIANA_API_BASE_URL` |

### 开关与优先级

| 设置 / 环境变量 | 默认 | 作用 |
| --- | --- | --- |
| `enableInstallTelemetry`（settings） | `false` | 同时控制安装上报与模型请求中的 Kiana 归因信息 |
| `KIANA_TELEMETRY`（环境变量） | 未设置 | 只要已定义就覆盖 settings；环境变量只在本次进程生效 |

`KIANA_TELEMETRY` 的真值表（大小写不敏感，不做 trim）：

| 值 | 结果 |
| --- | --- |
| 未设置 | 回退到 `enableInstallTelemetry` |
| `1` / `true` / `yes` / `on`（任意大小写） | 开启 |
| 其它任何已定义值（含空串、`0`、`false`、`no`、`off`） | 关闭 |

### 归因请求头

同一个开关还决定模型请求是否携带 Kiana 归因信息（`KIANA_ATTRIBUTION` 常量）：开启时，在 OpenRouter、NVIDIA 等支持归因的服务请求中附加相应请求头；关闭时不附加。该行为每次请求前重新读取开关，修改环境变量或设置后对下一次请求生效。

在终端用 `:runtime` 查看，或在网页打开“工作台设置 → 运行配置”。例如已经保存开启安装统计，本次设置 `KIANA_TELEMETRY=0`，仍会显示安装统计偏好为开，但本次模型请求归因为关，来源是环境变量。

| 诊断项 | 怎样解读 |
| --- | --- |
| 安装上报策略 | `offline` 表示离线跳过，`disabled` 表示关闭，`no_endpoint` 表示没有设置服务地址，`allowed` 表示策略允许。版本已上报、入口不启动上报流程等情况仍不会发送 |
| 模型请求归因 | 生效开关与来源。未设置环境变量时沿用设置或默认值 |
| 自动归因头 | Kiana 针对所选模型自动生成的归因字段名。只显示名称，不包含请求头值或密钥。自定义头和服务代理仍可能改变实际请求 |

`--offline` 会跳过安装上报。只要仍在向模型发请求，归因开关就独立生效。需要一并关闭时使用 `KIANA_TELEMETRY=0`。

### 关闭安装遥测

旧安装统计可通过 `KIANA_TELEMETRY=0` 停用，也可在用户的 `settings.json` 中关闭。

```json
{
  "enableInstallTelemetry": false
}
```

只想临时关闭时，用 `KIANA_TELEMETRY=0 kiana`；这不会改写设置文件。

## 匿名用量分析（enableAnalytics）

`enableAnalytics` 的默认值是 `false`。通过设置接口首次把它设为 `true` 时，如果 settings 中没有 `trackingId`，会生成一个 UUID 并写入 `trackingId`；手动在 `settings.json` 里写 `"enableAnalytics": true` 不会触发这一步。

当前实现与限制：

- 本仓库只有“保存开关 + 生成 `trackingId`”的实现；没有发现读取 `enableAnalytics` 并向服务端上传匿名用量数据的代码路径。因此当前版本不应期待该开关产生可见的上报行为。
- Kiana 的设置管理器仍提供 `enableAnalytics` 写入接口，启用时可生成 `trackingId`；通用 `kiana config set` 和直接编辑文件只写设置值，不触发该接口的生成副作用。当前交互会话没有 `/settings` 面板。即使设置为 `true`，当前版本也没有匿名用量上传路径。
- 当前交互会话没有 `/bug` 报告入口。`deviceId` 用于部分 provider 的 OAuth 设备流程，不是分析标识；本仓库当前也没有匿名用量上传路径。

## 外部服务端点

源码默认不指定公共账号站点。打包者可为设备登录和自愿开启的产品遥测指定[账号服务地址](cloud.md#从零部署)。安装遥测、托管更新和分享链接仍分别使用下表中的运行时设置。

| 环境变量 | 作用 | 默认 | 自身未配置或为空时 |
| --- | --- | --- | --- |
| `KIANA_API_BASE_URL` | Kiana 自建服务的根地址 | 无 | 设备登录和产品遥测可用编译时指定的账号地址，其他功能见下文 |
| `KIANA_INSTALLER_API_BASE` | 托管更新的 release API | `KIANA_API_BASE_URL` + `/api/installer/releases` | 回退到派生值；`KIANA_API_BASE_URL` 也没有时托管更新报“不可用” |
| `KIANA_SHARE_VIEWER_URL` | `/share` 查看器链接的 base URL | `KIANA_API_BASE_URL` + `/session/` | 回退到派生值；两者都没有时 gist 仍可创建，但不显示查看器链接 |

取值细节：

- `KIANA_API_BASE_URL` 会 trim 首尾空白、去掉末尾所有 `/`；账号服务会校验来源，只接受 HTTPS 源或本机回环 HTTP 源。
- `KIANA_INSTALLER_API_BASE` 会 trim；空串按未设置处理。
- `KIANA_SHARE_VIEWER_URL` 只判断非空、**不 trim**，首尾空白会原样进入链接。

### 派生端点

| 功能 | 端点 |
| --- | --- |
| 远端模型目录 | `{KIANA_API_BASE_URL}/api/models/providers/<provider-id>?types=chat%2Cimage%2Cclassifier` |
| 最新版本检查 | `{KIANA_API_BASE_URL}/api/latest-version` |
| 安装遥测 | `{KIANA_API_BASE_URL}/api/report-install` |
| MCP Client ID Metadata（CIMD） | `{KIANA_API_BASE_URL}/oauth/client.json` 或 `/oauth/<callback-id>/client.json` |
| 分享查看器 | `{KIANA_API_BASE_URL}/session/` |
| 托管安装器 | `{KIANA_API_BASE_URL}/api/installer/releases`（或 `KIANA_INSTALLER_API_BASE`） |

### 未配置 API base 时的行为

| 功能 | 行为 |
| --- | --- |
| 远端模型目录刷新 | 只使用内置目录与 `models-store.json` 缓存 |
| 最新版本检查 | 跳过，不显示新版本提示 |
| 安装遥测 | 跳过上报 |
| MCP OAuth CIMD | 明确报错，提示配置端点或改用 DCR（`oauth.clientRegistration: "dcr"`） |
| `/share` 查看器 | gist 仍可创建，但提示查看器 URL 未配置 |
| 托管更新 | 提示 `Managed updates are unavailable: set KIANA_INSTALLER_API_BASE or KIANA_API_BASE_URL.` |

## 分享会话与查看器

`/share` 是交互式斜杠命令（没有对应的 CLI flag），把当前会话导出成 JSONL/HTML 后上传。目标由 settings 的 `sessionShareDestination` 决定：

| 取值 | 行为 | 前提 / 失败提示 |
| --- | --- | --- |
| `auto`（默认） | 先尝试 Radius；没有可用 Radius 凭据时回退到 GitHub gist | — |
| `gist` | 直接使用 GitHub CLI 创建私有 gist | 需要安装并登录 `gh`，否则提示 `GitHub CLI is not logged in. Run 'gh auth login' first.` |
| `radius` | 只上传到 Radius，不回退 gist | 缺少 Radius 凭据时报错，不回退；报错文本可能仍提示旧的 `/login radius` 入口 |

gist 成功后，查看器链接按以下顺序生成：

1. `KIANA_SHARE_VIEWER_URL`（非空即使用）；
2. 否则 `KIANA_API_BASE_URL` + `/session/`；
3. 两者都没有时，只显示 gist 链接，并提示 `Share viewer URL is not configured (set KIANA_SHARE_VIEWER_URL or KIANA_API_BASE_URL).`

链接格式是 `{base}#{gist_id}`。`KIANA_SHARE_VIEWER_URL` 原样使用，因此末尾有空白会生成不可用的链接。

Radius 分支不使用查看器 URL：上传响应里的 `artifact.canonical_url` 会直接显示为分享链接。

限制：

- `/share` 只在交互模式可用；非交互模式没有等价命令。
- gist 分支会执行 `gh auth status`，需要 `gh` 在 `PATH` 中且已登录。
- Radius 上传使用内置默认网关地址；`KIANA_RADIUS_GATEWAY` 不改变 `/share` 的上传地址。

## 离线模式

### 启用方式

```bash
KIANA_OFFLINE=1 kiana
# 或
kiana --offline
```

`--offline` 与 `KIANA_OFFLINE=1` 等价。启动器识别的真值是 `1` / `true` / `yes`（大小写不敏感，不做 trim）；空串和其他值是 false。

CLI 在启动运行时前会设置两个变量。

- `KIANA_OFFLINE=1`
- `KIANA_SKIP_VERSION_CHECK=1`

bash 等直接子进程会继承它们。库调用的离线开关在调用期间生效，进程环境保持原样。MCP stdio 服务器默认只继承 `PATH`、`HOME`、`SHELL`、`LANG`、`LC_*`、`TMPDIR` 与代理变量。

### 离线时被跳过的操作

| 操作 | 离线行为 |
| --- | --- |
| 交互式启动与 RPC 后台的模型目录刷新 | 跳过；运行时只使用内置与已缓存模型 |
| 最新版本检查 | 跳过；不显示新版本提示 |
| 安装遥测上报 | 不发送 |
| OpenTelemetry 导出 | 停用 |
| IDE 自动连接 | 跳过（连接本身是 loopback HTTP） |
| 交互式包更新检查 | 返回空列表，不提示包更新 |
| 缺失扩展包的自动安装、临时 git 源刷新 | 跳过 |
| 托管工具（`fd`、`ripgrep`）下载 | 跳过，并提示 `Offline mode enabled, skipping download.` |

### 离线时仍然可用的功能

离线模式关闭的是**启动期与后台网络操作**，不是全部网络：

- 模型请求照常发出；`--offline` 不会把模型调用改成本地推理。
- MCP 服务器（stdio 或 HTTP）照常连接。
- `web_search` / `web_fetch` 等显式工具照常联网。
- 显式命令不受启动器拦截，例如 `kiana install <source>`、`kiana update --models`、`/share`。其中 `kiana update --models` 会显式打开网络刷新模型目录。

### 注意

- 建议用 `--offline` 或 `KIANA_OFFLINE=1` 统一关闭上述后台操作。恢复原设置时执行 `unset KIANA_OFFLINE`。
- 设为 `0` 时，启动器、模型运行时和 OTLP 导出策略都允许联网。安装上报和自更新仍按非空值跳过。允许联网并不自动触发请求，各项仍受自身设置控制。
- `KIANA_OFFLINE` 只影响当前进程及其子进程，不会写入 settings。

## OpenTelemetry 导出（高级）

`--help` 没有列出这些变量。Kiana 支持用标准 OpenTelemetry 环境变量把会话追踪/指标导出到 OTLP collector；不配置端点时遥测只在内存中，不产生网络请求。

| 环境变量 | 作用 | 默认 |
| --- | --- | --- |
| `OTEL_EXPORTER_OTLP_ENDPOINT` | collector 地址 | 无；未设置则不导出 |
| `OTEL_EXPORTER_OTLP_TRACES_ENDPOINT` | traces 专用地址，优先于通用 endpoint | 无 |
| `OTEL_EXPORTER_OTLP_PROTOCOL` | `http/protobuf`（默认）、`http/json`、`grpc` | `http/protobuf`；未知值回退到它 |
| `OTEL_EXPORTER_OTLP_HEADERS` | 逗号分隔的 `key=value` 请求头 | 空 |
| `OTEL_SERVICE_NAME` | 资源属性 `service.name` | `kiana` |
| `OTEL_INSTRUMENTATION_GENAI_CAPTURE_MESSAGE_CONTENT` | 设为 `true`（大小写不敏感，可带首尾空白）才捕获提示词/工具参数与结果 | 关闭 |

示例：

```bash
OTEL_EXPORTER_OTLP_ENDPOINT=http://127.0.0.1:4318 \
OTEL_EXPORTER_OTLP_PROTOCOL=http/protobuf \
kiana
```

限制与说明：

- 导出发生在会话收尾 `flush` 时，失败只记录在导出结果里，不影响 agent 主流程。
- 默认不记录提示词与工具内容；只有显式设置捕获变量才记录，开启前请确认数据敏感性。该开关在会话遥测构造时读取一次，修改后需要重启会话。
- OTLP 编码是子集，当前没有 gRPC 端到端测试；需要严格验证时优先使用 `http/protobuf`。
- `--offline` 或 `KIANA_OFFLINE=1` 会停用已配置的 OTLP 导出。
- SDK 状态行的 `OTLP allowed` 表示导出策略允许发送，`OTLP blocked` 表示被设置或环境禁用。它与 `doctor` 使用同一判断。是否已配置并加载导出器请查看 `:runtime`，发送是否成功还需核对接收端。

### 导出失败时如何判断

HTTP 导出遇到 `429`、`502`、`503` 或 `504` 时会检查 `Retry-After`，没有可用值时使用退避。一个批次最多尝试三次，包含首次发送。等待时间超过 60 秒时停止本轮重试。其他 HTTP 状态不会进入这条重试路径。先查接收端的响应和导出诊断，再决定是否需要调整地址或协议。遥测导出失败本身不能说明 Work 执行失败。

OTLP 默认对本地路径做脱敏处理。显式设置 `KIANA_OTLP_REDACT_LOCAL_PATHS=false` 会关闭这项保护。排查时优先保留默认值，内容捕获和路径脱敏是两项独立设置。

实现见[导出重试](../../../crates/kiana-telemetry/src/otel/exporter/retry.rs)和[属性处理](../../../crates/kiana-telemetry/src/otel/exporter/privacy.rs)。

## 限制与排查

| 现象 | 可能原因 | 处理 |
| --- | --- | --- |
| 安装遥测从未发出 | 当前版本已上报、离线、遥测关闭或未配置 `KIANA_API_BASE_URL` | 检查启动参数和服务端点，可临时设 `KIANA_TELEMETRY=1` 验证设置 |
| 想只关遥测但保留其他联网 | 需要区分两个开关 | 使用 `KIANA_TELEMETRY=0`，不要用 `KIANA_OFFLINE` |
| 离线启动后仍有网络请求 | 模型请求、MCP 和 web 工具属于独立的网络路径 | 按功能检查相关端点和命令 |
| 自建服务下模型目录不更新 | `KIANA_API_BASE_URL` 未配置、URL 不可达，或依赖 RPC 后台刷新时处于离线模式 | 检查端点；显式运行 `kiana update --models` 会主动联网刷新 |
| `/share` 没有查看器链接 | `KIANA_SHARE_VIEWER_URL` 与 `KIANA_API_BASE_URL` 都未配置 | 配置其一；命令仍会显示 gist 链接 |
| Radius 分享提示未登录 | 目标为 `radius` 或 `auto` 且没有 Radius 凭据 | 运行 `kiana auth login --provider radius` 或配置 `RADIUS_API_KEY`，也可把 `sessionShareDestination` 设为 `gist` |
| gist 分享提示未登录 | `gh` 未安装或未登录 | 安装 GitHub CLI 并运行 `gh auth login` |
| MCP OAuth 提示 CIMD 不可用 | 未配置 `KIANA_API_BASE_URL` | 配置 API base，或改用 DCR 注册方式 |
| 托管更新提示不可用 | 未配置 `KIANA_INSTALLER_API_BASE` 与 `KIANA_API_BASE_URL` | 设置其中任意一个 |
| `enableAnalytics` 打开后没有效果 | 当前实现没有匿名用量上传路径 | 这是已知限制；不要把它当作已生效的上报开关 |

版本与离线相关的启动问题见 [故障排查](troubleshooting.md)。

## 相关页面

- [故障排查](troubleshooting.md)
- [配置与设置](settings.md)
- [权限与审批](permissions.md)
- [MCP 服务器](mcp.md)
- [Daemon 事件服务](daemon.md)
- [CLI 参考](cli.md)
