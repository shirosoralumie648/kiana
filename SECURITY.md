# 安全模型

## 保护范围

WP21 控制面把同一 OS 用户下的进程视为互信。防护范围包括跨 OS 用户访问、跨站浏览器请求
及 Origin 校验、误连、token 或 secret 泄漏，以及文件与归档路径穿越。同一 OS 用户下的
恶意软件在范围之外。它可能读取该用户可访问的状态、检查进程或以该用户身份发起请求。
[控制面协议](docs/protocol.md)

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

本地 `kiana-host --protocol http` 要求 `KIANA_HOST_TOKEN` 为非空值，也可用 `--token-env <VAR>` 指定另一个非空的环境变量。只有 WP21 stdio 在未配置令牌时生成 32 字节随机令牌。令牌仅供宿主连接认证，stdout 仅承载协议，stderr 与滚动文件诊断均脱敏，令牌不进入渲染器和日志。

`--serve` 控制面 daemon 仅监听回环地址。`POST /pair` 要求同源 `Origin == Host`，成功后返回 `client_id` 并设置端口绑定的 cookie。`POST /rpc` 要求同源 Origin、会话 cookie，以及以 `client_id` 为值的 `X-Kiana-Client` 头部。

## 安装与更新验证

安装脚本要求目标平台归档在 `SHA256SUMS` 中有条目，并在解包前验证 SHA256。
原生更新沿用同一强校验契约。缺失清单、缺少条目或摘要不一致时中止，旧版本仍可使用。
安装将新版本先暂存到版本化目录，校验完成后切换 `current`，失败时保留或恢复旧入口。

配置了签名密钥与证书的标签发布由 CI 对发布清单生成 Ed25519 签名，在 macOS 使用 Developer ID 签名并提交 Apple 公证，在 Windows 使用 Authenticode 签名。进入 Stable 前仍需完成一次真实的签名发布演练。本地源码构建产物未签名。SHA256 验证归档与所取清单一致，Ed25519 验签则验证清单来源。 [CI 发布流水线](.github/workflows/release.yml) · [发布流程](docs/release/release-process.md#7-自更新闭环)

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
