# WP16 工具面：Read 媒体/PDF/Notebook、NotebookEdit、LSP、Glob/LS、apply_patch 门槛、原生 WebFetch/WebSearch

> 读者：codex（gpt-6.2-sol）。本文给的是「抄哪里、改成什么、怎么验收」，不是设计散文；能复制就复制，改写成 Kiana 类型即可。
> 基线：`integration-hardening` @ 2026-11-25。所有现状行号与抄源行号均已逐条用 `sed`/`grep` 复核（2026-11-25 复审版；复核口径：行号必须指向所声称的实现，允许 ±2 行覆盖签名/属性）；`agent_session` 已拆成目录模块，session 侧只按符号名引用。
> 许可口径：按用户指示，来源许可只登记、不参与筛选。`reference_project/` 只读，不得修改；ADR-016 生效后，参考代码的文件边界与注释不构成约束，按 Kiana 结构自由重写。

## 目标与范围（含明确不做的内容）

### 做

1. **Read 文本面**：1-based 行号（紧凑 `N\t行`）、文件大小上限（默认 256 KiB）、输出 token/字节双上限、二进制拒绝、BOM 嗅探/显式编码、重复读占位符。
2. **Read PDF**：`pages` 参数（`"5"` / `"1-10"` / `"3-"`）、20 页/次上限、>10 页必须显式分页、`%PDF-` 头校验、poppler 抽页为图片附件。
3. **Read Jupyter**：`.ipynb` → `<cell id="...">` 文本 + 输出；大输出省略；图片输出转附件。
4. **NotebookEdit**：`replace` / `insert` / `delete`，读门禁 + mtime 比对，写回走 `kiana-json::stringify_pretty(_, 1)`。
5. **LSP**：`lsp` 工具（9 操作）+ 新 crate `kiana-lsp`（JSON-RPC over child stdio）。
6. **Glob/LS 语义**：`find` 默认按 mtime 倒序、`tools.find.sort` 可切 `path`；`ls` 条目上限可配。
7. **apply_patch 门槛**：`tools.applyPatch` 类型化（`models` / `requireRead` / `freeform` 占位），配置错误可见，不再静默回退。
8. **原生 WebFetch/WebSearch**：HTML→Markdown、`prompt` 抽取（可插拔模型）、15 分钟 LRU 缓存、10 MiB 内容上限（`web.fetch.maxContentBytes`）、手动逐跳重定向、字符集解码、`allowed_domains`/`blocked_domains`、recency 透传、API key 从配置读。
9. **域级权限规则**：`PermissionRule::Domain` + `WebFetch(domain:example.com)` 字符串语法 + 预批准主机表。

### 不做（明确排除，避免范围漂移）

- **不做 LSP 被动诊断**（编辑后 diagnostics 附件）与 format-on-edit。本 WP 只交付按需 `lsp` 工具；被动诊断留给后续 WP（依赖 WP06 hooks 与 WP15 UI）。
- **不做统计式编码嗅探**：`encoding: "auto"` 只做 BOM 嗅探（UTF-8 / UTF-16LE / UTF-16BE）+ UTF-8 合法性校验，非 UTF-8 显式配置 `tools.read.encoding`（如 `gb18030`）；引入 `chardetng` 类检测器需要新增 pin，留给后续。统计猜测会把随机二进制解成乱码，不如报错可预期。
- **不做 grep 的 output_mode/multiline/type/offset**：属于文件搜索工具面，另行排期。
- **不做 `apply_patch` freeform grammar**：需要 `kiana-ai` 受限采样链路改造。本 WP 只做门槛与配置位；`tools.applyPatch.freeform: true` 接受但暂不生效，首次读到 true 时输出一次可见诊断（见 AC11）。
- **不做 Anthropic 服务端 `web_search_20250305`**：继续用 Kiana 自有 Brave / GoogleCSE / Bing 引擎链。
- **不做 web 代码迁 crate**：本 WP 仍在 `crates/kiana-coding-agent/src/web/` 内重构（是否独立成 `kiana-web` 见开放问题 7）。
- **不做 TUI 渲染精修**：新工具 renderer 只做到「不崩、有摘要、可折叠」，精修归 WP15。
- **不改变 SSRF 模型**：三层校验（`validate_url` + `resolve_public_host` + 连接时 resolver）保持原样，任何新特性（缓存、代理、重定向、抽取）不得绕过。

### 硬约束核对（本 WP 容易踩线的五处）

- **JSON 必须走 `kiana-json`**：新增三处高危写盘点——ipynb 写回（`kiana_json::stringify_pretty(&nb, 1)`）、LSP JSON-RPC 帧（请求/响应/通知一律 `kiana_json::stringify`，不得 `serde_json::to_string`）、web 缓存条目与工具结果。只读解析可以用 `serde_json`，但必须是 workspace 已启用 `preserve_order` 的同一构建（根 `Cargo.toml:90` 的 `serde_json` features），否则 ipynb 键序会在读入时就丢。
- **单线程 `LocalSet`**：`kiana-lsp` 的 reader/writer 用 `spawn_local`；客户端类型保持 `!Send` 友好（`Rc<RefCell<...>>` 是设计使然），不引入线程池、不把现有 `!Send` 状态改造成 `Send`。
- **取消显式传递**：LSP 请求、poppler 子进程、web 抓取都接 `CancellationToken`；超时只是兜底，不替代取消语义。
- **依赖 pin 不动**：`ignore = "=0.4.33"`、`filetime = "=0.2.29"`、`encoding_rs`、`tokio-util` 均已在根 `Cargo.toml`（`:124`、`:145` 等）中 pin 好，子 crate 只需 `workspace = true` 引用，不算新增外部依赖。poppler 是外部运行时依赖（不是 crate），缺失时必须给安装提示而不是 panic。若开放问题 1/2/6 决定引入 `pdf-inspector` / `html_to_markdown_rs` / `lsp-types`，则必须走附录 A 登记 + 新 pin。
- **注释/文档任务**：本 WP 改代码，不适用 `check_comment_only_diff.py`；`cargo fmt` 只允许 `--check`，禁止改写文件。

## 现状（证据）

### Read 文本

- 描述只承诺文本 + 5 种图片、2000 行 / 50KB：`crates/kiana-tools/src/read.rs:119`（`READ_TOOL_DESCRIPTION`）。
- 参数 schema 只有 `path`/`offset`/`limit`：`crates/kiana-tools/src/read.rs:1416`；输出 schema 只有「字符串 | image 对象」：`:1432`。
- 整文件读入内存、无大小上限：`crates/kiana-tools/src/read.rs:1140`（`read_file_bytes`，注释明说「整个文件一次读入内存、没有大小上限」）。
- 输出截断常量：`crates/kiana-tools/src/truncate.rs:46-51`（2000 行 / 50 KiB / grep 单行 500 字符）。
- 解码固定 UTF-8 非 fatal：`crates/kiana-tools/src/edit_diff.rs:1620-1623`（`encoding_rs::UTF_8.decode_without_bom_handling`）；`read.rs` 文本分支共用。
- 图片分支（魔数嗅探在 `:1649-1662`，缩放与 `record_read` 记空 ranges 到 `:1735`）：`crates/kiana-tools/src/read.rs:1649-1735`。
- 读状态：`record_read` `crates/kiana-tools/src/read.rs:636`；`check_prior_read` `:797`；快照/恢复 `:562`/`:601`（压缩后先读后写门禁依赖它们）。
- 工具定义：`crates/kiana-tools/src/read.rs:1999`。

### PDF / Notebook

- 无 PDF 分支：`read.rs:119` 描述无 PDF、`:1416` 无 `pages`；`crates/kiana-tools/Cargo.toml` 无 PDF/poppler 相关依赖。
- 无 notebook 分支、无 NotebookEdit：`crates/kiana-tools/src/index.rs:136-152` 的 `ToolName` 只有 8 项、`ALL: [ToolName; 8]` 在 `:160`、`ALL_TOOL_NAMES` 在 `:216`。
- 名字映射层已预留：`crates/kiana-ai/src/api/anthropic_messages.rs:126-143`（`CLAUDE_CODE_TOOLS` 含 `NotebookEdit`/`WebFetch`/`WebSearch`）；`crates/kiana-telemetry/src/names.rs:94-96`（`notebook_edit`/`notebookedit` 归一为同一类）。

### Glob/LS 与 apply_patch

- `find` 描述与 schema：`crates/kiana-tools/src/find.rs:600`、`:607-618`；默认上限 1000：`:81-87`（`DEFAULT_LIMIT = 1000.0`）；schema 无排序参数，fd argv（`:932-1010`）无 mtime 相关项（`fd` 本身不排序，模块文档 `:3-26` 明确禁止改用 `ignore`/`globset`）。
- `ls` 描述与 500 条目上限：`crates/kiana-tools/src/ls.rs:106`、`:110-113`。
- apply_patch 门槛从原始 `tools` 值读、无类型化 schema：`crates/kiana-session/src/agent_session/builtin_tools.rs:107-113`；`edit` 槽改名：`:119-143`。
- 解析器接受 `tools.apply_patch` / `tools.applyPatch` / 直接数组：`crates/kiana-tools/src/apply_patch.rs:154-219`；匹配函数 `model_matches_pattern` 自 `:208`。
- 定义始终用 JsonSchema 受限采样，freeform 未接：`crates/kiana-tools/src/apply_patch.rs:1239-1283`。
- `should_expose_apply_patch`：`crates/kiana-tools/src/index.rs:513`；`create_all_tool_definitions_for_model`：`:561`。
- 配置面缺口：`tools` 与 `web` 都不是 `Settings` 类型化键（`crates/kiana-config/src/settings/schema.rs:878`/`:952` 只有 `defaultTools`，全文无 `tools`/`web`）；严格层顶层已知键来自 `Settings::known_keys`（`crates/kiana-config/src/settings/strict.rs:27-30` 模块文档），因此在 managed/enterprise 写 `tools.*` 会得到未知字段诊断。

### LSP

- 无 LSP 客户端、无 `lsp` 工具：`crates/kiana-tools/src/index.rs:136-152` 8 项枚举；`crates/kiana-tools/Cargo.toml` 无 LSP 依赖；`crates/kiana-coding-agent/src/ide/protocol.rs:1-26` 是 IDE 扩展 MCP 协议（HTTP JSON-RPC），不是 language server（stdio + Content-Length 帧）。

### Web

- web 只在二进制 crate：`crates/kiana-coding-agent/src/lib.rs:112`（`pub mod web`）；分层与安全边界写在 `crates/kiana-coding-agent/src/web/mod.rs:1-37`。
- 工具注册点：`crates/kiana-coding-agent/src/app.rs:240` 把 `web_tools_extension()` 推进扩展工厂；工厂 `crates/kiana-coding-agent/src/web/tools.rs:38-57`。
- `web_search` 定义（`query` + `limit` 1..20，`default_active` 取决于 API key）：`web/tools.rs:103-136`；`web_fetch` 定义（`url`/`urls`，最多 20 个，描述写「truncate to 10,000 characters」）：`:138-175`。
- key 在调用时读环境变量：`web/tools.rs:59-101`（`search_api_key_configured`）、`:234-263`（`build_search_chain`）；`WebSearchExecutor` 把 `recency` 写死为 `None`：`:177-233`。
- 抓取常量：`MAX_FETCH_CHARS = 10_000`、`MAX_FETCH_BYTES = 2 MiB`、`MAX_FETCH_URLS = 20`（`crates/kiana-coding-agent/src/web/fetch.rs:27-31`）。
- 响应体 lossy UTF-8：`web/fetch.rs:221`（`String::from_utf8_lossy`）；内容类型闸门 `:230`；`truncate_chars` `:249`；HTML→纯文本剥离器 `:262` 起（不是 Markdown）。
- 传输层：`no_proxy` 是刻意设计（`crates/kiana-coding-agent/src/web/http.rs:15` 模块文档）；默认 30s 超时 `:45-55`（`WebHttpRequest::default`，`timeout_ms` 在 `:52`）；UA `:137-143`；`MAX_REDIRECTS = 20` `:156`；手动逐跳校验 `follow_redirects` `:161-303`。
- 搜索：`Recency` 四值 `crates/kiana-coding-agent/src/web/search.rs:51`；`SearchQuery` `:64`；三引擎端点 `:394`（Brave）/`:491`（GoogleCSE）/`:581`（Bing）；引擎单测用 `ScriptedTransport` + `with_endpoint`。
- 权限：`PermissionRule` 无 Domain 变体（`crates/kiana-permissions/src/policy.rs:40` 起只有 Tool / CommandPrefix / PathPrefix / ExactCommand / CommandWildcard / ExactArgv / Approved）。

## 可抄来源

许可按各仓库根 `LICENSE*` 首行读取；`无` = 仓库根没有 LICENSE 文件。按用户指示，许可只登记，不影响采用。

| 来源路径:行号 | 许可 | 实现了什么 | 改造要点 | 落点 |
|---|---|---|---|---|
| `reference_project/ClaudeCode/src/tools/FileReadTool/FileReadTool.ts:98-118,236-240,431-436` | 无 | 设备路径黑名单、`pages` 参数、PDF 页数上限校验 | 设备黑名单只保留 Linux/macOS 生效项；页数校验放在 schema 之后、任何 IO 之前；错误文案按 Kiana 风格重写 | `crates/kiana-tools/src/read.rs` 校验阶段 |
| `.../FileReadTool/FileReadTool.ts:680-745,755-785,804-900` | 无 | 重复读 stub、行号、token 闸门、`callInner` 四分支（notebook→image→pdf→text） | 行号用紧凑 `N\t行`（`src/utils/file.ts:288-316` 的紧凑分支，参考默认是 6 位右对齐 `→`）；去重依赖 `ReadStateRegistry` 指纹；分支顺序照抄 | `crates/kiana-tools/src/read.rs` |
| `.../tools/FileReadTool/limits.ts:18-87` + `src/utils/file.ts:48-52,548-557` | 无 | `DEFAULT_MAX_OUTPUT_TOKENS = 25000`、`MAX_OUTPUT_SIZE = 0.25MB`（256 KB）、`isFileWithinReadSizeLimit` 文件大小闸门、env 覆盖 | env 改 `KIANA_FILE_READ_MAX_OUTPUT_TOKENS`；配置 `tools.read.*` 优先于 env；不引入 GrowthBook；token 数用 `ceil(utf8_bytes/4)` 近似并在文档注明 | `crates/kiana-tools/src/read.rs` + config |
| `.../utils/pdf.ts:34-272` | 无 | `readPDF`、`pdfinfo` 取页数、`pdftoppm` 抽页、poppler 缺失可执行提示 | 用 `tokio::process::Command` 调外部 poppler；带超时与 `CancellationToken`；不把 PDF 全量读进内存；缺 binary 时返回安装提示而非 panic | 新 `crates/kiana-tools/src/pdf.rs` |
| `.../utils/pdfUtils.ts:16-50` | 无 | `parsePDFPageRange`（`"5"`/`"1-10"`/`"3-"`，非法返回 null） | 返回 `Option<PageRange>` 而非 null；逐字节对齐 open-ended 语义（`"3-"` → 到末页） | `crates/kiana-tools/src/pdf.rs` |
| `.../constants/apiLimits.ts:66-83` | 无 | 3 MB 抽取阈值、20 页/次、10 页强制分页阈值 | 变成 `tools.read.pdf.{maxPages,inlinePages,extractThresholdBytes}` 默认值 | config + `read.rs` |
| `.../utils/notebook.ts:20-224` | 无 | ipynb 单元格渲染、`LARGE_OUTPUT_THRESHOLD = 10000` 省略、图片输出、`parseCellId` | 解析用 `serde_json`（只读；必须走 workspace 的 `preserve_order` 构建以保住键序），输出/写回用 `kiana-json`；`<cell id="...">` 文本；图片走既有 image 附件；省略提示里的命令改成 Kiana 实际可用的 bash 写法 | 新 `crates/kiana-tools/src/notebook.rs` |
| `.../tools/NotebookEditTool/NotebookEditTool.ts:30-58,176-300,418-433` | 无 | 三种 `edit_mode`（schema 在 30-58、校验在 176-300）、读门禁 + mtime、cell 解析、写回 `jsonStringify(nb, null, 1)`（`IPYNB_INDENT = 1` 在 429） | 写回必须 `kiana-json::stringify_pretty(&nb, 1)`（硬约束 3）；mtime 比对复用 `ReadStateRegistry`；replace 清 outputs/execution_count；写回后把 post-write mtime 写回 read state（参考 433-440 的注释，否则读后编辑再读会误判 unchanged） | `crates/kiana-tools/src/notebook_edit.rs` |
| `.../tools/LSPTool/LSPTool.ts:53,137-360` + `tools/LSPTool/schemas.ts:5-200` + `tools/LSPTool/formatters.ts` | 无 | 9 操作 schema、10 MB 文件上限、didOpen 前置、call hierarchy 两步、gitignore 过滤 | 工具层只做 schema/参数校验与结果格式化；协议在 `kiana-lsp`；结果 JSON 走 kiana-json 稳定键序 | `crates/kiana-tools/src/lsp.rs` + 新 crate `kiana-lsp` |
| `.../services/lsp/LSPServerManager.ts`、`LSPClient.ts`、`LSPServerInstance.ts`（含 `passiveFeedback.ts` 的 severity 映射） | 无 | 初始化状态机、进程生命周期、请求路由、超时、severity 映射 | 用 `tokio::process` + Content-Length 帧；状态机收敛为 `Uninitialized→Starting→Ready→Failed`；取消用 `CancellationToken`；被动诊断不实现，只复用 severity 映射 | `crates/kiana-lsp/src/{manager,client}.rs` |
| `reference_project/qwen-code/packages/core/src/lsp/LspConnectionFactory.ts:1-477` | Apache-2.0 | JSON-RPC 帧解析、pending map、超时定时器、stderr 尾部保留、`-32601` 与失败区分 | 直接移植为 Rust：`BufReader` 逐字节读头；stderr 只保留尾部 8 KiB；`-32601`（方法未实现）单独归类 | `crates/kiana-lsp/src/jsonrpc.rs` |
| `reference_project/qwen-code/packages/core/src/lsp/LspConfigLoader.ts:1-522` + `constants.ts` | Apache-2.0 | 按扩展名选 server、root marker 向上查找、初始化参数合并 | 配置来自 `tools.lsp.servers`，不做插件发现；root 从 cwd 向上找 marker；默认超时常量改 Kiana 命名 | `crates/kiana-lsp/src/config.rs` |
| `reference_project/qwen-code/packages/core/src/lsp/LspResponseNormalizer.ts:1-925` | Apache-2.0 | Location / Hover / Symbol / CallHierarchy 归一化 | 只移植本 WP 用到的 6 种结果形状；输出经 kiana-json | `crates/kiana-lsp/src/normalize.rs` |
| `.../ClaudeCode/src/utils/glob.ts:92-112,118-124` + `tools/GlobTool/GlobTool.ts:157-198` | 无 | ripgrep `--sort=modified`（**oldest first**）与 limit/truncated 提示 | 参考实现是旧→新，Kiana 要新→旧必须反转；Kiana 的 `find` 用 fd 输出后逐个 `stat` 排序（fd 本身不排序，且 find.rs 模块文档禁止用 `ignore`/`globset`）；mtime 模式必须去掉 fd 的 `--max-results`（原逻辑先截断后排序会丢最新文件），并加 `maxScanEntries` 兜底；`tools.find.sort` 默认 `mtime`，mtime 相同按路径字典序做稳定 tiebreak；limit 默认保持 1000（Kiana 自有契约，不照抄 100） | `crates/kiana-tools/src/find.rs` |
| `.../ClaudeCode/src/tools/WebFetchTool/utils.ts:63-135,139-320,440-447` | 无 | 15 分钟 / 50 MB LRU 缓存、URL 长度 2000、10 MiB 内容上限（`MAX_HTTP_CONTENT_LENGTH` 112）、60s 超时、`MAX_MARKDOWN_LENGTH = 100_000`（128）、手动重定向、同主机判定、二进制落盘（`persistBinaryContent` 440-447） | 缓存键做 URL 归一（http→https 升级）；重定向并入 `web/http.rs` 的 `follow_redirects`；保留 Kiana 三层 SSRF，缓存只存通过校验的响应；Markdown 截断复用 `truncate_chars`，上限做成 `web.fetch.maxMarkdownChars` 默认 100000；内容上限做成 `web.fetch.maxContentBytes` 默认 10 MiB（现状 2 MiB 上移，AC16 断言）；二进制落盘复用同一临时目录策略 | `crates/kiana-coding-agent/src/web/{cache,http,fetch,tools}.rs` |
| `.../ClaudeCode/src/tools/WebFetchTool/WebFetchTool.ts:50-180,208-298` + `preapproved.ts:14-166` + `utils/settings/toolValidationConfig.ts:56-85` + `utils.ts:484-540` + `prompt.ts:24-46` | 无 | 域规则内容 `domain:<hostname>`、`domain:` 前缀/scheme 拒绝/通配符校验、预批准主机、跨主机重定向提示结果、prompt 抽取（`applyPromptToMarkdown` + `makeSecondaryModelPrompt`，125 字符引用上限写在提示词 31 行） | 预批准表保留但移入配置默认值；`domain:` 接入 WP04 的 `PermissionRule::Domain`；抽取通过 `ExtractionModel` trait 注入；125 字符只是提示词约束，客户端校验为 Kiana 自写（见 AC18） | `web/{rules,tools}.rs` |
| `.../ClaudeCode/src/tools/WebSearchTool/WebSearchTool.ts:25-82,235-260` | 无 | `allowed_domains` / `blocked_domains`、互斥校验、`max_uses: 8` | Kiana 走自有引擎链：域过滤在 `normalize_item` 之后做后缀匹配；`max_uses` 做成 per-turn 计数（在 turn 边界清零） | `web/search.rs` |
| `reference_project/opencode/packages/core/src/tool/html-markdown.ts:1-651` | MIT | 完整 HTML→Markdown 规则（block/inline/表格/代码/链接/省略标签）、`MAX_MARKDOWN_BYTES = 5 * 1024 * 1024` | 用 Rust 手写 tokenizer 照此实现；不引入 htmlparser2；**注意** `kiana_core::html::decode_html_entity` 只认 `amp/lt/gt/quot/apos` 5 个命名实体 + 数字实体（`crates/kiana-core/src/html.rs:175-230`），不是完整实体表，`markdown.rs` 必须自带参考实现用到的命名实体表；输出接 `truncate_chars` | 新 `crates/kiana-coding-agent/src/web/markdown.rs` |
| `reference_project/opencode/packages/core/src/tool/plugin/webfetch.ts:15-52,53-214` | MIT | 按目标格式协商 `Accept` 头（40-52）、format 枚举、30s 默认 / 120s 上限（15-16）、Cloudflare challenge 识别（60） | 只取 Accept 协商、超时上下限与 challenge 识别；不引入 effect 框架 | `web/http.rs` |
| `reference_project/gemini-cli/packages/core/src/tools/web-fetch.ts:37-95,139-260,274-385` | Apache-2.0 | 主机级限速（60s / 10 次，50-52）、私网 IP 检查（`isBlockedHost` 274-310）、URL 过滤（`filterAndValidateUrls` 363-385）、重试与截断告警 | 限速做成可选 `web.fetch.rateLimit`；私网检查与 Kiana `ssrf` 重合，只补主机级配额；注意其 `URL_FETCH_TIMEOUT_MS = 10000`、`MAX_CONTENT_LENGTH = 250000` 与 Kiana 现有 30s / 2 MiB 不同，不照抄数值 | `web/fetch.rs` |
| `reference_project/codex/codex-rs/file-search/src/lib.rs:1-674` | Apache-2.0 | 纯 Rust 遍历 + `ignore::WalkBuilder`（7、440）+ nucleo 模糊匹配（200）+ `run`（309） | 仅作为「fd 不可用时的回退」参考；本 WP 不实现，登记为后续可选（若启用需附录 A；`ignore` 已在 workspace pin） | —（不落地） |
| `reference_project/oh-my-pi/crates/edit/src/notebook.rs:1-623` | MIT | **Rust** notebook 编解码：可编辑投影、`serialize_edited_notebook_text`（325-339）、`stringify_indent1`（482）输出与 `JSON.stringify(nb, null, 1)` 逐字节一致；golden 在 `crates/edit/tests/fixtures/notebooks/` | 直接抄序列化与缩进逻辑（Rust 类型可照搬）；它用 `serde_json` 解析，Kiana 改为 `kiana_json::Value` 以保证键序；它的可编辑投影是 `# %% [type] cell:N` 文本，本 WP 的 NotebookEdit 走 JSON cell 编辑，不采用该投影 | `crates/kiana-tools/src/notebook{,_edit}.rs` |
| `reference_project/oh-my-pi/crates/natives/src/pdf.rs:1-165` | MIT | **Rust** PDF→Markdown，基于 `pdf-inspector` crate（页数、OCR 需求标记、编码问题标记） | 只作为开放问题 1 的「纯 Rust 抽取」备选；不能栅格化页图，仍需 poppler 或渲染器；引入需附录 A | 新 `crates/kiana-tools/src/pdf.rs`（仅当选择该路线） |
| `reference_project/oh-my-pi/crates/natives/src/html.rs:1-70` | MIT | **Rust** HTML→Markdown，基于 `html_to_markdown_rs`（clean/skip images/hidden content 选项） | 开放问题 6 的「引 crate」备选；若用手写 tokenizer 则不落地 | `web/markdown.rs`（仅当选择该路线） |

## 验收条件

编号规则 `WP16-ACnn`。每条都给出场景、可执行验证命令、机器可判读的通过判据。所有新增测试文件放在对应 crate 的 `tests/` 下；快照用 insta，待审文件是 `*.snap.new`，`*.snap` 需提交。

### Read 文本

**WP16-AC01 行号输出**
- 场景：文件内容 `alpha\nbeta\ngamma\n`。`read(path)` → 逐行 `1\talpha`、`2\tbeta`、`3\tgamma`（紧凑 `N\t` 格式，来自 `utils/file.ts:288-316` 的 `isCompactLinePrefixEnabled()` 分支；Kiana 固定采用紧凑格式）。`read(path, offset=2, limit=1)` → 恰为 `2\tbeta`。`tools.read.lineNumbers=false` → 无前缀，与旧输出逐字节一致。
- 验证：`cargo nextest run -p kiana-tools -E 'test(read_line_numbers)'`；测试 `crates/kiana-tools/tests/read_text.rs::read_line_numbers`；快照 `crates/kiana-tools/tests/snapshots/read_text__read_line_numbers.snap`。
- 判据：exit 0；快照字节相等；关闭开关的用例与 `crates/kiana-tools/tests/read.rs` 现有断言一致（旧行为不变）。

**WP16-AC02 文件大小与输出上限**
- 场景：`maxFileBytes` 默认 262144。262144 字节文件可读；262145 字节 → 错误，消息含实际大小与上限（`File content (262145 bytes) exceeds maximum of 262144 bytes` 一类），且不返回部分内容。`tools.read.maxOutputBytes` 默认保持现状 51200（即 `truncate.rs:48` 的 `DEFAULT_MAX_BYTES`，避免改变既有输出），设为 1024 时输出按字节截断并带 `[... truncated ...]` 说明。`tools.read.maxOutputTokens` 默认 25000，按 `ceil(bytes/4)` 近似拦截。
- 验证：`cargo nextest run -p kiana-tools -E 'test(read_size_limits)'`；测试 `crates/kiana-tools/tests/read_text.rs::read_size_limits`。
- 判据：exit 0；边界 262144 成功 / 262145 失败的断言同时存在；错误分支 `structuredContent` 为 `null` 且 `isError = true`。

**WP16-AC03 二进制与编码**
- 场景：含 NUL 且非法 UTF-8 的文件 → 明确二进制错误（不返回替换字符）。扩展名为 `.png` 但内容是文本 → 不被当图片（仍走文本分支）。UTF-16LE（带 BOM）在 `tools.read.encoding = "auto"` 下正确解码；UTF-8 无 BOM 原样通过；GB18030 文件在 `encoding = "gb18030"` 下解出正确中文，而在 `auto` 下（非法 UTF-8、无 BOM）→ 明确解码错误并提示用 `tools.read.encoding` 指定编码，不输出 U+FFFD 替换字符；`encoding: "bogus"` → 一次性配置诊断 + 回退 UTF-8。
- 验证：`cargo nextest run -p kiana-tools -E 'test(read_binary_and_encoding)'`；测试 `crates/kiana-tools/tests/read_text.rs::read_binary_and_encoding`。
- 判据：exit 0；二进制错误消息含 `binary` 字样；UTF-16LE / UTF-8 / GB18030 三个显式路径断言字符串相等；auto 下非法 UTF-8 断言错误码 `invalid_utf8` 且输出不含 `\u{FFFD}`；非法编码用例断言诊断计数为 1 且不 panic。

**WP16-AC04 重复读占位符**
- 场景：同路径、同 `offset/limit`、文件指纹未变 → 第二次读取返回单行 `File unchanged since last read. ...`（文案抄 `tools/FileReadTool/prompt.ts:7-8`）。文件 mtime/内容变化后 → 返回完整内容。`tools.read.unchangedStub=false` → 关闭该行为。
- 验证：`cargo nextest run -p kiana-tools -E 'test(read_unchanged_stub)'`；测试 `crates/kiana-tools/tests/read_text.rs::read_unchanged_stub`。
- 判据：exit 0；stub 分支输出字节等于常量；内容变化用例输出完整原文。

### PDF

**WP16-AC05 `pages` 解析与上限**
- 场景：`pages: "1-2"` → 两张页图附件；`pages: "3-"` → 从第 3 页到末页；`pages: "1-30"`（20 页上限）→ 错误 `Page range "1-30" exceeds maximum of 20 pages`；`pages: "abc"` / `"0-2"` / `"5-3"` → 明确非法范围错误；`pages` 出现在非 PDF 文件上 → 报错说明只适用于 PDF。
- 验证：`cargo nextest run -p kiana-tools -E 'test(read_pdf_pages)'`；测试 `crates/kiana-tools/tests/read_pdf.rs::read_pdf_pages`；页图断言用 fixture PDF（仓库内生成的最小 PDF，不超过 4 页）。
- 判据：exit 0；每个错误分支断言具体文案片段；成功分支断言附件数量与 `mimeType`。

**WP16-AC06 PDF 头校验、缺 poppler、强制分页**
- 场景：`.pdf` 扩展名但内容不以 `%PDF-` 开头 → 错误 `not a valid PDF`。11 页 PDF 不带 `pages` → 错误要求提供 `pages`（阈值 10，来自 `apiLimits.ts:83`）。`PATH` 中没有 `pdftoppm` 时读取 PDF → 错误包含可执行的安装提示（apt/brew 两种），不是 panic 或空结果。
- 验证：`cargo nextest run -p kiana-tools -E 'test(read_pdf_guards)'`；测试 `crates/kiana-tools/tests/read_pdf.rs::read_pdf_guards`（用 `PATH` 注入空目录模拟缺 poppler；11 页 fixture 在测试内生成最小 PDF，不提交二进制）。
- 判据：exit 0；三个错误分支各自命中；缺 poppler 的测试不依赖宿主是否装了 poppler（显式覆盖 PATH）。

### Notebook

**WP16-AC07 ipynb 读取**
- 场景：3 个 cell（markdown / code 带 stream 输出 / code 带 error 输出）→ 输出含 `<cell id="cell-0">`、非 code cell 带 `<cell_type>markdown</cell_type>`、code cell 带 `<language>...</language>`（仅当语言不是 python）；error 输出渲染为 `ename: evalue\n traceback`。单 cell 输出超过 10000 字符 → 被替换为省略提示，提示里包含 `jq '.cells[<index>].outputs'`。`image/png` 输出 → 图片附件。
- 验证：`cargo nextest run -p kiana-tools -E 'test(read_notebook)'`；测试 `crates/kiana-tools/tests/read_notebook.rs::read_notebook`；快照 `read_notebook__rendering.snap`。
- 判据：exit 0；快照字节相等；省略分支断言原输出不在结果中；图片附件数量为 1。

### NotebookEdit 与工具注册

**WP16-AC08 NotebookEdit 三模式**
- 场景：replace 一个 code cell → `outputs` 清空、`execution_count` 为 `null`；insert（必须带 `cell_type`）→ 新 cell 插到指定 `cell_id` 之后；delete → 移除该 cell；`cell_id` 不存在但形如 `cell-N` → 回退按索引解析。写回字节满足：缩进恰 1 空格、键序保持输入顺序、无多余空行。负例：非 `.ipynb` 路径 → 错误；`edit_mode` 非三值 → 错误；insert 缺 `cell_type` → 错误；编辑前未 Read → 先读后写错误；读后文件被外部修改（mtime 变化）→ 拒绝并提示重读。
- 验证：`cargo nextest run -p kiana-tools -E 'test(notebook_edit)'`；测试 `crates/kiana-tools/tests/notebook_edit.rs`；golden `crates/kiana-tools/tests/fixtures/notebook_edit/after_replace.ipynb`，断言 `std::fs::read` 字节相等。
- 判据：exit 0；5 个负例各自命中具体错误码/文案；golden 字节相等；`serde_json` 未直接参与写盘（用 `kiana_json::stringify_pretty`，代码审查 + `grep -n "serde_json::to_string" crates/kiana-tools/src/notebook_edit.rs` 为空）。

**WP16-AC09 工具名与默认工具集兼容**
- 场景：`ToolName` 增加 `NotebookEdit` 与 `Lsp`，枚举变 10 项，`ALL: [ToolName; 10]` 与 `ALL_TOOL_NAMES: [ToolName; 10]` 同步（`index.rs:136-152`/`:160`/`:216`），顺序在末尾追加，模型可见名为 `notebook_edit` / `lsp`。`notebook_edit` 默认激活；`lsp` 默认不激活（依赖用户配置 `tools.lsp.servers`，未配置时即使激活也只返回 `server not found`），需显式 `--tools lsp` 或写进 `defaultTools` 才可见。未配置 `defaultTools` 时默认工具集新增 `notebook_edit`（若开放问题 3 决定默认关闭，则该断言反过来）。显式配置 `defaultTools: ["read","bash","edit","write","grep","find","ls"]` 的用户 → 工具集与升级前逐字节一致（不凭空多出 notebook_edit）。
- 验证：`cargo nextest run -p kiana-tools -E 'test(tool_name_registry)'` 与 `cargo nextest run -p kiana-session -E 'test(notebook_edit_not_added_for_explicit_default_tools)'`；新增 session 用例放 `crates/kiana-session/tests/default_tools_setting.rs`；golden 更新 `crates/kiana-tools/tests/tool_definitions_golden.rs`（fixture `tests/fixtures/tool-definitions.golden.json`）。
- 判据：exit 0；`all_tool_names_preserve_ts_order`（`index.rs:642`）已按 10 项新顺序更新且注释说明差异；显式名单用例的工具名向量严格相等（断言 `notebook_edit`/`lsp` 均不在其中）。

### find / LS

**WP16-AC10 排序与上限**
- 场景：三个文件 mtime 依次为旧→新，且其中两个 mtime 相同。`find(pattern)` 默认 → 新到旧（参考 `glob.ts:104` 的 `--sort=modified` 是旧→新，Kiana 反转）；mtime 相同按路径字典序 tiebreak；**排序必须先于 limit 截断**：`sort=mtime` 时不得把 `--max-results <limit>` 原样交给 fd（现状 `find.rs:970-972`，fd 会先截断导致最新的文件可能不在候选集里），改为收齐 fd 输出后 stat 排序再截断；为防超大目录，加 `tools.find.maxScanEntries`（默认 10000）兜底，超限时按路径序取前 limit 并输出一条诊断。`sort=path` 可继续用 fd 的 `--max-results`。`tools.find.sort="path"` → 纯字典序；`limit=2` → 2 条且提示 `Use limit=... for more`；`sort: "bogus"` → 一次性配置诊断 + 回退 mtime。`tools.ls.maxEntries=3` 时列 5 个条目 → 3 条 + 上限提示；工具参数 `limit` 仍然优先于配置默认值。自定义 `find` operations（非 fd 分支）同样应用排序。
- 验证：`cargo nextest run -p kiana-tools -E 'test(find_sort)'` 与 `-E 'test(ls_max_entries)'`；测试 `crates/kiana-tools/tests/find_sort.rs`、`crates/kiana-tools/tests/ls_max_entries.rs`（mtime 用 `filetime` 固定；`filetime = { workspace = true }` 需加入 `crates/kiana-tools/Cargo.toml` 的 `[dev-dependencies]`，它已在根 `Cargo.toml:145` pin 好，不算新增外部依赖）。
- 判据：exit 0；两次运行输出顺序稳定（同一进程内跑两遍字节相等）；诊断计数为 1；`sort=mtime` 时 fd argv 不含 `--max-results`（单测断言，需同步更新 `find.rs` 现有 argv 断言），`sort=path` 时仍含。

### apply_patch 门槛

**WP16-AC11 `tools.applyPatch` 类型化**
- 场景：`{"tools":{"applyPatch":{"models":["GPT-5*"],"requireRead":true,"freeform":true}}}` → 模型 `gpt-5.2` 命中（大小写不敏感、通配）；`requireRead: true` 时对未读文件调用 apply_patch → 先读后写错误，读到之后再调用成功；`freeform: true` 产生且仅产生一条「尚未生效」诊断。负例：`models` 写成字符串 → 配置诊断（不静默变空）；`models: []` → 不暴露 apply_patch（`edit` 槽保持）。兼容：旧的原始键 `tools.apply_patch.models` 与直接数组形式仍生效。
- 验证：`cargo nextest run -p kiana-tools -E 'test(apply_patch_settings)'` 与 `-E 'test(apply_patch_gate)'`；测试 `crates/kiana-tools/tests/apply_patch_gate.rs`；配置 schema 用例放 `crates/kiana-config/tests/settings_tools_schema.rs`。
- 判据：exit 0；三种拼写各有一个通过用例；诊断计数与文案断言；`edit`/`apply_patch` 不会同时出现（工具名集合断言）。

### LSP

**WP16-AC12 JSON-RPC 客户端**
- 场景：用仓库内脚本化 fake server 验证：initialize → initialized 握手；首个请求前必发 `textDocument/didOpen`；请求 id 与响应正确配对；`$/cancelRequest` 在取消时发出；server 进程被 `kill -9` → 工具返回结构化错误且不挂死；server 不回包 → 到超时返回超时错误（默认请求超时 15s、启动 10s、关闭 5s，抄 `qwen-code/packages/core/src/lsp/constants.ts:14-22`；测试注入 100ms）。
- fake server 落地方式（必须可编译、可通信）：`crates/kiana-lsp/tests/lsp_rpc.rs` 里 `mod support;` 引入 `crates/kiana-lsp/tests/support/mod.rs`，后者 `pub mod fake_lsp;` 指向 `crates/kiana-lsp/tests/support/fake_lsp.rs`；同一测试二进制提供 `#[test] fn fake_lsp_server_entry()`，仅当环境变量 `KIANA_FAKE_LSP_SCENARIO` 存在时进入服务器循环；client 用 `std::env::current_exe()` + `--exact fake_lsp_server_entry` + 环境变量 spawn 它。注意两点：libtest 会在测试开始前向 stdout 打印 `running 1 test`，因此 client 的帧解析必须按 `LspConnectionFactory.ts:181-200` 的做法用 `\r\n\r\n` 定位 header、正则取 `Content-Length`，容忍 header 前的杂行；fake server 自己写帧必须用 `std::io::stdout().lock().write_all`（直接写 fd），不能用 `println!`（会被 libtest 输出捕获吞掉）。不要用 `tests/fixtures/*.rs`（不会被编译），也不要新增随产品发布的 `[[bin]]`。
- 验证：`cargo nextest run -p kiana-lsp -E 'test(lsp_rpc)'`；另跑 `cargo nextest run -p kiana-lsp -E 'test(fake_lsp_server_entry)'` 必须直接通过（不能用 `#[ignore]`，否则自 spawn 的 `--exact` 不会执行它；用 `KIANA_FAKE_LSP_SCENARIO` 环境变量守卫，未设置时立即返回）。
- 判据：exit 0；六个场景各有独立测试名；进程无泄漏（测试结束断言 child 已退出，`try_wait()` 返回 `Some`）。

**WP16-AC13 `lsp` 工具**
- 场景：工具 schema 是 `operation` 判别联合，覆盖 9 操作：`goToDefinition`、`findReferences`、`hover`、`documentSymbol`、`workspaceSymbol`、`goToImplementation`、`prepareCallHierarchy`、`incomingCalls`、`outgoingCalls`。文件 >10 MB（`MAX_LSP_FILE_SIZE_BYTES = 10_000_000`，LSPTool.ts:53）→ 在任何 LSP 请求前报错。结果中被 gitignore 的路径被过滤（用 `ignore` crate，已在根 `Cargo.toml:124` pin；测试用 tempdir + `.gitignore` + `git init` 的 fixture）。配置的 server 可执行文件不存在 → 结构化 `server not found` 错误（含命令名），不是 panic。`workspaceSymbol` 缺 `query` → 参数错误。
- 验证：`cargo nextest run -p kiana-tools -E 'test(lsp_tool)'`；集成测试 `crates/kiana-lsp/tests/rust_analyzer.rs` 用 `#[ignore]` + `KIANA_LSP_E2E=1` 门控，手动跑 `KIANA_LSP_E2E=1 cargo nextest run -p kiana-lsp --run-ignored ignored-only -E 'test(rust_analyzer)'`（nextest 的 `--run-ignored` 必须带值，取值 `ignored-only`/`all`，不能裸用）。
- 判据：单测 exit 0（不依赖真 server）；9 个 operation 各有一条 schema 快照；10 MB 用例断言未发出任何 LSP 消息（fake server 计数为 0）；手动 e2e 在装有 rust-analyzer 的机器上 `goToDefinition` 返回含 `src/` 与行号的 Location。

**WP16-AC14 取消与并发**
- 场景：同一文件并发两次 `hover` → 两个请求 id 同时挂起，fake server 乱序回包 → 两个调用各拿自己的结果。`CancellationToken` 在请求中途取消 → 工具返回 `cancelled`，不等待 server。
- 验证：`cargo nextest run -p kiana-lsp -E 'test(cancel)'` 与 `-E 'test(concurrent_requests)'`；两个用例放 `crates/kiana-lsp/tests/lsp_rpc.rs`（复用 AC12 的 `tests/support/fake_lsp.rs` 与乱序回包场景）。
- 判据：exit 0；取消用例在 200ms 内返回；结果不串包。

### WebFetch

**WP16-AC15 HTML→Markdown**
- 场景：fixture HTML（h1/h2、段落、链接、有序/无序列表、`pre code`、表格、`script`/`style`）→ 输出 Markdown golden；`script`/`style` 内容不出现；`&amp;`、`&nbsp;`、`&copy;` 等实体解码正确（至少覆盖非 5 个内置实体的命名实体，例如 `&copy;` → `©`）；超过 `web.fetch.maxMarkdownChars`（默认 100000，对应 Claude Code `MAX_MARKDOWN_LENGTH`，`utils.ts:128`）时用 `truncate_chars` 截断并保留提示。实现上把现状 `MAX_FETCH_CHARS`（`fetch.rs:27`，10_000）改为 100_000 并作为该配置键的默认值；`fetch.rs:539-550` 的既有截断测试以该常量构造输入，改默认后仍应通过。
- 验证：`cargo nextest run -p kiana-coding-agent -E 'test(html_to_markdown)'`；测试 `crates/kiana-coding-agent/src/web/markdown.rs` 内联单测 + golden `crates/kiana-coding-agent/tests/fixtures/web/example.md`。
- 判据：exit 0；golden 字节相等；断言 `"<script"` 不在输出中；`&copy;` 断言输出含 `©`（这条能抓住只复用 `decode_html_entity` 5 实体的实现缺陷）。

**WP16-AC16 重定向、内容类型、字符集、超时**
- 场景：跨主机 302 → 返回 `REDIRECT DETECTED` 结果（含原 URL、新 URL、状态码），不自动跟随；同主机 301 → 跟随，最多 `MAX_REDIRECTS` 次；重定向到非 http(s) → 拒绝。`Content-Type: application/octet-stream` 且超过 `web.fetch.maxContentBytes`（默认 10485760 = 10 MiB，替代现状 `fetch.rs:28` 的 2 MiB 常量）→ 拒绝；3 MiB 的 `text/html` → 正常读取（证明上限已提升）；`text/html; charset=Shift_JIS` → 用 `encoding_rs` 正确解码。传输层超时 → 返回超时错误（`WebTransportError::Timeout`），不重试到用户取消。
- 验证：`cargo nextest run -p kiana-coding-agent -E 'test(web_redirects)'`、`-E 'test(web_charset)'`、`-E 'test(web_timeout)'`；**不要引用 `search.rs` 里 `#[cfg(test)] mod tests` 内的私有 `ScriptedTransport`**（跨模块不可见）。复用 `web/fetch.rs:373` 已有的 `CannedTransport`，或新增 `crates/kiana-coding-agent/src/web/test_support.rs`（`#[cfg(test)] pub(crate) mod test_support;`）放通用脚本化 `WebTransport`，供 fetch/http/cache 单测共用；不访问网络。
- 判据：exit 0；跨主机用例断言 transport 只收到 1 次请求；超限用例断言错误含 10485760；3 MiB 用例断言 `is_error = false`（2 MiB 以上被接受）；字符集用例断言解码后的日文串相等；超时用例注入 50ms 上限并在 1s 内返回 `Timeout`。

**WP16-AC17 缓存**
- 场景：同 URL 两次抓取（TTL 内）→ transport 只被调用 1 次；`http://` 与 `https://` 视为同一键（升级后命中）；TTL 过期 → 第二次真实请求；缓存总量超过上限 → LRU 淘汰最旧；SSRF 被拒的 URL → 不入缓存，第二次仍然失败且 transport 调用 0 次。缓存是进程内内存态（不落盘），进程重启后为空（明确不做持久化，因此无迁移/回滚负担）。
- 验证：`cargo nextest run -p kiana-coding-agent -E 'test(web_fetch_cache)'`；测试 `crates/kiana-coding-agent/src/web/cache.rs`，注入同上 AC16 的 `CannedTransport` / `test_support`。
- 判据：exit 0；计数断言精确；LRU 用例断言被淘汰键不存在；TTL 用注入时钟（不 `sleep` 15 分钟），测试总时长 < 2s。

**WP16-AC18 prompt 抽取与二进制落盘**
- 场景：抓到的 Markdown 大于阈值且配置了 `ExtractionModel` → 抽取被调用一次，返回结果来自模型而不是原文；返回中引用的原文片段若超过 125 字符 → 做 Kiana 自写的确定性后置校验（参考实现只把「125 字符」写进提示词 `prompt.ts:31`，没有客户端校验）：重试抽取一次，仍超限则拒绝该引用并保留模型摘要。**抽取模型报错/超时 → 回退到截断 Markdown + 一条可见诊断，不允许整个 web_fetch 失败**。未配置抽取模型 → 直接返回截断后的 Markdown 并在结果尾注明未抽取。PDF 等二进制 → 落盘到临时目录并以 mime 推断扩展名，结果追加「also saved to <path>」。
- 前置改造（否则无法测试）：`WebFetchExecutor` 当前在 `web/tools.rs:268+` 里硬编码 `FetchOptions::new(Arc::new(ReqwestWebTransport::new()))`。必须引入 `WebToolRuntime { transport: Arc<dyn WebTransport>, extraction: Option<Arc<dyn ExtractionModel>> }`，由 `app.rs:240` 构造默认实例，测试注入 fake；执行器只依赖 trait 对象。
- 验证：`cargo nextest run -p kiana-coding-agent -E 'test(web_fetch_extraction)'`；测试 `crates/kiana-coding-agent/src/web/tools.rs` 内联单测，注入 fake `ExtractionModel` + fake `WebTransport`。
- 判据：exit 0；抽取调用计数为 1；引用超限分支有独立断言；模型失败分支断言返回 200 字符以内的截断正文 + 诊断码；落盘文件存在且字节等于 fixture。

### WebSearch

**WP16-AC19 域过滤与用量**
- 场景：`allowed_domains: ["example.com"]` → 结果只保留该域及其子域（大小写不敏感，按标签边界匹配，`badexample.com` 不命中）；`blocked_domains` 反之；两者同时出现 → 参数错误。单轮第 9 次 `web_search` → 错误（`max_uses = 8`）；**turn 边界后计数清零**，第 9 次在新 turn 恢复正常。`recency: "week"` → Brave 查询串带 `freshness=pw`、GoogleCSE 带 `dateRestrict=w1`、Bing 带对应新鲜度参数（golden 查询串快照）。
- 验证：`cargo nextest run -p kiana-coding-agent -E 'test(web_search_filters)'` 与 `-E 'test(web_search_recency)'`；用 AC16 建立的 `CannedTransport` / `test_support` 捕获请求 URL（不要引用 `search.rs` 内私有 `ScriptedTransport`）。
- 判据：exit 0；查询串快照字节相等；互斥错误文案固定；第 9 次错误码与 turn 重置各有独立断言。

**WP16-AC20 key 来源与默认激活**
- 场景：`web.search.braveApiKey` 等配置键优先于环境变量；两者都无 → `web_search` 不默认激活（与现状一致）；配置了 key → 默认激活。引擎链的单引擎 3 次退避与整链重试保持不变（既有测试全绿）。
- 验证：`cargo nextest run -p kiana-coding-agent -E 'test(web_search_keys)'`；测试放 `crates/kiana-coding-agent/src/web/tools.rs` 的 `#[cfg(test)] mod tests`（可访问 `search_api_key_configured` / `build_search_chain`）；既有 `search.rs` 单测不得改动断言。
- 判据：exit 0；`default_active` 断言为 `Some(true)`/`Some(false)`；既有重试测试无 diff。

### 域级权限

**WP16-AC21 `domain:` 规则**
- 场景：结构化规则 `{"tool":"web_fetch","domain":"example.com"}` 的 allow / deny / ask 均生效；deny 优先于 allow；字符串语法 `WebFetch(domain:example.com)` 解析成同一结构；通配符 `WebFetch(domain:*.example.com)` 命中 `a.example.com`，不命中 `example.com` 本身与 `badexample.com`（标签边界）；空域、带 scheme 或路径的域 → 规则解析失败且 fail-closed（该次调用被拒绝并产生诊断）。`web_fetch` 的权限检查以 `domain:<hostname>` 作为规则内容；预批准主机跳过 ask。
- 验证：`cargo nextest run -p kiana-permissions -E 'test(domain_rule)'`（测试 `crates/kiana-permissions/tests/domain_rule.rs`）与 `cargo nextest run -p kiana-coding-agent -E 'test(web_fetch_permission_content)'`（测试放 `crates/kiana-coding-agent/src/web/rules.rs` 内联单测）。
- 判据：exit 0；四个决策（allow/deny/ask/default-ask）各一条断言；非法规则断言诊断 + 拒绝；预批准表用例不发起 ask。

### 兼容与总门禁

**WP16-AC22 旧配置/旧会话兼容 + DoD**
- 场景：不含 `tools`/`web` 键的旧 settings（user/project/local/managed 各一份 fixture）加载后诊断数为 0，解析出的生效值与升级前一致；旧 `tools.apply_patch` 原始键仍生效；旧会话 transcript 重放后工具输出与旧快照一致（新增工具不改变历史消息解析）。
- 验证：
  - `cargo nextest run -p kiana-config -E 'test(settings_compat)'`
  - `cargo check -p kiana-lsp && cargo metadata --no-deps --format-version 1 | grep -q '"name":"kiana-lsp"'`（证明新 crate 已进 `members`；未登记时 `-p kiana-lsp` 会直接失败）
  - `cargo nextest run -p kiana-tools -p kiana-lsp -p kiana-config -p kiana-permissions -p kiana-session -p kiana-coding-agent`
  - `cargo clippy -p kiana-tools -p kiana-lsp -p kiana-coding-agent --all-targets`
- 判据：全部 exit 0；零失败；clippy 无新增 warning（与基线 diff 为空）；旧 settings fixture 的诊断计数为 0。

### 安全负例与崩溃恢复

**WP16-AC23 权限拒绝、headless、超时与进程被杀**
- 场景：
  1. `read` / `notebook_edit` 的目标路径命中 deny 规则 → 返回权限错误，且目标文件字节与 mtime 均不变（无部分写入）。
  2. `web_fetch` 命中 deny domain → transport 调用计数为 0，返回 deny 错误而不是网络错误。
  3. 无交互 UI 且 `PermissionMode::Workspace`（`mode.rs` 文档承诺「无交互 UI 时询问一律转为拒绝」）下遇到 `Ask` → 自动拒绝并带诊断码（`permission_denied_no_ui`），调用在 100ms 内返回，不挂起。
  4. `web_fetch` 总超时（注入 50ms）→ 返回 `Timeout`，该 URL 不进入缓存。
  5. LSP server 被 `kill -9` 后下一次请求：manager 检测到 child 退出并重启一次；第二次仍崩溃 → 状态 `Failed`，后续请求快速失败，不无限重启。
- 验证：`cargo nextest run -p kiana-permissions -E 'test(domain_rule)'`（规则决策复用 AC21 用例）；`cargo nextest run -p kiana-session -E 'test(wp16_permission_denied)'`（测试 `crates/kiana-session/tests/permission_denied_wp16.rs`）；`cargo nextest run -p kiana-coding-agent -E 'test(web_fetch_denied_timeout)'`；`cargo nextest run -p kiana-lsp -E 'test(restart_after_kill)'`。
- 判据：全部 exit 0；deny 用例断言 transport/写入次数为 0；headless 用例有明确诊断码且无 5s 以上阻塞；重启用例断言重启次数恰为 1。

**WP16-AC24 Notebook 写回原子性、幂等与回滚**
- 场景：
  1. 写回走「同目录临时文件 + rename」；注入 rename 前 abort（测试二进制自 spawn，env `KIANA_NOTEBOOK_CRASH_BEFORE_RENAME=1` 时 `std::process::abort()`）→ 原 `.ipynb` 字节不变，无 `.tmp` 残留。
  2. 已是 1 空格缩进、键序稳定的 fixture → 编辑后除目标 cell 外与 `kiana_json::stringify_pretty(_, 1)` golden 逐字节相等；同样编辑连续执行两次，第二次输出与第一次相等（幂等）。
  3. 回滚：`replace` 成新 source 后再 `replace` 回原 source → 解析后的 JSON 值与原文完全相等（`preserve_order` 下键序也相等），无需额外迁移。
  4. 只读目录/只读文件 → 写回失败时返回结构化 IO 错误，原文件未截断。
- 验证：`cargo nextest run -p kiana-tools -E 'test(notebook_edit_atomic)'`；测试 `crates/kiana-tools/tests/notebook_edit_atomic.rs`；golden 放 `crates/kiana-tools/tests/fixtures/notebook_edit/`。
- 判据：exit 0；crash 用例断言原文件哈希不变；幂等用例字节相等；回滚用例值相等。

### DoD（本工作包完成定义）

1. 上面 24 条 AC 全绿（AC01-AC24）。
2. 新 crate `kiana-lsp` 已进根 `Cargo.toml` 的 `[workspace] members`，其 `Cargo.toml` 依赖全部用 `workspace = true`；`cargo check -p kiana-lsp` 通过。
3. `cargo nextest run -p kiana-tools -p kiana-lsp -p kiana-config -p kiana-permissions -p kiana-session -p kiana-coding-agent` 零失败。
4. `cargo clippy -p kiana-tools -p kiana-lsp -p kiana-coding-agent --all-targets` 无新增 warning。
5. 文档更新：`docs/guide/tools.md`（Read 行号/大小/PDF/notebook、NotebookEdit、find 排序、ls 上限、lsp 操作表）、`docs/guide/settings.md`（`tools.*` 与 `web.*` 键表，含 `tools.applyPatch` 三种拼写兼容说明、`tools.find.sort`、`tools.lsp.servers`）、新建 `docs/guide/web.md`（域规则、缓存、代理、抽取、预批准主机）、`ARCHITECTURE.md` §5 模块树与 crate 清单加 `kiana-lsp`。
6. 依赖：不升级既有 pin。`ignore`/`filetime` 是复用已 pin 的 workspace 依赖；poppler 是外部运行时依赖。若开放问题 1/2/6 决定引入 `pdf-inspector`/`html_to_markdown_rs`/`lsp-types` 等 crate，必须在 `ARCHITECTURE.md` 附录 A 登记并新增精确 pin。
7. 落盘/协议 JSON 检查：`grep -rn "serde_json::to_string\|serde_json::to_writer" crates/kiana-tools/src/notebook_edit.rs crates/kiana-lsp/src` 必须为空；ipynb 写回与 JSON-RPC 帧一律 `kiana_json`。
8. 注释任务不适用（本 WP 改代码），但 `cargo fmt --check -p kiana-tools -p kiana-lsp -p kiana-coding-agent -p kiana-permissions -p kiana-config` 必须通过；禁止用 `cargo fmt` 改写文件。

## 任务切片

每个切片 ≤ 2 天；「抄源」给到可复制的文件与行号；「前置」只列本 WP 内的顺序依赖（跨 WP 依赖见下一节）。

| # | 目标 | 抄源（path:line） | Kiana 落点 | 覆盖 AC | 前置 | 估时 |
|---|---|---|---|---|---|---|
| S1 | Read 文本语义：行号、大小上限、token/字节双上限、二进制、编码 | `ClaudeCode/src/tools/FileReadTool/FileReadTool.ts:680-785,804-900`；`limits.ts:18-87`；`prompt.ts:7-16,41-45`；`src/utils/file.ts:288-316`；编码 auto 为自写（BOM 嗅探 + `encoding_rs`） | `crates/kiana-tools/src/read.rs`、`truncate.rs`、`edit_diff.rs`（编码探测）、`crates/kiana-config/src/settings/schema.rs` | AC01-AC03 | 无 | 2d |
| S2 | 重复读占位符 | `FileReadTool.ts:680-700`；`prompt.ts:7-8` | `crates/kiana-tools/src/read.rs`（read state 指纹） | AC04 | S1 | 1d |
| S3 | PDF 读取与校验 | `ClaudeCode/src/utils/pdf.ts:34-272`；`utils/pdfUtils.ts:16-50`；`constants/apiLimits.ts:66-83` | 新 `crates/kiana-tools/src/pdf.rs`；`read.rs` 分支 | AC05-AC06 | S1 | 2d |
| S4 | Notebook 读取 | `ClaudeCode/src/utils/notebook.ts:20-224` | 新 `crates/kiana-tools/src/notebook.rs`；`read.rs` 分支 | AC07 | S1 | 1.5d |
| S5 | NotebookEdit + ToolName 扩展 | `ClaudeCode/src/tools/NotebookEditTool/NotebookEditTool.ts:30-58,176-300,418-433`；`oh-my-pi/crates/edit/src/notebook.rs:325-339,482`（1 空格序列化字节兼容） | 新 `crates/kiana-tools/src/notebook_edit.rs`；`index.rs`（枚举/ALL/options）；`builtin_tools.rs` | AC08-AC09 | S4 | 2d |
| S6 | find 排序 / ls 上限 / apply_patch 门槛类型化 | `ClaudeCode/src/utils/glob.ts:92-112`；`tools/GlobTool/GlobTool.ts:157-198`；自写（基于现状 `kiana-tools/src/apply_patch.rs:154-219` 扩展） | `find.rs`、`ls.rs`、`apply_patch.rs`、`schema.rs`、`strict.rs`（键登记） | AC10-AC11 | S1；WP01 | 2d |
| S7 | LSP 客户端（JSON-RPC + 进程 + 状态机 + 取消） | `qwen-code/packages/core/src/lsp/LspConnectionFactory.ts:1-477`、`LspConfigLoader.ts:1-522`、`LspResponseNormalizer.ts:1-925`、`constants.ts:14-22`；`ClaudeCode/src/services/lsp/LSPServerManager.ts` | 新 crate `crates/kiana-lsp`（`jsonrpc.rs`、`config.rs`、`client.rs`、`manager.rs`、`normalize.rs`，帧用 `kiana_json`）；根 `Cargo.toml`（`members`） | AC12、AC14 | 无 | 2.5d |
| S8 | `lsp` 工具与注册 | `ClaudeCode/src/tools/LSPTool/LSPTool.ts:53,137-360`、`schemas.ts:5-200`、`formatters.ts` | `crates/kiana-tools/src/lsp.rs`；`index.rs`；`builtin_tools.rs`；`ToolsOptions` | AC13 | S7；S5（共用 ToolName 扩展） | 2d |
| S9 | WebFetch：HTML→MD、缓存、重定向、字符集、超时 | `ClaudeCode/src/tools/WebFetchTool/utils.ts:63-135,139-320`；`opencode/packages/core/src/tool/html-markdown.ts:1-651`；`gemini-cli/packages/core/src/tools/web-fetch.ts:37-95,274-310` | `crates/kiana-coding-agent/src/web/{markdown,cache,http,fetch}.rs`、`web/test_support.rs` | AC15-AC17 | 无 | 2d |
| S10 | WebFetch 抽取与二进制落盘 | `ClaudeCode/src/tools/WebFetchTool/{WebFetchTool.ts:208-298,utils.ts:440-447,484-540,prompt.ts:24-46}`（125 字符仅为提示词约束，后置校验自写） | `web/tools.rs`（`ExtractionModel` trait + `WebToolRuntime { transport, extraction }`）；`app.rs` 注入 | AC18 | S9；WP18 | 1.5d |
| S11 | WebSearch 域过滤、recency、key 配置 | `ClaudeCode/src/tools/WebSearchTool/WebSearchTool.ts:25-82,235-260` | `web/search.rs`、`web/tools.rs`、config | AC19-AC20 | S6（配置键基建） | 1.5d |
| S12 | 域级权限规则 | `ClaudeCode/src/tools/WebFetchTool/WebFetchTool.ts:50-180`；`preapproved.ts:14-166`；`utils/settings/toolValidationConfig.ts:56-85`（`domain:` 前缀与通配符校验） | `crates/kiana-permissions/src/policy.rs`；`crates/kiana-coding-agent/src/web/rules.rs` | AC21 | WP04 | 1d |
| S13 | 兼容收口、文档、全量门禁 | 无（本 WP 自有测试） | 各 crate 的 `tests/`；`docs/guide/{tools,settings,web}.md`；`ARCHITECTURE.md`；根 `Cargo.toml` | AC22 + DoD | S1-S12 | 1d |
| S14 | 安全负例与崩溃恢复：权限拒绝、headless、超时、kill -9、原子写回 | `ClaudeCode/src/tools/WebFetchTool/WebFetchTool.ts:50-180`（deny/preapproved）；`qwen-code/packages/core/src/lsp/LspConnectionFactory.ts`（stderr/退出处理）；`ClaudeCode/src/utils/pdf.ts`（缺失 binary 提示）；写回原子性自写 | `crates/kiana-session/tests/permission_denied_wp16.rs`、`web/`、`kiana-lsp`、`notebook_edit.rs` | AC23-AC24 | S5、S7、S9 | 1d |

## 依赖与开放问题

### 跨 WP 依赖

- **WP01 配置真源（强依赖）**：`tools.*` 与 `web.*` 必须从合并后的配置层读取，而不是像现在 `builtin_tools.rs:107-113` 那样只从 `Settings::raw("tools")` 读原始值。S6、S11 的配置键在此之前只能以「raw 读取 + 本地校验」临时实现，WP01 落地后统一切到类型化 getter。
- **WP03 配置诊断（强依赖）**：`tools` / `web` 需要进 `Settings::known_keys` 与严格层键表（现状见 `strict.rs:27-30`），否则本 WP 新增的键在 managed/enterprise 层会报未知字段；AC11/AC03 的「配置诊断计数」也依赖这条通道。
- **WP04 权限规则（强依赖，AC21 阻塞）**：`PermissionRule::Domain` 与 `WebFetch(domain:...)` 字符串语法属于权限解析器；本 WP 只做消费侧（规则内容生成、预批准、决策），不重复实现解析。WP04 未落地前 AC21 不能开工。
- **WP18 模型认证（弱依赖，AC18 阻塞）**：prompt 抽取需要一个一次性的模型调用。需要 WP18 提供「按配置选定的小模型 + 凭据」的调用入口；本 WP 先定义 `ExtractionModel` trait 并用 fake 验收，真实接线在 WP18 之后。
- **WP13 headless/SDK（弱依赖）**：新工具的错误形状（`isError` + 结构化 code）会进入 result 契约；WP13 冻结契约前需与本 WP 对齐字段名。
- **WP15 命令与 TUI（弱依赖）**：新工具 renderer 只做最低限度；Read 行号渲染、LSP 结果折叠、web 抓取进度条归 WP15。
- **WP12 Work/多代理（弱依赖）**：子代理的工具面继承主会话；需要确认新工具（`notebook_edit`、`lsp`）在子代理注册表里可用，否则会出现「主会话能读 PDF、子代理不能」的行为分裂。
- **WP17 MCP（无阻塞，需排序）**：用户可能同时装了 MCP 的 fetch 工具；`web_fetch` 与 MCP 工具重名时按现有工具名冲突规则处理，本 WP 不新增优先级逻辑。
- **WP20 集成（验收）**：端到端场景（读 PDF → 改 notebook → LSP 跳转 → 抓网页）作为集成验收的一条用例。

### 开放问题（需要用户决定）

1. **PDF 后端**：走外部 poppler-utils（与 Claude Code 一致，零新依赖，必须处理缺失 binary），还是引入纯 Rust PDF crate。参考项目里已有 Rust 先例：`oh-my-pi/crates/natives/src/pdf.rs` 用 `pdf-inspector` 做 PDF→Markdown/页数/OCR 标记，但**不做页栅格化**；本 WP 的 `pages` 语义要求把页转成图片附件，仍必须有渲染器（poppler 或 `pdftoppm` 等价物）。建议：外部 poppler + 明确的可执行安装提示；不做纯 Rust 渲染。若只想要文本抽取，可另开 WP 用 `pdf-inspector`（需附录 A）。
2. **LSP 客户端实现方式**：仓库内自己写 JSON-RPC 客户端（零新依赖），还是引入 `tower-lsp` / `lsp-types`（需附录 A 登记）。**参考项目中没有 Rust LSP 客户端**：qwen-code 是 TS（`LspConnectionFactory.ts` 等约 2000 行等价量），ClaudeCode 也是 TS；因此照抄只能抄协议状态机，类型要自写。建议：自写，只覆盖本 WP 的 9 个操作；`lsp-types` 可选但不必要。
3. **Notebook 写回格式**：`kiana-json::stringify_pretty(_, 1)` 会把用户原始 `.ipynb` 的缩进/键序规范化（键序因 `preserve_order` 得以保持）。参考实现 `oh-my-pi/crates/edit/src/notebook.rs:325-339,482` 已经证明 Rust 侧可以逐字节复刻 `JSON.stringify(nb, null, 1)`（含空行/转义细节），可直接照抄序列化器并用其 fixtures 做 golden。是否接受「首次编辑后文件格式归一化」？另一个选择是只做最小 patch 保留原格式，但实现复杂且容易出错。建议：接受归一化，并在文档说明；AC24 用幂等 + 回滚测试兜住风险。默认工具集是否包含 `notebook_edit` 也需要定：建议默认包含（与 Claude Code 对齐），显式 `defaultTools` 名单不受影响。
4. **WebFetch 抽取模型**：用哪个模型（配置键 `web.fetch.extractModel`）、是否在 headless 与只读权限模式下默认启用、成本上限如何限制。建议：默认关闭抽取（只返回截断 Markdown），配置了 `extractModel` 才启用；headless 下与交互式一致。
5. **代理语义**：`web.fetch.proxy: "none" | "env" | "<url>"`，默认 `none`（保留 SSRF 强度）。`env` 会把域名解析交给代理，等于放弃连接时 resolver 防护，必须显式选择并在启动时打一条警告。建议按此实现。请确认是否接受 `env` 选项存在。
6. **HTML→Markdown 实现**：手写 tokenizer（参考 opencode 651 行实现，零新依赖）还是引入 `html2md` 类 crate。参考项目里有 Rust 先例：`oh-my-pi/crates/natives/src/html.rs` 用 `html_to_markdown_rs`（需附录 A）。建议：手写，覆盖常见 block/inline/table/code，复杂页面退化到纯文本并说明。注意实体表：`kiana_core::html::decode_html_entity` 只认 5 个命名实体，手写实现必须自带完整命名实体表（AC15 用 `&copy;` 兜底）。
7. **web 代码归属**：继续留在 `crates/kiana-coding-agent/src/web/`，还是拆成 `kiana-web` 库以便子代理与 SDK 复用。建议：本 WP 不拆（避免 crate 手术），在 WP12/WP13 需要时再拆；若现在就拆，需同步 `ARCHITECTURE.md` 的 crate 清单与 §5 依赖边。
8. **`find` 默认排序变更**：默认从「fd 原序」改为 mtime 倒序会改变既有用户看到的输出顺序（以及相关快照）。建议接受（与 Claude Code 对齐），并在 `docs/guide/tools.md` 的迁移说明里写清楚。
