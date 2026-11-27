# Web 与多模态

## 现状

Kiana 的 Web 能力是一条完整但"内核强、产品面薄"的五层实现：`ssrf`（URL/IP/DNS 三层校验，拒元数据地址）、`http`（`WebTransport` 契约 + 带校验 DNS 的 reqwest 客户端 + 手写逐跳重定向 + 整体超时预算）、`search`（Brave → Google CSE → Bing 有序链，重试/退避/失败切换）、`fetch`（多 URL 并行抓取、HTML 去标签转文本、10,000 字符截断）、`tools`（隐藏内联扩展 `web-tools` 注册 `web_fetch` 与 `web_search`），注册点在 `crates/kiana-coding-agent/src/app.rs:239-240`。多模态侧已有可用的图片输入链路（CLI `@file` 图片、`read` 工具读图、MCP 图片转模型图片块）、完整的图片归一化（bmp→PNG、2000×2000、4,718,592 字节、JPEG 质量候选）、非视觉模型降级、终端图片协议渲染（Kitty/iTerm2，含能力探测与环境覆盖）、Mermaid 与 LaTeX 终端渲染，以及一条库/扩展/codemode 三层但默认关闭的图像生成栈；证据分别在 `crates/kiana-core/src/image_process.rs:1035`、`crates/kiana-tools/src/read.rs:119-122`、`crates/kiana-tui/src/terminal_image.rs:1182`、`crates/kiana-ai/src/image_models.rs`。成熟度判断：安全与抓取健壮性（SSRF、重定向凭据剥离、并行失败隔离、超时预算）达到甚至超过参照实现；但"模型可用性"层面明显落后——HTML 只转纯文本不转 Markdown、没有 Claude Code 式的 prompt + 小模型提取、没有页面缓存、抓取参数全部硬编码、权限只能到工具级不能到域名级；多模态输入缺 PDF、音频、内置浏览器与交互内"粘贴图片即随提问发送"（剪贴板只落盘并插入路径，见 `crates/kiana-interactive/src/interactive_mode/input.rs:168-183` 与 `crates/kiana-interactive/src/interactive_mode.rs:3524`）。此外 `web_search` 的 key 只读环境变量、`settings.json` 无对应配置块（`crates/kiana-coding-agent/src/web/tools.rs:61-68`），`httpProxy` 存在但 `web_fetch` 有意 `no_proxy`（`crates/kiana-coding-agent/src/web/http.rs:15,329`）。

## 功能清单

### Web 抓取（web_fetch）

| 子能力 | Claude Code | Codex | Kiana 现状 | 证据 | 优先级 | 工作量 | 建议做法 |
| --- | --- | --- | --- | --- | --- | --- | --- |
| `web_fetch` 工具入口与默认激活 | 有 `WebFetch` 工具，默认可用，需权限 | 无专用抓取工具，靠 shell/网络（参照细节待确认） | ✅完整：隐藏内联扩展 `web-tools` 注册，`default_active: Some(true)` | `crates/kiana-coding-agent/src/web/tools.rs:38,138-172`；`crates/kiana-coding-agent/src/app.rs:239-240`（注释"默认不激活"已过时） | P0 | S | 修正 app.rs 陈旧注释；把激活开关纳入 `settings.json` |
| HTML→Markdown 转换 | 转 Markdown 后交给小模型（官方 tools-reference） | 不适用 | 🟡部分：去 script/style/注释/标签 + 实体解码 + 空白压缩，输出纯文本，无标题/列表/链接/表格结构 | `crates/kiana-coding-agent/src/web/fetch.rs:262-310`（`html_to_text`） | P1 | M | `html_to_text` 升级为 Markdown 渲染（标题/列表/代码块/链接），保留纯文本回退 |
| 小模型提取/摘要（`prompt` 参数） | `WebFetch` 接受 prompt，用小快模型按 prompt 处理页面（官方 tools-reference） | 无 | ❌缺失：schema 只有 `url`/`urls`；模块注释明确不调用模型 | `crates/kiana-coding-agent/src/web/tools.rs:143-159`；`crates/kiana-coding-agent/src/web/fetch.rs:1-18` | P1 | M | schema 增 `prompt`；走当前会话的子模型（可配置）做提取，结果进 `details`，原文可选保留 |
| 内置 web-fetch 子代理 | 无独立子代理（由工具内小模型完成） | 无 | ❌缺失：执行器直接抓取，无子会话/subagent 链路 | `crates/kiana-coding-agent/src/web/tools.rs:265-310` | P2 | M | 借现有 subagent 基建做"深度抓取"代理：多页爬取+汇总，工具暴露为 `web_research` |
| 重定向跟随与逐跳校验 | 跟随重定向；跳转到新域名需再次授权（官方 permissions 文档） | 参照细节待确认 | ✅完整：手写逐跳 `validate_url`+`resolve_public_host`，上限 20 跳，跨域清头/降 GET/丢 body，303 与 POST 301/302 转 GET | `crates/kiana-coding-agent/src/web/http.rs:144,230-298`；`crates/kiana-coding-agent/src/web/ssrf.rs:428` | P0 | S | 保持；补充"跨域重定向回到审批"的钩子（域名规则落地后） |
| 页面缓存 | 15 分钟缓存（官方 tools-reference） | 参照细节待确认 | ❌缺失：每次 `fetch_one` 重新请求 | `crates/kiana-coding-agent/src/web/fetch.rs:171-208` | P2 | S | 进程内 LRU + TTL（默认 15 分钟），键含最终 URL 与内容协商头；命中在 `details` 标记 `cached` |
| 超时/截止预算 | 有超时与用量限制（参照细节待确认） | 参照细节待确认 | ✅完整：单请求默认 30s，整条重定向链共享总预算，超时映射为 `Timeout` 错误 | `crates/kiana-coding-agent/src/web/http.rs:40-52,293-298`；`crates/kiana-coding-agent/src/web/fetch.rs:35-60` | P1 | S | 保留语义；把 `timeoutMs` 暴露为设置项 |
| 抓取字符上限与长页续读 | 抓取后由模型处理，未见固定 10k 截断；`Read` 支持 offset/limit 分段 | 参照细节待确认 | 🟡部分：固定 10,000 字符截断并附 `truncated`，schema 无 `offset`/`maxChars`，无法续读 | `crates/kiana-coding-agent/src/web/fetch.rs:27,232`；`crates/kiana-coding-agent/src/web/tools.rs:150-158` | P1 | S | schema 增 `offset`（字符）与可选 `maxChars`；默认上限提到 50k，截断返回下一条 offset |
| 抓取支持的内容类型 | 支持 HTML→Markdown，其余多经模型或报错 | 参照细节待确认 | ✅完整：html→文本，`text/*`/json/xml 原样，其余明确报 `unsupported content type`；2 MiB 响应上限 | `crates/kiana-coding-agent/src/web/fetch.rs:29,210-230` | P1 | S | 保留；后续补 `text/markdown` 直通与 PDF 分支（见 PDF 行） |
| 抓取请求头/UA/内容协商 | 有固定 UA 与内容协商（官方细节待确认） | 参照细节待确认 | 🟡部分：UA 硬编码 `kiana/0.1 (+…)`；`accept` 无 `text/markdown`；`content_type()` 丢弃 charset，正文一律 UTF-8 lossy（非 UTF-8 页面乱码） | `crates/kiana-coding-agent/src/web/http.rs:82-88,137-143`；`crates/kiana-coding-agent/src/web/fetch.rs:188-196,223` | P1 | S | 按 charset 解码（encoding_rs）；`accept` 加 `text/markdown`；UA/额外头可配置 |
| 出网代理与网络隔离 | 走环境代理/设置（参照细节待确认） | sandbox 网络域名白名单（参照细节待确认） | 🟡部分：为防 SSRF 绕过有意禁用环境代理；全局 `httpProxy` 存在但 Web 层不读；无域名白名单 | `crates/kiana-coding-agent/src/web/http.rs:15,322-331`；`crates/kiana-config/src/settings/schema.rs:890` | P1 | M | 新增 `web.fetch.proxy: "env"\|"none"\|<url>"`，默认仍 `none`；配 `allowedDomains` 后代理仅出放行域 |
| `web_fetch` 域名级权限规则 | 支持 `WebFetch(domain:example.com)` 规则（官方 permissions 文档） | 无抓取工具，不适用 | ❌缺失：`PermissionRule` 无 domain 变体；`web_fetch` 归 `ActionKind::Network` 后直接空分支；审批卡只显示 Domain 但不能存域名规则 | `crates/kiana-permissions/src/policy.rs:39-120,1687`；`crates/kiana-permissions/src/request.rs:389,174`；`crates/kiana-interactive/src/render_core/approval.rs:753-763` | P1 | M | `PermissionRule` 增 `domain`（glob）；request 从 `url`/`urls` 提 host；CLI 增 `--allow 'domain:docs.rs'`；"总是允许"写域名规则而非工具级 |
| 本地/内网/元数据地址拒绝 | 抓取走 URL 校验（参照细节待确认） | 参照细节待确认 | ✅完整：URL 层、DNS 解析层、连接时解析器三层校验；拒 169.254.169.254、100.100.100.200、IPv4-mapped | `crates/kiana-coding-agent/src/web/ssrf.rs:136,263,286,393`；`crates/kiana-coding-agent/src/web/http.rs:322-331` | P0 | S | 保持；补 IPv6 特殊段测试快照 |
| 批量 URL 并行抓取 | 无批量参数（逐次调用） | 无 | ✅完整：最多 20 URL，`JoinSet` 并行，结果按输入顺序占位，单页失败以 `failures` 隔离 | `crates/kiana-coding-agent/src/web/fetch.rs:31,98-170`；`crates/kiana-coding-agent/src/web/tools.rs:150-158` | P2 | S | 保持；批量里对同域做并发上限（礼貌抓取） |
| 抓取/搜索的取消语义 | 可中断（参照细节待确认） | 参照细节待确认 | ✅完整：`CancellationToken` + biased `select`，取消优先于已完成的工作 | `crates/kiana-coding-agent/src/web/tools.rs:312-340` | P2 | S | 保持；补取消后 `details` 的状态字段 |
| JS 渲染/登录态页面抓取 | 不执行 JS，返回静态 HTML（参照细节待确认） | 不适用 | ✅完整（有意不支持）：无 JS 引擎，非 HTML/文本内容明确报错，不会静默返回空 | `crates/kiana-coding-agent/src/web/fetch.rs:1-18,210-230` | P2 | S | 文档明确边界；需要时走 MCP 浏览器（见"内置浏览器自动化"） |

### Web 搜索（web_search）

| 子能力 | Claude Code | Codex | Kiana 现状 | 证据 | 优先级 | 工作量 | 建议做法 |
| --- | --- | --- | --- | --- | --- | --- | --- |
| 搜索提供方/后端 | 服务端搜索（无需用户 key） | 内置 `web_search`（托管，配置项见下，参照细节待确认） | ✅完整：Brave / Google CSE / Bing 三个适配器 + 有序链 | `crates/kiana-coding-agent/src/web/search.rs:431,532,617,694` | P1 | S | 保持 BYO-key 链；后续加自建/第三方后端作为链首可选项 |
| 搜索激活与模式开关 | 默认可用，需权限 | `web_search = "cached"\|"live"\|"disabled"`（参照细节待确认） | 🟡部分：仅按注册时环境变量条件激活；无 cached/live/off 模式，无设置项 | `crates/kiana-coding-agent/src/web/tools.rs:61-68,128,233-260` | P1 | S | `web.search.mode` 四态；cached 复用页面缓存，live 强制新请求；设置优先于环境变量 |
| 搜索 key 配置 | 服务端，无用户 key | 托管，无用户 key | 🟡部分：只读 `BRAVE_API_KEY`/`BING_API_KEY`/`GOOGLE_CSE_API_KEY`+`GOOGLE_CSE_CX`，`settings.json` 无块；注册后改环境变量无效 | `crates/kiana-coding-agent/src/web/tools.rs:61-68,233-260`；`docs/guide/tools.md:171` | P1 | S | 设置里存 `apiKeyEnv` 引用（不落明文 key）+ 可选 `apiKey`；保留环境变量兼容 |
| 搜索域名/站点过滤 | `WebSearch` 支持 `allowed_domains`/`blocked_domains`（官方 tools-reference） | `[tools.web_search] allowed_domains`（参照细节待确认） | ❌缺失：`SearchQuery` 只有 query/limit/recency，引擎 URL 构造无 site 参数 | `crates/kiana-coding-agent/src/web/search.rs:70,431,532,617` | P1 | M | schema 增 `allowedDomains`/`blockedDomains`；各引擎映射 `site:`/`domain` 参数；结果端二次过滤兜底 |
| 搜索结果引用/URL 呈现 | 结果含标题/URL/摘要，供模型引用 | 同左（参照细节待确认） | 🟡部分：格式化为 `n. title / url / snippet` 文本，`details` 里有结构化 JSON，但无独立 citations 结构 | `crates/kiana-coding-agent/src/web/tools.rs:213-227` | P2 | S | `structured_content` 输出 `citations[{title,url}]`，渲染层做可点击引用 |
| 搜索结果时间范围 | 有日期过滤（参照细节待确认） | 参照细节待确认 | 🟡部分：`Recency{Day,Week,Month,Year}` 已实现且三引擎都映射了时间参数，但工具层硬编码 `recency: None` | `crates/kiana-coding-agent/src/web/search.rs:51`；`crates/kiana-coding-agent/src/web/tools.rs:207` | P2 | S | schema 暴露 `recency` 枚举，透传 |
| 单次调用多查询 | 无（逐次调用） | 参照细节待确认 | ❌缺失：schema 只有单个 `query` | `crates/kiana-coding-agent/src/web/tools.rs:100-118` | P2 | S | 支持 `queries: string[]`，并行+合并去重 |
| 结果条数上限 | 有上限（参照细节待确认） | 有（参照细节待确认） | ✅完整：`limit` 1..20，默认 10，越界钳制 | `crates/kiana-coding-agent/src/web/tools.rs:190-200`；`crates/kiana-coding-agent/src/web/search.rs:42` | P2 | S | 保持 |
| 搜索重试与失败切换 | 无用户可见细节（参照细节待确认） | 参照细节待确认 | ✅完整：每引擎 3 次尝试、链级 6 次、250/2000ms 退避、`rate limited` 可重试、失败进 `failures` 后切下一引擎 | `crates/kiana-coding-agent/src/web/search.rs:38-46,314,355` | P1 | S | 保持；重试事件记入 `details` |
| 搜索会话配额/限流 | 有 WebSearch 用量限制（官方文档提及 usage limits，细节待确认） | 参照细节待确认 | ❌缺失：无按会话/按天计数 | `crates/kiana-coding-agent/src/web/tools.rs:184-231` | P2 | S | 会话级计数器（默认如 50 次/会话），到限返回明确错误 |
| `web_search` 权限规则形态 | 工具级权限 + 参数规则（参照细节待确认） | 参照细节待确认 | ✅完整：与 `web_fetch` 同归 `ActionKind::Network`，`tool:web_search` 规则与审批可用 | `crates/kiana-permissions/src/request.rs:389`；`docs/guide/permissions.md:107` | P1 | S | 域名过滤落地后同步支持"搜索域"规则 |

### 多模态输入

| 子能力 | Claude Code | Codex | Kiana 现状 | 证据 | 优先级 | 工作量 | 建议做法 |
| --- | --- | --- | --- | --- | --- | --- | --- |
| CLI `@file` 图片附件 | 支持路径/粘贴/拖拽图片（官方 CLI 文档，细节待确认） | `-i/--image` 附加图片（参照细节待确认） | ✅完整：`@image.png` 经 MIME 嗅探→`process_image`→`initial_images`→会话图片块 | `crates/kiana-coding-agent/src/cli/file_processor.rs:1-18`；`crates/kiana-coding-agent/src/app.rs:926,958`；`crates/kiana-interactive/src/interactive_mode.rs:3416,3495` | P0 | S | 保持；帮助文本补图片示例说明 |
| 专用 `--image` 旗标 | 无专用旗标（靠粘贴/拖拽/路径，细节待确认） | `-i/--image`（参照细节待确认） | ❌缺失：`args.rs` 无 image 选项，只有位置参数 `@files` | `crates/kiana-coding-agent/src/cli/args.rs:170-188,420-433,771-776` | P2 | S | 增 `-i/--image <path>`，复用 `file_processor` 的图片分支，允许与 `@files` 混用 |
| 剪贴板粘贴图片 | 粘贴图片直接作为附件（官方交互文档） | TUI 粘贴文本；GUI 可拖拽（参照细节待确认） | 🟡部分：能从剪贴板取图并落盘到 `kiana-clipboard-{uuid}.{ext}`，但只把路径文本插入编辑器；提交用 `PromptOptions::default()`，不附带 `images` | `crates/kiana-interactive/src/interactive_mode/input.rs:51-99,168-183,322-376`；`crates/kiana-interactive/src/interactive_mode.rs:3524`；`crates/kiana-session/src/agent_session/types.rs:501-512` | P1 | S | 编辑器维护附件列表：粘贴图片→缩略标记→提交时装进 `PromptOptions.images`；keybinding 已有 `app.clipboard.pasteImage` |
| 终端拖放图片 | 支持拖拽图片（官方文档） | 参照细节待确认 | 🟡部分：从文件管理器拖入得到的是路径文本，不会识别为图片附件；需手动 `read` 才能看图 | `crates/kiana-interactive/src/interactive_mode/input.rs:123-160`；`crates/kiana-tools/src/read.rs:119-122` | P2 | M | 粘贴/拖放文本若命中图片扩展名，转附件项而不是纯路径 |
| 会话中 `@` 路径补全与读图 | `@` 文件提及补全（官方交互文档） | `@` 文件提及（参照细节待确认） | 🟡部分：交互层无 `@` 补全实现（grep 无 mention 相关代码）；模型可经 `read` 工具读图，但无输入期附件化 | `crates/kiana-interactive/src`（无 mention/file_mention 符号）；`crates/kiana-tools/src/read.rs:119-122` | P2 | M | 复用补全框架实现 `@` 文件提及，图片项直接生成附件 |
| 图片格式/尺寸/体积归一化 | 有尺寸与体积限制（细节待确认） | 参照细节待确认 | ✅完整：jpg/png/gif/webp/bmp 嗅探；bmp→PNG；最长边 2000；4,718,592 字节；JPEG 质量候选；EXIF 方向；失败降级为 `[Image omitted: …]` | `crates/kiana-core/src/mime.rs:64`；`crates/kiana-core/src/image_process.rs:120-125,1035` | P0 | S | 保持；把上限暴露为 `images.maxBytes/maxWidth/maxHeight` |
| 非视觉模型的图片降级 | 图片被拒/转为文本提示（细节待确认） | 参照细节待确认 | ✅完整：`NON_VISION_IMAGE_NOTE` 文本提示 + `blockImages` 动态开关；按模型 catalog 决定是否附图片 | `crates/kiana-tools/src/read.rs:122`；`crates/kiana-session/src/sdk.rs:544-548`；`crates/kiana-config/src/settings/schema.rs:713-716` | P0 | S | 保持；`blockImages` 纳入统一 `images` 设置组 |
| 终端内联图片渲染 | 参照细节待确认 | 参照细节待确认 | ✅完整：Kitty/iTerm2 编码器、能力探测缓存、`KIANA_IMAGE_PROTOCOL`/`KIANA_TRUE_COLOR`/`KIANA_HYPERLINKS` 覆盖、宽度单元格设置、工具结果图片直渲 | `crates/kiana-tui/src/terminal_image.rs:1182,1225,1384,1540`；`crates/kiana-interactive/src/interactive_mode/render.rs:394-423`；`crates/kiana-interactive/src/components/tool_execution.rs:1001-1040` | P2 | S | 保持；补协议降级链的可观测日志 |
| Markdown 内图片链接渲染 | 不渲染终端图片（显示链接/alt） | 参照细节待确认 | ❌缺失：Markdown 渲染把图片 token 压成 alt 文本，不抓取不渲染（这是保守做法） | `crates/kiana-tui/src/components/markdown/mod.rs:371,446-453,775` | P2 | M | `markdown.images = off\|alt\|render`；render 仅对本地/明确允许域生效，复用终端图片管线 |
| 截图输入 | 依赖系统粘贴（细节待确认） | 参照细节待确认 | 🟡部分：无截图采集命令；但用户截图后经剪贴板粘贴会被落盘为临时图片（随后需手动引用路径） | `crates/kiana-interactive/src/interactive_mode/input.rs:168-183` | P2 | M | 剪贴板附加化落地后，截图粘贴即附件；可选 `/screenshot` 命令调系统工具 |
| PDF 读取 | `Read` 支持 PDF 分页（官方 tools-reference：最多 20 页/请求，>10 页必须给 pages） | 参照细节待确认 | ❌缺失：全仓库无 PDF 解析；`read` 对非图片按 UTF-8 lossy 文本处理；`@file` 同样当文本 | `crates/kiana-tools/src/read.rs:119`（仅文本/图片）；`crates/kiana-coding-agent/src/cli/file_processor.rs:1-18`；grep `pdf` 仅命中测试/技能名 | P1 | L | `read` 增 PDF 分支：文本层提取 + 页图渲染（走图片归一化）；参数 `pages`；无文本层时按页转图 |
| MCP 二进制资源 | MCP 资源读取并入上下文（细节待确认） | MCP 支持（参照细节待确认） | ✅完整：协议层资源转 text/image/二进制占位；内置扩展把非图片二进制落临时文件返回路径 | `crates/kiana-mcp/src/protocol_types.rs:1257-1270`；`crates/kiana-builtin-extensions/src/mcp/tools.rs:868` | P2 | S | 保持；统一两条路径的占位文案与清理策略 |
| MCP 图片内容 → 多模态输入 | MCP 图片进模型（细节待确认） | 参照细节待确认 | ✅完整：`ContentBlock::Image` → `LlmContent::image`；内置工具路径同样转图片块 | `crates/kiana-mcp/src/protocol_types.rs:1211-1216`；`crates/kiana-builtin-extensions/src/mcp/tools.rs:386` | P1 | S | 保持；补尺寸/体积归一化（MCP 图片当前未走 `process_image`，待确认） |
| 音频输入 | 无音频输入（语音听写另计，细节待确认） | 参照细节待确认 | ❌缺失：`ModelInputModality` 只有 Text/Image；`UserContentBlock` 只有 Text/Image | `crates/kiana-ai/src/types.rs:148,481` | P2 | L | 模型能力允许时增 `Audio` 模态与内容块；否则明确提示不支持 |
| MCP 音频内容 | 参照细节待确认 | 参照细节待确认 | 🟡部分：协议能解析 `AudioContent`，转换时压成 `"[audio {mime} omitted]"` 文本占位 | `crates/kiana-mcp/src/protocol_types.rs:888,1068,1211-1216`；`crates/kiana-builtin-extensions/src/mcp/tools.rs:438` | P2 | M | 落盘为音频文件返回路径（与二进制资源一致），等音频输入落地后直连 |

### 图像生成与富媒体渲染

| 子能力 | Claude Code | Codex | Kiana 现状 | 证据 | 优先级 | 工作量 | 建议做法 |
| --- | --- | --- | --- | --- | --- | --- | --- |
| 模型图像生成能力 | 无内置生成工具（细节待确认） | 参照细节待确认 | 🟡部分：`kiana-ai` 有 OpenRouter images API 与 `generate_images`，扩展 API 暴露 `models.generateImages`，codemode 有 `generateImages`，但内置 codemode 默认不激活，无面向用户的独立工具 | `crates/kiana-ai/src/image_models.rs`；`crates/kiana-ai/src/api/openrouter_images.rs:784`；`crates/kiana-extensions/src/runner/context.rs:3450,4734`；`crates/kiana-builtin-extensions/src/codemode/index.rs:262` | P2 | M | 注册默认激活的 `image_generate` 工具（受 permission 的 Write/Other 约束），或在 `/settings` 提供开关 |
| 生成图片的展示/渲染 | 参照细节待确认 | 参照细节待确认 | 🟡部分：工具结果里的 Image 块能渲染成终端图片；助手消息层面的图片块无专门渲染路径；codemode 会把图片保存到磁盘 | `crates/kiana-interactive/src/components/tool_execution.rs:1001-1040,1072-1084`；`crates/kiana-builtin-extensions/src/codemode/execute.rs:776,950,1849,1862-1877` | P2 | S | 生成结果统一返回 Image 块 + 落盘路径；渲染层按 `showImages` 决定内联或路径 |
| Mermaid 图终端渲染 | 不渲染终端图（显示代码） | 参照细节待确认 | ✅完整：off/final/streaming 三模式，流式 transformer，`/settings` 可切换 | `crates/kiana-interactive/src/components/mermaid.rs:251`；`crates/kiana-interactive/src/interactive_mode.rs:1789-1793`；`crates/kiana-config/src/settings/schema.rs:753-758` | P2 | S | 保持；无头模式补文本化回退 |
| LaTeX 渲染 | 不渲染终端 LaTeX（显示源码） | 参照细节待确认 | ✅完整：`kiana-tui` 有 LaTeX 渲染器与 Markdown 扩展 | `crates/kiana-tui/src/latex.rs`；`crates/kiana-tui/src/markdown/latex_ext.rs:157,296`；`crates/kiana-tui/src/index.rs:118` | P2 | S | 保持 |
| 内置浏览器自动化 | 无内置浏览器，经 MCP（Playwright 等） | 参照细节待确认 | ❌缺失：只有静态抓取，无导航/点击/截图能力；MCP 可作为外部补齐路径 | `crates/kiana-coding-agent/src/web/`（仅 fetch/http/search/ssrf/tools）；`docs/guide/mcp.md` | P2 | L | 不自研浏览器；提供 MCP 浏览器配置模板（`mcp.json`）+ 文档 |

## 用户现在怎么配置

### 配置文件与作用域

| 入口 | 路径/格式 | 说明 | 证据 |
| --- | --- | --- | --- |
| 全局设置 | `<agentDir>/settings.json`，默认 `~/.kiana/agent/settings.json`；`KIANA_CODING_AGENT_DIR` 可改 agentDir | JSON，camelCase 键，严格校验（未知键报诊断） | `crates/kiana-core/src/config.rs:163,1633-1645,1667` |
| 项目设置 | `<cwd>/.kiana/settings.json` | 项目受信任时才读取；与全局分层合并 | `crates/kiana-config/src/settings/layers.rs:75-81`；`docs/guide/settings.md` |
| 项目本地设置 | `<cwd>/.kiana/settings.local.json` | 权限规则写回该层（保留键序，走 kiana-json） | `crates/kiana-config/src/settings/permissions.rs` |
| 系统/托管/企业层 | `layers.rs` 定义的 Managed/System/Enterprise 作用域 | 具体文件名以该文件为准 | `crates/kiana-config/src/settings/layers.rs:75-81` |
| 键位绑定 | `<agentDir>/keybindings.json` | `app.clipboard.pasteImage` 默认 `ctrl+v`（Windows `alt+v`） | `crates/kiana-config/src/keybindings/mod.rs:303` |

现有相关字段（`settings.json`）：

| 键 | 类型 | 默认 | 作用 | 证据 |
| --- | --- | --- | --- | --- |
| `defaultTools` | string[] | 内建七件套 | 工具激活/过滤；扩展工具仍按自身 `default_active` | `crates/kiana-config/src/settings/schema.rs:878,952`；`docs/guide/tools.md:91-113` |
| `permissions.mode` / `permissions.rules` / `allow` / `deny` / `ask` | string / object[] | 未设置时权限引擎关闭 | 工具级规则，无域名维度 | `crates/kiana-config/src/settings/strict.rs:325-343`；`crates/kiana-permissions/src/policy.rs:1687` |
| `terminal.showImages` | bool | `true` | 是否内联渲染图片 | `crates/kiana-config/src/settings/schema.rs:680-710`；`defaults.rs:212-230` |
| `terminal.imageWidthCells` | number | `60` | 内联图片宽度（单元格） | 同上 |
| `terminal.images` | string | 自动探测 | 终端图片协议（kitty/iterm2/auto/false 等） | 同上 |
| `terminal.trueColor` / `terminal.hyperlinks` | bool | 自动 | 颜色/超链接能力 | 同上 |
| `images.autoResize` | bool | `true` | 发送前自动缩放 | `crates/kiana-config/src/settings/schema.rs:713-716` |
| `images.blockImages` | bool | `false` | 完全屏蔽图片内容 | 同上；`crates/kiana-session/src/sdk.rs:544-548` |
| `markdown.mermaid` | string | `Streaming` | Mermaid 渲染模式 off/final/streaming | `crates/kiana-config/src/settings/schema.rs:753-758`；`defaults.rs:212-230` |
| `httpProxy` | string | 未设置 | 全局代理；**Web 抓取层不读取** | `crates/kiana-config/src/settings/schema.rs:890`；`crates/kiana-coding-agent/src/web/http.rs:15,329` |

注意：**没有 `web` 配置块，也没有任何搜索/抓取相关设置键**；页面缓存、UA、超时、字符上限、域名白名单在 `settings.json` 里都不存在。

### 环境变量

| 变量 | 作用 | 证据 |
| --- | --- | --- |
| `BRAVE_API_KEY` / `BING_API_KEY` / `GOOGLE_CSE_API_KEY` + `GOOGLE_CSE_CX` | 搜索 key；注册时判定 `web_search` 是否默认激活；运行中修改不生效 | `crates/kiana-coding-agent/src/web/tools.rs:61-68,233-260`；`docs/guide/tools.md:139-143,171` |
| `KIANA_IMAGE_PROTOCOL` | 强制终端图片协议（覆盖探测） | `crates/kiana-tui/src/terminal_image.rs:1182` |
| `KIANA_TRUE_COLOR` / `KIANA_HYPERLINKS` | 覆盖颜色/超链接能力探测 | 同上 |
| `KIANA_CLIPBOARD_OSC52` | 无 SSH 标记时仍强制走 OSC 52 剪贴板通路 | `crates/kiana-core/src/clipboard.rs:472-477` |
| `KIANA_CODING_AGENT_DIR` | 改 agentDir（设置与 keybindings 位置） | `crates/kiana-core/src/config.rs:178` |
| `KIANA_OFFLINE` | 资源包安装/刷新离线模式（不影响 web 工具） | `crates/kiana-resources/src/package/mod.rs:114` |
| `KIANA_PERMISSIONS` / `KIANA_PERMISSION_MODE` | 权限模式（`web_fetch` 走 Network 动作） | `docs/guide/tools.md:335-338`；`crates/kiana-permissions/src/request.rs:389` |

### 命令行

| 参数 | 作用 | 证据 |
| --- | --- | --- |
| `--tools/-t`、`--exclude-tools/-xt`、`--no-tools/-nt`、`--no-builtin-tools/-nbt` | 激活/排除 `web_fetch`、`web_search`；普通 allowlist 会过滤掉未列出的扩展工具 | `crates/kiana-coding-agent/src/cli/args.rs:170-188,420-433`；`docs/guide/tools.md:58-90` |
| `--allow` / `--deny` | 规则文本（`tool:`/`command:`/`path:`/裸名/通配），如 `--allow 'tool:web_fetch'` | `crates/kiana-permissions/src/policy.rs:1687`；`docs/guide/headless.md:130-131` |
| `--permission-mode` | `read-only\|workspace\|default\|accept-edits\|bypass` | `docs/guide/tools.md:338` |
| `--add-dir` | 额外可写根（与 Web 无关） | `docs/guide/tools.md:336` |
| 位置参数 `@files...` | 启动时读取 `@image.png` 等附件；**无 `--image`/`-i` 选项** | `crates/kiana-coding-agent/src/cli/args.rs:738,771-776,825` |

### 交互命令与关键操作

- `/settings` 面板：切换 `showImages`、`autoResize`、`blockImages`、Mermaid 模式（`crates/kiana-interactive/src/interactive_mode/commands/settings.rs:398-401,518-523,1079`）。
- `ctrl+v`（Windows `alt+v`）粘贴：有图片时落盘并插入路径文本，不直接作为附件（`crates/kiana-interactive/src/interactive_mode/input.rs:168-183`；`crates/kiana-config/src/keybindings/mod.rs:303`）。
- 直接说"读这张图"并给出路径：模型调用 `read` 工具，图片经 `process_image` 后进入上下文（`crates/kiana-tools/src/read.rs:119-122`）。

### 现存问题

1. **Web 配置全靠环境变量，无法项目化/持久化**：搜索 key 只读环境变量，注册时判定一次；`settings.json` 无 `web` 块，`/settings` 也没有 Web 页（`crates/kiana-coding-agent/src/web/tools.rs:61-68,128`；`docs/guide/tools.md:171`）。
2. **抓取参数全部硬编码**：10,000 字符、2 MiB、30s、20 URL、固定 UA、固定 `accept`、20 跳重定向，用户无法调（`crates/kiana-coding-agent/src/web/fetch.rs:27-31`；`crates/kiana-coding-agent/src/web/http.rs:40-52,137-143,144`）。
3. **代理语义割裂**：`httpProxy` 是全局设置且被其它网络组件使用，但 `web_fetch` 为防 SSRF 绕过有意 `no_proxy`，企业强制代理下 web 抓取直接不可用，且无"允许代理"的例外开关（`crates/kiana-coding-agent/src/web/http.rs:15,329`；`crates/kiana-config/src/settings/schema.rs:890`）。
4. **权限粒度只有工具级**：`PermissionRule` 没有 domain/host 字段，审批卡显示 Domain 却不能保存域名规则；"总是允许"只能放行整个 `web_fetch`（`crates/kiana-permissions/src/policy.rs:39-120,1687`；`crates/kiana-interactive/src/render_core/approval.rs:753-763`；`crates/kiana-permissions/src/request.rs:174`）。
5. **多模态配置分散、命名不一致**：`terminal.showImages`、`terminal.imageWidthCells`、`images.autoResize`、`images.blockImages`、`markdown.mermaid` 分属三组；`showImages` 只管渲染不管输入；上限/尺寸没有设置项（`crates/kiana-config/src/settings/schema.rs:680-716,753-758`）。
6. **剪贴板图片不随提问发送**：粘贴只是"落盘 + 插路径"，提交时 `PromptOptions::default()`，`PromptOptions.images` 已存在却无人填充（`crates/kiana-interactive/src/interactive_mode/input.rs:168-183`；`crates/kiana-interactive/src/interactive_mode.rs:3524`；`crates/kiana-session/src/agent_session/types.rs:501-512`）。
7. **文档与实现有陈旧描述**：`app.rs:239-240` 注释仍写"默认不激活；--tools web_search,web_fetch 启用"，与 `web_fetch` 的 `default_active: Some(true)` 矛盾（`crates/kiana-coding-agent/src/app.rs:239-240`；`crates/kiana-coding-agent/src/web/tools.rs:168`）。
8. **没有发布的设置 JSON Schema**：`schema.rs` 注释提到 TS 时代曾产出 `schemas/settings.schema.json`，但 Kiana 自己的 schema 文件在仓库中不存在（`reference_project/` 下只有第三方同名文件），编辑器无法补全/校验（`crates/kiana-config/src/settings/schema.rs:3-4`）。
9. **图片附件入口不统一**：启动期 `@file` 支持图片，会话内既无 `--image` 也无 `@` 补全，同一件事三套入口缺失两套（`crates/kiana-coding-agent/src/cli/file_processor.rs:1-18`；`crates/kiana-coding-agent/src/cli/args.rs:771-776`）。

## 建议的配置形态

原则：沿用 `settings.json` 的 camelCase + 分层合并 + 严格校验，不发明新配置文件；新增键全部可选，旧配置行为不变。

### 1. 新增顶层 `web` 块

```json
{
  "web": {
    "fetch": {
      "timeoutMs": 30000,
      "maxChars": 50000,
      "maxBytes": 2097152,
      "maxUrls": 20,
      "maxRedirects": 20,
      "cacheTtlMs": 900000,
      "userAgent": "kiana/0.1",
      "proxy": "none",
      "allowedDomains": ["docs.rs", "*.github.com"],
      "deniedDomains": ["*.internal.example"],
      "extract": {
        "mode": "off",
        "model": "default"
      }
    },
    "search": {
      "mode": "auto",
      "defaultLimit": 10,
      "recency": "any",
      "allowedDomains": [],
      "blockedDomains": [],
      "sessionQuota": 50,
      "apis": {
        "brave": { "apiKeyEnv": "BRAVE_API_KEY" },
        "googleCse": {
          "apiKeyEnv": "GOOGLE_CSE_API_KEY",
          "cxEnv": "GOOGLE_CSE_CX"
        },
        "bing": { "apiKeyEnv": "BING_API_KEY" }
      },
      "chain": ["brave", "googleCse", "bing"]
    }
  }
}
```

要点：
- `fetch.proxy`：`"none"`（默认，保持现有安全语义）、`"env"`（走环境变量）、或显式 URL；选择 `"env"`/URL 时仍受 `allowedDomains` 约束。
- `search.mode`：`auto`（有 key 即默认激活，等价现状）、`off`（默认不激活）、`cached`/`live`（缓存复用/强制刷新）。
- `extract.mode`：`off`（默认，纯文本）、`model`（Claude Code 式小模型按 `prompt` 提取，`prompt` 参数在 mode=off 时忽略）。
- key 用 `apiKeyEnv` 引用环境变量，避免明文入库；可选 `apiKey` 字段但文档标注不推荐，并允许后续接凭据存储。

### 2. 权限规则增加域名维度（扩展现有 `PermissionRule`，不新建体系）

```json
{
  "permissions": {
    "rules": [
      { "tool": "web_fetch", "domain": "docs.rs", "decision": "allow" },
      { "tool": "web_fetch", "domain": "*.example.com", "decision": "allow" },
      { "tool": "web_fetch", "domain": "*.internal.example", "decision": "deny" },
      { "tool": "web_search", "decision": "ask" }
    ]
  }
}
```

CLI 与规则文本同步扩展（沿用 `tool:`/`command:`/`path:` 风格）：

```bash
kiana --allow 'domain:docs.rs' --deny 'domain:*.internal.example'
kiana --allow 'tool:web_fetch'   # 兼容旧语义：放行整个工具
```

语义建议：deny 域名对项目层不可被放宽（deny 并集）；allow 域名在项目层与全局层取交集；命中跨域重定向时按新域重新决策。

### 3. 统一媒体配置：在现有 `images`/`terminal`/`markdown` 下扩展，不新增 `media` 块

```json
{
  "images": {
    "autoResize": true,
    "blockImages": false,
    "maxBytes": 4718592,
    "maxWidth": 2000,
    "maxHeight": 2000,
    "paste": "attach",
    "read": true
  },
  "terminal": {
    "showImages": true,
    "imageWidthCells": 60,
    "images": "auto",
    "trueColor": "auto",
    "hyperlinks": "auto"
  },
  "markdown": {
    "mermaid": "streaming",
    "images": "alt"
  }
}
```

- `images.paste`：`"attach"`（默认，粘贴图片直接作为本轮附件，补上 `PromptOptions.images`）或 `"path"`（兼容旧行为）。
- `images.maxBytes/maxWidth/maxHeight`：把 `image_process.rs` 的常量变成可调项，默认值不变。
- `markdown.images`：`"off"`/`"alt"`（默认）/`"render"`；`render` 仅对本地文件与 `web.fetch.allowedDomains` 内 URL 生效。

### 4. CLI 补齐入口（不新增配置形态）

```bash
kiana -i screenshot.png "这个报错怎么修"
kiana @image.png --tools web_search "看图搜索相似问题"
```

`-i/--image` 与 `@file` 走同一条 `file_processor` 图片分支；`--image` 只是把"图片附件"从"位置参数"中独立出来，语义与现有实现一致。

### 5. 迁移与兼容

- 新增键均为可选，缺省即现状；`web.search.mode=auto` 等价当前"有 key 即激活"。
- 环境变量继续生效且优先级低于 `settings.json`；两条路径冲突时在诊断里提示来源。
- 若把 `web_fetch.proxy` 默认从"永久 none"改为可配，需要在文档明确 SSRF 风险：代理会改变 DNS 解析路径，必须保留应用层 `validate_url`/`resolve_public_host` 与连接后 IP 复核。
- 发布 `schemas/settings.schema.json`（由 `schema.rs` 导出），让编辑器补全新增的 `web`/`images`/`permissions.rules.domain`。

## Kiana 独有能力

1. **三层 SSRF 防护 + 逐跳重定向校验**：URL 语法层、DNS 解析层、连接时解析器复验；元数据地址（169.254.169.254、100.100.100.200、IPv4-mapped）显式拒绝；重定向每一跳都重新校验并在跨域时清头/降 GET/丢 body（`crates/kiana-coding-agent/src/web/ssrf.rs:136,263,286,393,428`；`crates/kiana-coding-agent/src/web/http.rs:230-331`）。这是参照实现未在文档中强调的深度。
2. **单请求整体超时预算 + 流式读取上限**：不是每跳计时，而是整条重定向链共享一个 deadline，响应体分块读取时增量限流（`crates/kiana-coding-agent/src/web/http.rs:293-298`），比常见的"每跳超时"更抗慢速攻击。
3. **20 URL 并行抓取 + 顺序隔离**：`JoinSet` 并发，结果按输入顺序占位，单页失败不污染整批，取消逐层穿透（`crates/kiana-coding-agent/src/web/fetch.rs:98-170`；`crates/kiana-coding-agent/src/web/tools.rs:312-340`）。
4. **BYO-key 多引擎搜索链**：Brave → Google CSE → Bing 编排、每引擎重试、链级退避与失败切换，`failures` 可观测（`crates/kiana-coding-agent/src/web/search.rs:38-46,314-360`）。Claude Code/Codex 是托管搜索，Kiana 可按自身 key 与合规要求选择后端。
5. **终端富媒体渲染栈**：Kitty/iTerm2 图片协议、能力探测缓存与环境覆盖、Mermaid 三模式（含流式）、LaTeX 渲染、工具结果图片直渲（`crates/kiana-tui/src/terminal_image.rs:1182`；`crates/kiana-interactive/src/components/mermaid.rs:251`；`crates/kiana-tui/src/latex.rs`；`crates/kiana-interactive/src/components/tool_execution.rs:1001-1040`）。这是纯 TUI 路线上的差异化体验。
6. **图像生成的三层可扩展栈**：`kiana-ai` 库级 `generate_images`、扩展 API `models.generateImages`、codemode `generateImages`（`crates/kiana-ai/src/api/openrouter_images.rs:784`；`crates/kiana-extensions/src/runner/context.rs:3450`；`crates/kiana-builtin-extensions/src/codemode/execute.rs:2413`），可被技能/扩展复用，不止一个内置工具。
7. **剪贴板三级回退与多平台后端**：文件路径 → 图片 → 文本，Termux/Wayland/X11/PowerShell/native 命令链 + OSC 52 回退（`crates/kiana-interactive/src/interactive_mode/input.rs:51-183`；`crates/kiana-core/src/clipboard.rs:586-605,693-740`；`KIANA_CLIPBOARD_OSC52` 覆盖见 `:472-477`）。基础比多数 TUI agent 完整，缺的只是"附加到 prompt"这最后一跳。
8. **MCP 二进制资源落盘路径**：非图片二进制写临时文件并返回路径，模型可继续用工具处理，而不是只给一句"omitted"（`crates/kiana-builtin-extensions/src/mcp/tools.rs:868`）；音频目前还是占位，补齐后可复用同一路径。
