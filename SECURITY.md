# 安全模型

## 保护范围

WP21 控制面把同一 OS 用户下的进程视为互信。防护范围包括跨 OS 用户访问、跨站浏览器请求
及 Origin 校验、误连、token 或 secret 泄漏，以及文件与归档路径穿越。同一 OS 用户下的
恶意软件在范围之外。它可能读取该用户可访问的状态、检查进程或以该用户身份发起请求。
[控制面协议](docs/wiki/reference/control-protocol-v3.md)

## 凭据与外部文本

- Secret 零泄漏是控制面不变量。secret 值只交给执行边界。卡片、快照、事件、审计、日志和错误
  使用 `SecretUse{purpose,scope}` 等元数据。`ksh:<handle>:<nonce>` 属于内部占位符，
  进入显示或日志前按 `ksh:` 凭据模式脱敏。
- 外部文本在呈现前去除 ANSI 转义、OSC（含 OSC 52 剪贴板写入）和 bidi 方向控制字符。
  通知按接收者权限裁剪，正文仅使用计数和键。深链须通过格式和权限验证，合法链接只做预选。
- Work 读取按连接能力与资源权限校验。不可见资源和未知资源统一返回 `E_NOT_FOUND`。
  文件访问按工作区边界校验，解包路径须限制在暂存目录内。
- v3 文本清洗/脱敏、daemon loopback/cookie/CSRF/Origin 校验与 `kiana-host` 令牌/脱敏日志均已接入控制面。

## Daemon 与 host

WP21 MVP 按 R11 仅绑定 loopback，拒绝通配地址和非回环地址，传入
`--serve-allow-remote` 也仍拒绝非回环绑定。浏览器通过有效期 60 秒、只能兑换一次的配对码
获得带端口命名的会话 cookie，属性为 `HttpOnly; SameSite=Strict`。浏览器请求须满足
`Origin == Host`，即 Origin 对应 daemon 的同源地址。凭据比较使用常量时间比较，
CORS 禁用通配 Origin。

本地 `kiana-host` 默认从 `--token-env`（默认 `KIANA_HOST_TOKEN`）读取令牌，未设置时每次启动新生成 32 字节随机 token。token 仅供宿主连接认证，
stdout 仅承载协议，stderr 与滚动文件诊断均脱敏，token 不进入渲染器和日志。

`--serve` 控制面 daemon 绑定阶段强制校验 loopback 地址（拒绝 `0.0.0.0` 等非回环监听），`POST /pair` 与 `POST /rpc`
要求同源 `Origin == Host`、端口绑定 `HttpOnly; SameSite=Strict` cookie 与 `X-Kiana-Client` 头部；只读 GET/SSE/WS 路由保持兼容。

## 安装与更新验证

**v0.1.0 提供 GitHub 构建证明和 SHA256 校验。** 下载后、执行前，请按[核对发布来源](docs/wiki/user/getting-started.md#核对发布来源)验证脚本或压缩包的仓库、工作流和标签。SHA256 可确认文件与清单一致，无法单独确认发布者身份。本版未做 Apple Developer ID 公证或 Windows Authenticode 签名。

- 安装脚本在解包前核对 `SHA256SUMS`。清单或目标条目缺失、摘要不一致时中止。新版本先写入暂存目录，验证后切换 `current`。
- 对提供 Ed25519 签名的发行版，设置 `KIANA_RELEASE_PUBLIC_KEY` 后，安装脚本还会核验 `manifest.json.sig` 和签名清单中的归档摘要。公钥应通过独立可信渠道取得。
- `kiana update --self` 要求受信任的更新密钥和有效签名。v0.1.0 没有提供这套签名，请通过[发布页或安装脚本](docs/wiki/user/getting-started.md#1-安装)更新。签名配置见[发布、版本与兼容性](docs/wiki/13-release-and-compatibility.md#构建证明签名和自更新)。

## 漏洞报告与协调披露

请通过 [GitHub 私有漏洞报告](https://github.com/shirosoralumie648/kiana/security/advisories/new)
向维护团队提交报告。若表单不可用，可请维护团队提供其他私下联系方式。公开询问时仅提出联系请求。
漏洞细节、附件和复现材料只应通过私有渠道提交。

请提供受影响的版本或提交 SHA、操作系统与运行方式、最小复现步骤、预期与实际行为，以及已知影响。
共享日志或诊断包前请检查脱敏结果，移除 API Key、Token、会话 Cookie 和其他敏感数据。

| 阶段 | 响应时限（自收到私有报告起） |
| --- | --- |
| 确认收到 | 2 个工作日内 |
| 初步分级与后续安排 | 5 个工作日内 |
| 处理期间的进度更新 | 此后至少每 7 个自然日更新一次，直至结案 |

维护团队会根据影响范围和严重程度，与报告者协调修复计划和公开披露时间。
公开公告会说明受影响版本、可用的缓解措施和修复版本（如已发布）。请在协调的披露时间前保持报告内容私密。
