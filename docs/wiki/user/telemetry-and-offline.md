# 遥测、离线与外部服务

本页讲什么：Kiana 会访问哪些外部服务、安装遥测与匿名用量开关分别控制什么，以及如何用离线模式关闭启动期网络操作。

> 版本说明：`kiana --version` 与安装遥测上报使用 workspace 包版本，在编译期取自 `CARGO_PKG_VERSION`。`kiana-ai` 的 detailed User-Agent 使用从 crate 包版本取得的 `KIANA_AI_VERSION`，随工作区一起更新。

## 先看本次会话的实际配置

在交互终端输入 `:runtime`，无界面使用 `kiana --app agent -p '/status --runtime --json'`。结果显示当前模型、API、模型目录来源、窗口和输出上限、[适配器生效选项](../05-agent-model-and-tools.md#确认实际模型和遥测)、遥测记录与导出信号、内容记录开关与字符上限及 Work 派工策略。普通 `/status --json` 保持原有结构。这个查询不打印凭据或完整端点。导出开启只表明本地已配置发送，不能证明接收方已收到。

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
| `crash` | `stack`、`buildId`（可缺省） | panic 钩子取最多 16 个程序内相对偏移（16 位十六进制，大端 u64，即运行时地址减主模块加载基址）。带 `buildId` 的正式版事件是相对偏移；未注入构建编号的 dev 构建没有 `buildId`，也记相对偏移但无法用符号包还原；更早的旧事件仍是函数名 SHA-256 前 8 字节 |
| `session` | `durationMs`、`turns` | 会话结束，从首次请求开始计时 |
| `tool` | `count` | 本轮启动工具的总次数 |
| `provider` | `provider`、`protocol` | 固定枚举中的渠道与协议，自定义值映射到 `other` |

[事件定义](../../../crates/kiana-telemetry/src/product_events.rs)不接受自由文本或额外字段。事件不保存提示词、回答、文件内容、路径、命令原文、密钥、请求地址、绝对堆栈地址、设备或账号标识。`crash` 的 `stack` 只是程序内相对偏移，`buildId` 是正式版构建编号，都不含路径或用户名。接收服务仍能像其他 HTTPS 服务一样看到网络来源。

队列为 `<agentDir>/product-queue.json`，最多保留最近 512 条。安装和首次成功的记录标记只留在本机。普通会话退出时每次尝试发送一批，最多 64 条。请求体包含 `version` 和 `events`。第 2 版另含 `release`，仅接受由三个规范整数构成的正式版本号，其他归为 `other`。请求不带登录凭据，不跟随重定向。接收端为 [Worker](../../../cloud/src/service/telemetry.rs) 的 `POST /v1/telemetry/product`，按 UTC 日聚合，保留最近 90 天。管理员仪表板将少于 5 个样本的细分合并或隐藏。部署可通过公开的 `/telemetry-privacy` 页面查看字段。优先用 `KIANA_API_BASE_URL` 指定自托管地址，否则使用 `kiana cloud deploy` 保存的 `cloud-origin`，再依次读取构建时的 `KIANA_DEFAULT_CLOUD_ORIGIN` 和兼容变量 `KIANA_CLOUD_ORIGIN`。未配置地址时只保存在本地。只有收到 HTTP 204 回执才移除该批，丢失回执后重试可能重复计数。

## 用符号包还原崩溃

正式版程序编译时用 `KIANA_BUILD_ID` 编入构建编号，`crash` 事件的 `buildId` 与它相同；`stack` 是最多 16 个程序内相对偏移（16 位十六进制，大端 u64，等于运行时地址减主模块加载基址）。没有 `buildId` 的旧事件仍是函数名 SHA-256 前 8 字节，无法还原；未注入构建编号的 dev 构建也没有 `buildId`，它记录的是相对偏移，同样无法用符号包还原。

每个正式版 Release 另附符号包：Linux 与 macOS 是 `kiana-<tag>-<platform>.symbols.tar.gz`，Windows 是 `.symbols.zip`。包内有 `BUILD-ID`、`platform` 和该平台的调试文件（Linux `.dwp`/`.debug`、macOS `kiana.dSYM`、Windows `.pdb`），不进安装包，安装器也不下载。调试信息只有行号表，不含源码，构建机路径已重映射。

在本机用 `scripts/symbolize_crash.py` 还原：

```bash
python3 scripts/symbolize_crash.py \
  --symbols kiana-v0.2.0-linux-x86_64.symbols.tar.gz \
  --crash crash.json [--index N] [--symbolizer /path/to/llvm-symbolizer]
```

`--crash` 接受单个 crash 事件 JSON，也接受 `kiana telemetry show` 的队列 JSON（裸数组或 `{"events": [...]}`），`-` 从标准输入读。多个 crash 事件用 `--index` 选择，默认第一个。工具会核对事件的 `buildId` 与符号包的 `BUILD-ID`，不一致时打印两边的值并退出。每帧输出一行 `#<序号> 0x<偏移> <函数名> at <文件>:<行号>`；有未还原的帧时退出码为 1，参数或编号不匹配为 2。需要本机装有 LLVM 的 `llvm-symbolizer`（或用 `--symbolizer` 指定路径）。只有带 `buildId` 的新事件能还原，旧格式事件会直接报错。

## 旧版安装上报

新账号服务的安装计数来自上面单独启用的产品事件。给旧服务发送安装版本是兼容功能，默认关闭。开启后，进入非交互会话的启动流程时先读能力清单。如果服务声明停用旧上报，Kiana 记录本地标记并跳过请求。

| 项目 | 行为 |
| --- | --- |
| 触发时机 | 当前版本尚无本地标记时尝试。成功上报后记录标记 |
| 请求 | `GET {KIANA_API_BASE_URL}/api/report-install?version=<VERSION>` |
| 请求头 | `User-Agent: kiana/<version> (<platform>; <runtime>; <arch>)` |
| 请求体 | 无 |
| 超时 | 能力清单 2 秒，安装上报 5 秒。每个版本跨启动最多尝试三次 |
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
- Kiana 的设置管理器仍提供 `enableAnalytics` 写入接口，启用时可生成 `trackingId`；通用 `kiana config set` 和直接编辑文件只写设置值，不触发该接口的生成副作用。终端的 `/settings` 产品遥测项使用 `telemetry.product`。
- 在 Agent 输入 `/bug [描述]` 会在本地生成脱敏的问题报告草稿，不会自动上传。`deviceId` 用于部分 provider 的 OAuth 设备流程。

## 外部服务端点

源码默认不指定公共账号站点。打包者可为设备登录和自愿开启的产品遥测指定[账号服务地址](cloud.md#从零部署)。安装遥测、托管更新和分享链接仍分别使用下表中的运行时设置。

| 环境变量 | 作用 | 默认 | 自身未配置或为空时 |
| --- | --- | --- | --- |
| `KIANA_API_BASE_URL` | Kiana 自建服务的根地址 | 无 | 设备登录、产品遥测和公共模型目录可用编译时指定的账号地址，其他功能见下文 |
| `KIANA_INSTALLER_API_BASE` | 托管更新的 release API | `KIANA_API_BASE_URL` + `/api/installer/releases` | 回退到派生值；`KIANA_API_BASE_URL` 也没有时托管更新报“不可用” |

取值细节：

- `KIANA_API_BASE_URL` 会 trim 首尾空白、去掉末尾所有 `/`；账号服务会校验来源，只接受 HTTPS 源或本机回环 HTTP 源。
- `KIANA_INSTALLER_API_BASE` 会 trim；空串按未设置处理。
- `KIANA_SHARE_VIEWER_URL` 只判断非空、**不 trim**，首尾空白会原样进入链接。

### 派生端点

| 功能 | 端点 |
| --- | --- |
| 签名公共模型目录 | 账号服务的 `/api/models/catalog/manifest.json` 和清单指定的数据对象。每个渠道的账号发现使用各自的模型接口。详见[目录来源](models-and-providers.md#模型目录的来源)。 |
| 最新版本检查 | `{KIANA_API_BASE_URL}/api/latest-version`。`npm run deploy:setup`（包括 `--name` 自定义部署）默认把当前版本写入 `PUBLIC_LATEST_VERSION`：发行包优先读取根目录 `VERSION`，仓库模式才回退仓库根 `Cargo.toml` 的 `[workspace.package]` 版本；部署前设置同名环境变量可显式覆盖。手动部署未设置该变量时返回 404。 |
| 安装遥测 | 新版仅通过明确启用的 `/v1/telemetry/product` 计数。旧 `/api/report-install` 回应 204，无计数。 |
| MCP Client ID Metadata（CIMD） | `/oauth/client.json` 或 `/oauth/<callback-id>/client.json`。运营者设置 `MCP_CIMD_LOOPBACK_PORT` 后提供固定回环端口的文档，客户端须用相同端口和默认回调地址。也可选择授权服务支持的 DCR。 |
| 分享查看器 | 此账号服务不托管分享。需要显式配置 `KIANA_SHARE_VIEWER_URL`。 |
| 托管安装器 | `/api/installer/releases` 是旧服务的制品入口。账号服务通过能力清单声明该项关闭。显式 `KIANA_INSTALLER_API_BASE` 仍可指定自己的制品服务。 |
| 服务能力 | `/api/capabilities` 公开返回 JSON 清单，包含明确关闭的功能。 |

使用 `kiana doctor --cloud-capabilities` 查询账号服务。命令使用 `KIANA_API_BASE_URL` 或打包时配置的账号地址。旧服务没有清单时继续使用原有版本检查和安装器交互。

### 未配置 API base 时的行为

| 功能 | 行为 |
| --- | --- |
| 公共模型目录刷新 | 如有打包时指定的账号地址和目录公钥，使用该地址并校验本地 `model-catalog-*.cache`。没有有效地址或公钥时使用内置快照。渠道账号目录单独管理。 |
| 最新版本检查 | 跳过，不显示新版本提示 |
| 安装遥测 | 跳过上报 |
| MCP OAuth CIMD | 明确报错，提示配置端点或改用 DCR（`oauth.clientRegistration: "dcr"`） |
| 托管更新 | 提示 `Managed updates are unavailable: set KIANA_INSTALLER_API_BASE or KIANA_API_BASE_URL.` |

## 会话导出

用 `/export` 或命令行 `--export` 将会话保存到本地文件。`/export share` 在写文件前先检查要分享的内容并遮罩疑似敏感内容，预览确认后才写入本地文件；它只写本地文件，不生成链接、不发网络请求，也没有云端分享页。导出和分享都不会触发上传。文件中的命令输出和路径可能包含私人信息，请在转发前检查。旧设置 `sessionShareDestination` 仍可读取，当前终端导出使用本地文件。[查看导出方式](sessions.md#导出会话)。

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
- 显式命令不受启动器拦截，例如 `kiana install <source>`、`kiana update --models`。其中 `kiana update --models` 会显式打开网络刷新模型目录。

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
| `OTEL_INSTRUMENTATION_GENAI_CAPTURE_MESSAGE_CONTENT` | 存在时覆盖 `telemetry.contentCapture`，设为 `true`（大小写不敏感，可带首尾空白）才捕获提示词、消息与工具内容 | 未设置时用 `telemetry.contentCapture`（默认关闭） |

示例：

```bash
OTEL_EXPORTER_OTLP_ENDPOINT=http://127.0.0.1:4318 \
OTEL_EXPORTER_OTLP_PROTOCOL=http/protobuf \
kiana
```

限制与说明：

- 导出启用且端点已配置时，会话默认每 30 秒尝试发送积累的追踪、指标和已接入的日志。首次导出等待一个完整周期，正常关闭时也会刷新待发数据。可用 `telemetry.exportIntervalMs` 设置周期，范围 1000–600000 毫秒。导出失败会记录诊断，Agent 主流程继续执行。
- 默认不记录提示词与工具内容。可以在 settings 中设置 `telemetry.contentCapture` 开启、`telemetry.contentCaptureMaxChars` 调整单条内容上限（默认 4096 字符）；环境变量 `OTEL_INSTRUMENTATION_GENAI_CAPTURE_MESSAGE_CONTENT` 存在时优先于 settings。开启前请确认数据敏感性。`:runtime` 和“工作台设置 → 运行配置”显示当前开关与上限。该开关在会话遥测构造时读取一次，修改后需要重启会话。
- OTLP 编码是子集，当前没有 gRPC 端到端测试；需要严格验证时优先使用 `http/protobuf`。
- `--offline` 或 `KIANA_OFFLINE=1` 会停用已配置的 OTLP 导出。
- SDK 状态行的 `OTLP allowed` 表示导出策略允许发送，`OTLP blocked` 表示被设置或环境禁用。它与 `doctor` 使用同一判断。是否已配置并加载导出器请查看 `:runtime`，发送是否成功还需核对接收端。

### 追踪 span 与耗时

一次会话运行会在根 `invoke_agent` span 下记录 turn（`kiana.session.turn`）、模型请求（`chat <model>`）和工具调用（`execute_tool <tool>`）span；hook 与启动阶段也会留下 `kiana.hook.run`、`kiana.session.startup <phase>` span：

- 模型请求发出时立即建立 `chat` span，收到最终回答（成功或失败）时写入响应模型、用量、耗时等属性并结束；工具开始执行时按 `tool_call_id` 建立 `execute_tool` span，执行结束后补状态和耗时收尾，并发执行的多个工具各自成 span 且时间区间可以重叠。
- 工具执行期间，工具启动的子进程（例如 bash）拿到的 `TRACEPARENT` 指向该次工具 span，而不是会话根 span。
- 压缩、hook 与启动阶段按真实起止时间记录 span，不把耗时整体记到收尾时刻。
- 会话被取消或中途退出时，尚未结束的模型与工具 span 会被收尾，状态记为 `interrupted` 并带 `kiana.span.interrupted=true` 属性。
- 没有配置 OTLP 端点时 span 只留在内存，不产生额外网络请求。

#### GenAI 语义约定字段

追踪字段对齐 OpenTelemetry GenAI 语义约定（`open-telemetry/semantic-conventions-genai`，当前对照 2026-12-23 版）。该约定仍在 Development 阶段，字段可能随版本变化；Kiana 的字段名与转换集中在[映射文件](../../../crates/kiana-agent-core/src/session_telemetry/gen_ai.rs)，版本号写在文件头。

| 字段 / 行为 | Kiana 写法 |
| --- | --- |
| `gen_ai.usage.input_tokens` | 含缓存的总输入：`input + cache_read + cache_write`。例如净输入 100、缓存命中 900 时写 1000 |
| `gen_ai.usage.cache_read.input_tokens` | 缓存命中（读）token |
| `gen_ai.usage.cache_write.input_tokens` | 缓存写入 token；旧名 `gen_ai.usage.cache_creation.input_tokens` 已停用 |
| `gen_ai.usage.output_tokens` | 输出 token（含推理） |
| `gen_ai.usage.reasoning.output_tokens` | 渠道报告推理 token 时写入 |
| `gen_ai.response.finish_reasons` | 字符串数组（如 `["stop"]`），不再是单个字符串 |
| span 类型 | 模型调用 `chat <model>` 导出为 `CLIENT`，其余 span 为 `INTERNAL` |
| `gen_ai.conversation.id` | 每个 span 都写，值为会话编号；同一会话的 turn、模型请求、工具调用共用 |
| 子代理 | 子代理用子会话编号作为 `gen_ai.conversation.id`，父会话编号写 `kiana.conversation.parent_id`；子代理 span 挂在父会话当时活跃的 turn 下，与父会话在同一 trace |
| Work 工单 | Work 派出的子代理 span 额外写 `kiana.work.id` 与 `kiana.work.run_id`，可按工单归集花费；普通会话不写这两个属性 |
| 首个 token 时间 | 直方图指标 `gen_ai.client.inference.time_to_first_chunk`，单位 `ms`；旧属性 `kiana.api.ttft_ms` 保留一个版本作过渡，计划移除 |

`kiana.*` 属性与指标名保留一个版本作过渡，依赖它们的看板请先改用 `gen_ai.*`。

### 错误类型、运行状态与重试

- 模型调用失败的 `error.type` 归到固定 10 类：`authentication`、`rate_limit`、`overloaded`、`timeout`、`network`、`context_length`、`invalid_request`、`content_refusal`、`cancelled`、`other`。渠道返回的原始报错先按内容脱敏规则清理（例如 `sk-…` 换成 `[REDACTED]`）、压缩空白并截断到 500 字符，只放进 span 状态说明，不写进 `error.type`。
- 工具调用的 `error.type`（同时写入 `kiana.tool.error_type`）复用 `run_collector` 的分类：`tool_error`、`tool_skipped`、`tool_blocked`（权限拦截）、`tool_timeout`（超时）、`tool_aborted`（用户取消）。
- 整次运行的根 `invoke_agent` span 按最后结果收尾，并写 `kiana.run.stop_reason`：`normal`（正常结束，状态成功）、`cancelled`（取消）、`turn_limit`（轮数上限）、`budget_limit`（预算上限）、`loop_guard`（循环保护）、`error`（报错）。除 `normal` 外状态记为失败，原因写入状态说明（报错原因同样脱敏）。
- 每次自动重试在当前 `chat` span 上记一个 `kiana.api.retry` 事件，带 `kiana.retry.attempt`（从 1 开始）、`kiana.retry.reason`（同上固定错误类型）、`kiana.retry.delay_ms`（实际等待毫秒数）、`kiana.retry.model_switched`；同时累计 `kiana.api.retries` 计数（标签 `reason`、`model_switched`）。当前重试路径在同一模型内重试，`model_switched` 为 `false`。
- hook 执行记录 `kiana.hook.run` span（`kiana.hook.event`、`kiana.hook.outcome`、`kiana.hook.name`）以及 `kiana.hook.runs`、`kiana.hook.run.duration` 指标；启动阶段记录 `kiana.session.startup <phase>` span（当前为 `config`、`hooks`、`session`）和 `kiana.startup.phase.duration` 指标；模型流事件按有界类别挂到当前 `chat` span 的 `sse.<类型>` 事件上，并累计 `kiana.api.sse.events` 计数（标签 `event.type`）。

### 内容捕获记录什么

内容捕获关闭时，span 只记录模型、工具名、用量、耗时、状态和错误类型等元数据，不写提示词、消息正文、工具参数或结果。开启后在原有属性之外记录：

| span | 属性 | 内容 |
| --- | --- | --- |
| `chat <model>` | `gen_ai.system.instructions` | 系统提示全文；未变化时只写 `gen_ai.system.instructions.sha256` 哈希 |
| `chat <model>` | `gen_ai.tool.definitions` | 当前工具定义全文；未变化时只写 `gen_ai.tool.definitions.sha256` 哈希 |
| `chat <model>` | `gen_ai.input.messages` | 本次请求的非 system 消息（用户消息、历史回答与工具结果） |
| `chat <model>` | `gen_ai.output.messages` | 本次模型回复（失败时也写最终 assistant 消息） |
| `execute_tool <tool>` | `gen_ai.tool.call.arguments` | 工具调用参数 |
| `execute_tool <tool>` | `gen_ai.tool.call.result` | 工具执行结果，失败结果同样记录 |

系统提示和工具定义在同一会话内第一次出现或内容发生变化时写全文，之后内容没变只写哈希，用来定位缓存前缀断点。每条正文先按密钥规则脱敏（例如 `sk-…`、Bearer 令牌、`authorization` 头等替换为 `[REDACTED]`），再按 `telemetry.contentCaptureMaxChars`（默认 4096 字符）截断；发生截断时该 span 带 `truncated=true` 属性。导出前仍会按同样的内容键规则过滤和脱敏。完整请求落本地文件不在这一开关范围内。

### 导出失败时如何判断

HTTP 导出遇到 `429`、`502`、`503` 或 `504` 时会检查 `Retry-After`，没有可用值时使用退避。一个批次最多尝试三次，包含首次发送。等待时间超过 60 秒时停止本轮重试。其他 HTTP 状态不会进入这条重试路径。先查接收端的响应和导出诊断，再决定是否需要调整地址或协议。遥测导出失败本身不能说明 Work 执行失败。

OTLP 默认对本地路径做脱敏处理。显式设置 `KIANA_OTLP_REDACT_LOCAL_PATHS=false` 会关闭这项保护。排查时优先保留默认值，内容捕获和路径脱敏是两项独立设置。

实现见[导出重试](../../../crates/kiana-telemetry/src/otel/exporter/retry.rs)和[属性处理](../../../crates/kiana-telemetry/src/otel/exporter/privacy.rs)。

### 接 Langfuse 和 Phoenix

Kiana 的 OTLP 导出可以直接发到 Langfuse 或 Arize Phoenix，不需要额外的转换网关。两家都接收 OTLP over HTTP；通用 endpoint 会自动在基址后补 `/v1/traces`、`/v1/metrics`、`/v1/logs`，如果后端只提供单个信号的完整路径，改用 `OTEL_EXPORTER_OTLP_TRACES_ENDPOINT` 或 `telemetry.traces.endpoint` 按原值填写。协议建议保持默认的 `http/protobuf`（也支持 `http/json`）。

**Langfuse（自托管版）**

- 地址：`https://<langfuse-host>/api/public/otel`（官方文档给出的 OTLP endpoint，Kiana 会补成 `.../api/public/otel/v1/traces`）。
- 协议：只支持 OTLP over HTTP，官方文档明确当前不支持 `gRPC`；请使用 `http/protobuf` 或 `http/json`，不要设成 `grpc`。
- 请求头：当前官方文档使用 `Authorization: Bearer sk-lf-...`、`langfuse-project-id=<project-id>`，并建议加 `x-langfuse-ingestion-version: 4`（不加时新数据入库可能延迟）。较早的示例和部分自建版本使用 `Authorization: Basic <base64(public_key:secret_key)>`。请按所用 Langfuse 版本的接入页说明二选一，不要同时带两种认证头。
- 会话归组：Langfuse 把 `gen_ai.conversation.id` 映射为 trace 的 `sessionId`（优先级 `langfuse.session.id` → `session.id` → `gen_ai.conversation.id`），并要求该属性出现在 trace 内所有 span 上。Kiana 在每个 span 都写 `gen_ai.conversation.id`，同一会话的 turn、模型请求和工具调用会归到同一个 Langfuse session；子代理另有自己的会话编号。

示例（Bearer 认证）：

```bash
export OTEL_EXPORTER_OTLP_ENDPOINT="https://langfuse.example.com/api/public/otel"
export OTEL_EXPORTER_OTLP_PROTOCOL="http/protobuf"
export OTEL_EXPORTER_OTLP_HEADERS="Authorization=Bearer sk-lf-...,langfuse-project-id=<project-id>,x-langfuse-ingestion-version=4"
kiana
```

用 Basic 认证时把 `OTEL_EXPORTER_OTLP_HEADERS` 换成 `Authorization=Basic <base64(public_key:secret_key)>`（例如 `printf '%s' 'pk-lf-...:sk-lf-...' | base64`）。请求头含凭据，建议写进用户设置文件的 `telemetry.traces.headers`（JSON 对象，键值对形式），不要留在 shell 历史里。

**Arize Phoenix**

- 地址：默认本地 `http://localhost:6006`，线上部署换成对应地址。Phoenix 官方 SDK 用 `PHOENIX_COLLECTOR_ENDPOINT` 指向该地址，Kiana 不读取这个变量，请改用 `OTEL_EXPORTER_OTLP_ENDPOINT` 或 `telemetry.traces.endpoint`。通用 endpoint 会自动补 `/v1/traces` 等路径，填基址即可。
- 协议：HTTP（默认 `http/protobuf`）。Phoenix 也提供 OTLP gRPC 端点，但官方文档说明 gRPC 端点不读取 `x-project-name` 头，无法按项目分组；用 HTTP 更稳妥。
- 请求头：`x-project-name=<项目名>` 指定 Phoenix 里的项目，通过 `OTEL_EXPORTER_OTLP_HEADERS="x-project-name=<name>"` 或 `telemetry.traces.headers` 设置。

示例：

```bash
export OTEL_EXPORTER_OTLP_ENDPOINT="http://localhost:6006"
export OTEL_EXPORTER_OTLP_PROTOCOL="http/protobuf"
export OTEL_EXPORTER_OTLP_HEADERS="x-project-name=kiana"
kiana
```

注意：

- 两家都是外部服务，发送前确认数据敏感性；`--offline` 或 `KIANA_OFFLINE=1` 会停用已配置的导出。
- 默认只导出模型、工具名、用量、耗时等元数据，不含提示词与工具内容；需要在后端看到消息正文时，按上文开启 `telemetry.contentCapture`。
- 会话归组依赖 `gen_ai.conversation.id`，后端是否把指标（例如 `gen_ai.client.inference.time_to_first_chunk`）一起展示取决于其 OTLP metrics 支持。导出默认每 30 秒一次，正常退出时也会刷新。

## 限制与排查

| 现象 | 可能原因 | 处理 |
| --- | --- | --- |
| 安装遥测从未发出 | 当前版本已上报、离线、遥测关闭或未配置 `KIANA_API_BASE_URL` | 检查启动参数和服务端点，可临时设 `KIANA_TELEMETRY=1` 验证设置 |
| 想只关遥测但保留其他联网 | 需要区分两个开关 | 使用 `KIANA_TELEMETRY=0`，不要用 `KIANA_OFFLINE` |
| 离线启动后仍有网络请求 | 模型请求、MCP 和 web 工具属于独立的网络路径 | 按功能检查相关端点和命令 |
| 自建服务下公共模型目录不更新 | 账号服务地址或对应目录配置缺失、服务不可达，或启动处于离线模式 | 检查账号地址和目录发布状态；显式运行 `kiana update --models` 会主动联网刷新 |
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
