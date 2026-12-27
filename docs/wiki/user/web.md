# Web 工具

`web-tools` 扩展默认激活 `web_fetch`，并在配置本机搜索服务或至少一个搜索引擎具备凭据时默认激活 `web_search`。用 `--tools` 提供普通名单时，需在名单中写出要使用的 Web 工具。

## web_fetch

用 `url` 指定单个 HTTP(S) 地址，或用 `urls` 指定最多 20 个地址。非空 `urls` 优先；`urls` 省略、`null` 或 `[]` 时回退到非空 `url`。还可传入 `prompt` 描述要从页面提取的信息。参数校验在任何网络请求前完成：`url` 非 `null` 必须是字符串，`urls` 非 `null` 必须是字符串数组且最多 20 个元素，`prompt` 非 `null` 必须是字符串；`url` 与 `urls` 必须至少给出一个非空目标。`prompt` 为 `null`、空串或纯空白时等价于不传。工具取消（`CancellationToken`）在抓取、抽取和写盘阶段一路传递，取消时整次调用报 `Operation aborted` 失败，并清掉本次调用已经写出的正文文件。

内置工具对每个 URL 使用 30 秒超时和 `10485760` 字节（10 MiB）的响应体硬上限。`web_fetch` 工具内部把 `FetchOptions.max_chars` 设为 `usize::MAX`，先拿到完整文本，再由工具自己决定内联展示或落盘，因此不会在工具外层先截成 `100000` 字符；直接调用 `fetch_urls` / `FetchOptions::new` 的库调用方默认 `max_chars` 仍是 `100000`（对应 `web.fetch.maxMarkdownChars`），自定义集成可通过 `FetchOptions` 调整。文本按 `Content-Type` 的 `charset` 交给 `encoding_rs` 解码，缺少或无法识别声明时使用 UTF-8，解码器同时识别 BOM。HTML 转成 Markdown，支持完整的 HTML 命名实体表和数字实体。`web.fetch.maxContentBytes` 和 `web.fetch.maxMarkdownChars` 已纳入配置 schema，但当前内建工具采用代码中的固定传输上限，未读取这两个覆盖值。

初始 HTTP 地址会升级为 HTTPS。同主机重定向最多跟随 20 跳，每次发送前检查地址和会话权限。跨主机响应通过目标校验后以 `REDIRECT DETECTED` 报告目标地址，要读取目标须另发一次 `web_fetch`。内置传输拒绝私网、回环、链路本地等非公开地址，并在建立连接时重新校验 DNS 结果。

成功的文本结果进入进程内 LRU 缓存，最多 256 条、50 MiB，TTL 从写入起算 15 分钟，缓存键包含请求 URL、transport 实例和 `max_chars`。缓存仅在内存中，命中时仍校验当前请求的地址和已跟随跳转的权限。SSRF 拒绝、请求失败、超时、跨主机重定向提示和二进制响应均跳过缓存。

### 正文展示、落盘与读取

`web_fetch` 的内联预算按整次调用合计，最终输出的正文与尾部提示总量不超过 6000 估算 token 和 24000 字符。预算按结果槽位数 `max(1, 页面数 + 失败项数)` 均分：每个槽位先从份额中预留尾部提示额度（1–2 槽最多预留 250 token / 800 字符；`≥3` 槽按总槽位数 `页面数 + 失败项数` 统一使用紧凑尾部提示并单独扣固定提示份额）得到“放得下”阈值（不设 120 token 下限，URL 头部和长 URL 也另占份额）；放不下的正文在扣除页头与尾部份额后的内容上限内展示，非抽取长页默认按开头切片 40% / 摘录 60% 分配（无 `prompt` 时全给开头）。所有页面处理完后还会统一逐槽收敛 URL、失败原因、正文和尾部提示，保证加总不越界：文本页尾部按整行保留状态头、完整保存路径和 `read(...)`/`grep(...)` 命令，先裁掉可选说明与摘录提示；仍超总预算时按整行收缩内联摘录前缀（保留连续开头），最后才退回到仍含完整续读命令的精简尾部；工具的工作目录优先取会话 `cwd`（取不到时用工具上下文 `cwd`）。文本正文先做密钥脱敏（`redact_secrets`），落盘全文、内联展示、抽取模型输入和 `totalContentChars` 都基于脱敏后文本；归一化时统一 `\r\n`、`\r` 为 `\n`，去掉末尾空行，并把超过 1000 字符的单行软折行，方便按行精确续读。外层宿主输出预算（`OutputArchive`、`output::apply_budget` 与 PM 输出预算包装）跳过 `web_fetch`，不会再把已经控制在内联预算内的结果替换成 `artifact://` 或 `<persisted-output>` 预览。

- **放得下的页面**：归一化正文字符数与 token 估算都不超过本槽“放得下”阈值时，无论是否传 `prompt`，正文都与不带 `prompt` 完全一致地完整返回（`bodyStatus = "full"`），`extractionApplied = false`，不写正文文件，`savedTextPath` 字段缺省（因此中文长文若 token 估算超阈值也会落盘，带/不带 `prompt` 一致）。
- **放不下的长页且未注入抽取器（或抽取未成功）**：完整归一化正文写入 `<cwd>/.kiana/web-fetch/s-<会话标签>/web-fetch-<host>-<uuid>.<md|txt>`（扩展名按内容类型为 `.md` 或 `.txt`；无会话 ID 时会话标签为 `proc-<pid>`），`details.pages[i]` 给出 `totalContentChars`（归一化后总字符数）、`totalLines`（总行数）、`savedTextPath`、`savedInWorkspace`、`extractionApplied`、`bodyStatus`。内联部分先给出与 `prompt` 相关的原文行号摘录（关键词匹配，窗口围绕命中行扩展、标题可向下带动后续内容，每行最近的上级标题上下文在处理前一次预计算、长页按行查询而非逐窗口回扫，候选按最高行分优先并分轮公平扩展，窗口分数取最强命中行得分以保留高相关答案、避免长索引块挤占预算，且每块保证含命中行，`bodyStatus = "excerpts"`），随后是连续开头切片（拼接预算后若仍超槽位上限会再次收紧正文部分）；`prompt` 无关键词命中时回退为连续开头切片（`bodyStatus = "truncated"`）并说明没有命中摘录；若关键词有命中但摘录塞不进内联预算，则明确提示关键词命中但超预算（`[Prompt keywords matched, but matching excerpts ...]`）并建议 `grep` 或更窄的 `prompt`，不谎报“无关键词命中”。尾部提示给出原文总字符数与行数、`Full text saved to:` 路径、每个摘录行区间对应的 `Excerpt lines S-E: read(path=..., offset=S, limit=L)`（非紧凑最多 6 条，紧凑最多 1 条）、连续开头之后的 `read(path=..., offset=..., limit=...)` 续读参数（`limit` 最多 200 行，且按累计约 24,000 字节以内收缩，避免触发 `read` 的 token 上限；若内联首行被截断在半个长行内则提示从 `offset=1` 重读，避免漏掉该行后半截），以及 `grep(path=..., pattern=..., literal=true)` 搜索提示（`grep` 会截断超长行，完整上下文用 `read`），并在非紧凑尾部提示（`≤2` 页批次）如实说明缓存是 best-effort 15 分钟内存复用（50 MiB LRU，条目可能被提前驱逐）、每个会话目录超过 64 个文件 / 256 MiB 时清理本目录最旧文件（其他会话目录的文件不删）（`≥3` 槽的紧凑尾部提示，包括混有失败项的批次，只保留落盘大小/行数与续读 `read`/`grep` 指引，省略这段说明以守住每槽尾部预算）。工作区或回退目录路径很长时，尾部优先整行省略可选说明或摘录行提示，不会把保存路径或 `read(...)`/`grep(...)` 命令行截成半截；只有极端超长路径在整批预算内仍放不下时才会连续读行也整行省略。`read` 输出每行以 1 起始行号和 tab 开头。
- **落盘目录与清理**：优先写工作区内 `.kiana/web-fetch/s-<会话标签>/`。Unix 上新建目录（含 `web-fetch` 与会话子目录；`.kiana` 不存在时新建的 `.kiana` 也是）权限为 `0700`，已存在的 `.kiana` 保留原有权限，文件权限 `0600`。逐级检查 `.kiana` 和 `web-fetch` 为真实目录、拒绝符号链接（包括 `.kiana` 本身、`.kiana/web-fetch` 和 `.gitignore`），不会向符号链接指向的外部目录写任何文件。目录内确保 `.gitignore` 内容恰为 `"*\n"`：不存在则创建；已存在且为非符号链接普通文件则改写为 `"*\n"`（覆盖旧内容，不动仓库根 `.gitignore`、`.kiana` 下其他文件或 `.git/info/exclude`），因此落盘前后 `git status --porcelain` 不变；`.gitignore` 是符号链接、不可写或写入失败时也视为工作区目录不可用并回退。`.kiana`/`web-fetch` 是符号链接、权限不足、不可写或写盘失败时会继续尝试回退到 `<系统临时目录>/kiana-web-fetch/s-<会话标签>/`（新建目录同样 `0700`、写 `.gitignore`），此时 `savedInWorkspace = false`，尾部提示明确说明文件在工作区外：`ReadOnly` 模式或工作区边界限制下 `read`/`grep` 会被拒绝，`Workspace`/`Default` 模式下非交互运行遇到权限询问也可能失败，并建议用页面原词、更窄的 `prompt` 重新调用以拿内联摘录。清理只在本会话子目录内按修改时间保留最近 64 个 `web-fetch-*.{md,txt}` 文件 / 共 256 MiB。落盘用同目录 `.tmp-*.part` 临时文件加原子 rename，rename 前后都检查取消；一次多 URL 调用若在返回成功前被取消（外层 `cancellable` 丢弃处理 future 触发守卫 `Drop`，或工具内检查到取消）或失败，本次调用已写出的所有正文文件会被自动删除；只有成功返回结果时才保留落盘文件。
- **落盘失败回退**：若工作区和回退目录都无法写入（包括原本抽取成功但写盘失败的页面，此时会复位 `extractionApplied = false` 并改走非抽取展示），不伪造文件路径或 `read(path=...)`/`grep(path=...)`，尾部明确写 `Full text was NOT saved to a file: <原因>`，正文退化为非抽取内联展示（不短于不带 `prompt` 的基线），并给出 `contentPersistenceError` 和换更具体 `prompt` 的建议。在 `--remote` SSH 工作区会话（以及集成方标记 `remote_workspace = true` 的远程工具会话）里，`read`/`grep` 在远端执行，客户端本地落盘文件无法被读取：不写本地文件、不返回 `savedTextPath` 或 `read(path=...)`/`grep(path=...)` 提示，长页保留内联摘录与连续开头，结果报告 `contentPersistenceError` 并在尾部写 `Full text was NOT saved to a file: ...`；本地会话行为不变。
- **JS 壳与空正文**：仅当 `content_type` 为 `text/html`、整页归一化后不超过 400 字符，且折叠空白后精确等于“请开启 JavaScript”类常见壳短语之一，或去空白/标点后匹配常见壳模板（如 Vue CLI 的 `We're sorry but ... doesn't work properly without JavaScript enabled. Please enable it to continue.` 结构）时判为 `scriptShell`；正文为空判为 `empty`。讨论 JavaScript 的文章（如 `javascript 不可用时的降级方案`、JS 教程）、单独出现 `JavaScript is disabled` / `javascript 不可用` 句子的页面和非 HTML 纯文本均不会误判。两类页面正文都明说“没拿到正文”，尾部提示这不是一次成功的网页读取、不要据此当作正文作答，`extractionApplied = false`，不调用提取模型、不落盘；`details.pages[i].bodyStatus` 分别为 `scriptShell` / `empty`。整批没有任何可读正文（全部是 `scriptShell`/`empty`，或零页面）时 `is_error = true`，混有正常正文页面时 `is_error` 不为 `true`。跨主机重定向页 `bodyStatus = "redirect"`，不计入非正文页判定。

### 代理

`web.fetch.proxy` 是 schema 中的字符串键。WP16 为该键定义了 `none`（直连）、`env`（环境变量代理）和 `<url>`（显式代理地址）三种模式。`env` 将目标解析交给代理，会放弃连接时的本地 resolver 校验。当前 CLI 固定使用 `none` 对应的直连行为，保留本地 resolver。代理配置与运行时警告仍待接线。

### 提取与附件

集成方可向 `WebToolRuntime` 注入 `ExtractionModel`。仅当 `prompt` 非空白、页面不是 `scriptShell`/`empty`/`redirect`、当前不是远程工作区会话且正文字符数严格超过 `extract_threshold_chars`（默认 200）时才调用抽取，默认每次尝试限时 `extraction_timeout`（15 秒），单次调用所有抽取尝试共享 60 秒总预算，单次输入不超过 100,000 字符。工具后置检查与原文连续相同的 126 字符窗口（即使没有引号也检查），匹配时要求模型改写一次；若改写仍含超长原文片段，将仍超过 125 字符的片段替换为省略提示。干净抽取成功时 `extractionApplied = true`、`bodyStatus = "extracted"`，正文只展示摘要，同时把完整未抽取原文落盘并在尾部给出 `Full unextracted text saved to:` 与恢复全文的方法。

模型报错、超时、返回空白或纯省略占位符、改写重试仍失败、超过输入上限或超出总时间预算时，`extractionApplied = false`，回退到上面的非抽取正文展示（放得下给全文，放不下给摘录+开头+落盘），保证结果不比不带 `prompt` 时少正文，并在结果里附带 `extractionDiagnostic` 说明回退原因。CLI 内置工具当前未注入抽取器（`web_tools_extension` 默认 `extraction: None`），因此开箱默认行为就是完整正文与长文摘录落盘，不再出现 200 字符预览或 `[Prompt extraction unavailable]`。旧配置中曾有过的提取模型设置键已从 schema 移除；配置文件里若仍留着该键，会作为未知键原样保留在 `extra` 中，零诊断、无损写回。

支持的二进制 MIME 类型会保存为临时文件，默认按下载创建专用目录。Unix 上目录和文件的创建权限分别为 `0700` 和 `0600`，结果包含 `also saved to <path>`。写入失败时结果会报告保存错误。在远程工作区会话中不写客户端本地文件，结果报告 `binary_persistence_failed` 与 `binaryPersistenceError`，不给出 `savedPath` 或 `also saved to <path>`。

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

### 模型自带的联网搜索

使用官方 `anthropic` 渠道（Anthropic Messages 接口）或官方 `openai` 渠道（Responses 接口）时，Kiana 会在请求里附带模型服务自带的联网搜索工具，由模型服务自己搜索并返回结果和引用。搜索在模型服务那边执行，不经过本机搜索引擎、网络权限审批或域名过滤；搜索词和结果会发给该模型服务商。搜索次数记录在本次响应的 `usage.webSearchRequests`，本机费用计算目前只按 token 计，不含搜索费用。

- 同一时间只给模型一个搜索工具：当前会话已经提供本地 `web_search` 工具时，请求不再附带服务端搜索工具；在 `web.search` 里配置了本地搜索引擎凭据时也不会自动开启服务端搜索。
- Claude 的服务端工具是 `web_search_20250305`，`max_uses` 取 `web.search.maxUses`（默认 8）。OpenAI 的服务端工具是 `web_search`，没有次数参数。
- Claude 返回 `pause_turn` 时自动把已经产生的助手内容接在对话后面继续请求，最多自动续跑 8 次；同一轮里模型还调用了本地工具时，先停下来执行本地工具。
- 搜索过程（`server_tool_use`、`web_search_tool_result`、`web_search_call`）和引用（`url_citation`、`web_search_result_location`）会作为内容块保存在助手消息里，历史回放会把搜索块或搜索调用带回给模型。其它渠道和其它厂商暂不附带服务端搜索工具。
