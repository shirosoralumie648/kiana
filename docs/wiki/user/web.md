# Web 工具

`web-tools` 扩展默认激活 `web_fetch`，并在配置本机搜索服务或至少一个搜索引擎具备凭据时默认激活 `web_search`。用 `--tools` 提供普通名单时，需在名单中写出要使用的 Web 工具。

## web_fetch

用 `url` 指定单个 HTTP(S) 地址，或用 `urls` 指定最多 20 个地址。两者都传入时使用非空的 `urls`。还可传入 `prompt` 描述要从页面提取的信息。

内置工具对每个 URL 使用 30 秒超时和 `10485760` 字节（10 MiB）的响应体硬上限。文本按 `Content-Type` 的 `charset` 交给 `encoding_rs` 解码，缺少或无法识别声明时使用 UTF-8，解码器同时识别 BOM。HTML 转成 Markdown，支持完整的 HTML 命名实体表和数字实体。文本结果最多保留 `100000` 个 Unicode 字符，截断时带提示。这两个默认上限分别对应配置 schema 中的 `web.fetch.maxContentBytes` 和 `web.fetch.maxMarkdownChars`。当前内置工具用固定默认值，自定义集成可通过 `FetchOptions` 调整。

初始 HTTP 地址会升级为 HTTPS。同主机重定向最多跟随 20 跳，每次发送前检查地址和会话权限。跨主机响应通过目标校验后以 `REDIRECT DETECTED` 报告目标地址，要读取目标须另发一次 `web_fetch`。内置传输拒绝私网、回环、链路本地等非公开地址，并在建立连接时重新校验 DNS 结果。

成功的文本结果进入进程内 LRU 缓存，最多 256 条、50 MiB，TTL 从写入起算 15 分钟。缓存仅在内存中，命中时仍校验当前请求的地址和已跟随跳转的权限。SSRF 拒绝、请求失败、超时、跨主机重定向提示和二进制响应均跳过缓存。

### 代理

`web.fetch.proxy` 是 schema 中的字符串键。WP16 为该键定义了 `none`（直连）、`env`（环境变量代理）和 `<url>`（显式代理地址）三种模式。`env` 将目标解析交给代理，会放弃连接时的本地 resolver 校验。当前 CLI 固定使用 `none` 对应的直连行为，保留本地 resolver。代理配置与运行时警告仍待接线。

### 提取与附件

集成方可向 `WebToolRuntime` 注入 `ExtractionModel`。有 `prompt` 且文本超过默认的 200 字符阈值时，工具按提示提取，默认每次尝试限时 15 秒。工具后置检查与原文连续相同的 126 字符窗口，即使没有引号也会检查。匹配时要求模型改写一次，再将仍超过 125 字符的原文片段替换为省略提示。模型出错、超时或未安装抽取器时，返回最多 200 字符的页面预览和诊断。CLI 内置工具当前未注入抽取器，`web.fetch.extractModel` 已有 schema 键。

支持的二进制 MIME 类型会保存为临时文件，默认按下载创建专用目录。Unix 上目录和文件的创建权限分别为 `0700` 和 `0600`，结果包含 `also saved to <path>`。写入失败时结果会报告保存错误。

### 域级权限

启用权限引擎后，`web_fetch` 按 `domain:<hostname>` 评估 URL。可以在 `permissions.allow`、`permissions.deny`、`permissions.ask` 中使用字符串或结构化规则。

| 形式 | 匹配范围 |
| --- | --- |
| `WebFetch(domain:example.com)` | 仅 `example.com` |
| `WebFetch(domain:*.example.com)` | `a.example.com` 等子域，按标签边界匹配 |
| `{"tool":"web_fetch","domain":"example.com"}` | 与同域字符串规则等价，可用 `*.example.com` |

显式 deny 优先。已授予的会话或持久化批准先于 ask。普通规则在当前权限引擎中的顺序为 **deny → ask → allow**，与 WP16 任务书列出的 deny → allow → ask 顺序有差异。空域、含 scheme 或路径等非法规则产生 `invalid-domain` 诊断，并使启用权限引擎的抓取请求 fail closed。

预批准模块维护精确主机列表，包含 `developer.mozilla.org`、`doc.rust-lang.org`、`docs.python.org`、`docs.aws.amazon.com` 和 `jupyter.org` 等。采用该模块的集成可对需要询问的主机跳过审批，已拒绝的请求保持拒绝。标准 CLI 当前走通用会话权限入口，预批准模块及 `web.fetch.preapprovedHosts` 尚未接入该入口。完整列表见 [`web/rules.rs`](../../../crates/kiana-coding-agent/src/web/rules.rs)。

## web_search

不配置后端时，模型的默认工具列表中没有网页搜索。可以设置下文任一搜索引擎的凭据，或使用自己部署在本机的 [SearXNG](https://docs.searxng.org/dev/search_api.html)。在 SearXNG 的 `search.formats` 中开启 `json`，然后启动 Agent。

```bash
KIANA_SEARXNG_URL=http://127.0.0.1:8080 kiana --app agent
```

此项只接受回环地址。它会独占搜索请求，不会将问题转发给其他已配置的渠道。地址无效时也不会自动改用外部引擎。服务本身可能访问互联网，发起搜索前请核对查询内容。按工具名 `web_search` 配置[网络权限](permissions.md)，在询问时确认或拒绝。这里的域名过滤只控制返回给模型的搜索结果。SearXNG 使用 `/search` 接收表单请求，支持 `day`、`month` 和 `year`，不跟随重定向，离线模式不会请求本地搜索服务。

传入非空 `query`。`limit` 默认 10，当前默认搜索链最多返回 10 条。`allowed_domains` 和 `blocked_domains` 至多一个为非空数组。引擎返回后按 DNS 标签过滤，`example.com` 匹配该域及其子域，`badexample.com` 不匹配。

| `recency` | Brave `freshness` | Google CSE `dateRestrict` | Bing `freshness` |
| --- | --- | --- | --- |
| `day` | `pd` | `d1` | `Day` |
| `week` | `pw` | `w1` | `Week` |
| `month` | `pm` | `m1` | `Month` |
| `year` | `py` | `y1` | `Month` |

按 Brave → Google CSE → Bing 尝试已配置的引擎，返回首个成功响应。单轮调用上限 `max_uses` 默认是 8，可用 `web.search.maxUses` 调整。发起引擎搜索前计数，每次 `TurnStart` 重置，超额返回 `web_search_max_uses_exceeded`。

搜索凭据按字段优先取 `web.search` 中的非空设置，缺失或留空时读取对应环境变量。注册时至少有一个引擎的所需字段齐全，才默认激活 `web_search`。显式启用后仍需提供凭据才能发起搜索。

| 引擎 | `web.search` 键 | 环境变量 |
| --- | --- | --- |
| Brave | `braveApiKey` | `BRAVE_API_KEY` |
| Google CSE（两项必需） | `googleCseApiKey`、`googleCseCx` | `GOOGLE_CSE_API_KEY`、`GOOGLE_CSE_CX` |
| Bing | `bingApiKey` | `BING_API_KEY` |
