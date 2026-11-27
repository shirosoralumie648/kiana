# 文件读写、编辑与代码搜索工具

> 审计范围：`crates/kiana-tools` 的 `read` / `write` / `edit` / `multi_edit` / `apply_patch` / `grep` / `find` / `ls`，以及 `kiana-session` 的工具注册、`kiana-permissions` / `kiana-sandbox` 的写入校验、`kiana-config` 的 settings 读取链路。
> 判定口径：✅完整 = 用户入口（工具定义、settings、CLI）存在且调用链已接通；🟡部分 = 主链路通但缺关键子能力；⚪stub = 只有类型、TODO 或测试替身；❌缺失 = 无实现。本子系统没有 ⚪ 项。
> 证据行号基于 2026-11-25 工作区快照；`agent_session` 正在分批拆分，session 侧行号可能漂移，以符号名为准。Claude Code / Codex 列按仓库内参考快照 `reference_project/ClaudeCode` 与 `reference_project/codex` 归纳，无法确认处标「参照细节待确认」。

## 现状

Kiana 的文件工具已具备可用的主链：内建 8 个 `ToolName` 槽位（read / bash / powershell / edit / write / grep / find / ls），`defaultTools` 默认启用其中 7 个；read 支持文本 offset/limit、2000 行与 50 KiB 输出截断、图片魔数嗅探与缩放；write / edit 共享 `ReadStateRegistry` 的先读后写门禁、外部修改检测与 `FileMutationQueue` 同文件写串行，edit 支持 `edits[]` 多编辑与 Exact → QuoteNormalized → Fuzzy 三档匹配；apply_patch 实现了 Codex patch 文本、多文件原子回滚与行尾/BOM 保留；grep / find 分别委托 rg / fd 并尊重 .gitignore；权限分类（Read/Write/Execute）与沙箱写路径校验也已接通。整体成熟度大致在 Claude Code 日常可用线，但第二层能力缺口明显：Read 无行号、无文件大小上限、无 PDF/notebook/二进制语义；Edit 无 replace_all；Grep 无 output_mode/type/multiline/offset；Find 无 mtime 排序；非 UTF-8 编码不支持；LSP 工具与编辑后诊断/格式化完全缺失。关键证据集中在 `crates/kiana-tools/src/{read,write,edit,multi_edit,apply_patch,grep,find,ls,truncate}.rs`、`crates/kiana-session/src/agent_session/builtin_tools.rs`、`crates/kiana-config/src/settings/tools.rs`。

## 功能清单

说明：共 47 项，按 read → write/edit/apply_patch → 搜索 → 安全与配置排列。已完成项工作量记 `—`（不再重复投入）；未完成项按 S（≤1 天）/ M（2–5 天）/ L（≥1 周）估算。P0 = 日常主链必须可用；P1 = 对齐 Claude Code / Codex 的关键能力；P2 = 增强或明确不建议补的项。

| 子能力 | Claude Code | Codex | Kiana 现状（✅完整 / 🟡部分 / ⚪stub / ❌缺失） | 证据 | 优先级（P0/P1/P2） | 工作量（S/M/L） | 建议做法 |
|---|---|---|---|---|---|---|---|
| Read 整文件 + offset/limit | Read(path, offset?, limit?) | 无独立 read，靠 shell | ✅完整 | `read.rs:119` 描述；`:1416` schema（required 仅 path）；`:1801` 选行后截断；`:1999` 工具定义 | P0 | — | 保持；补 offset 越界、空文件、目录等边界用例并写入 `docs/guide/tools.md` |
| Read 行号 | 输出 cat -n 风格 1-based 行号 | shell 自带 `-n` | ❌缺失 | `read.rs:1416` 无 lineNumbers 参数；`:1801-1908` 输出纯文本；`renderers/read.rs:170-196` 仅在调用行显示 `:N-M` 范围 | P1 | S | 文本输出加 1-based 行号前缀；`tools.read.lineNumbers` 默认 true；结构化 content 仍存原文 |
| Read 输出截断 | 2000 行 / 50KB 先到者 | shell/head 自行控制 | ✅完整 | `truncate.rs:46` 2000 行、`:48` 50 KiB、`:189` truncate_head；`read.rs:1801` | P0 | — | 保持；把数值改由 `tools.read` 配置 |
| Read 大文件保护 | 有大小上限并提示改用 range | 无（shell） | ❌缺失 | `read.rs:1140-1152` `read_to_end` 整文件读入、注释明说无上限；`read.rs:49-51` 只截断输出 | P1 | M | stat 预检 + 流式读；`maxFileBytes` 默认 256 KiB，超限返回明确错误而非截断 |
| Read 图片 | Read 支持 png/jpg/gif/webp 等 | 无图片读取 | ✅完整 | `read.rs:1655-1735` 图片分支（魔数嗅探、不看扩展名）；`mime.rs:57/75` 5 种；`image_process.rs:120/140` 4.5 MB；`settings/mod.rs:3244` autoResize | P1 | — | 保持；`images.blockImages` 已在 `settings/mod.rs:3278` |
| Read PDF 分页 | Read 支持 PDF 与 pages 参数 | 无 | ❌缺失 | `read.rs:119` 描述只列文本 + 5 种图片；`:1416` 无 pages；Cargo 无 PDF 依赖 | P1 | M | PDF 分支 + `pages` 参数 + 20 页上限（>10 页强制分页）；依赖按 `ARCHITECTURE.md` 附录 A 审批 |
| Read Jupyter notebook | 支持 ipynb 读取与 NotebookEdit | 无 | ❌缺失 | `read.rs` 无 notebook 分支；仅 `kiana-telemetry/src/names.rs:94-95` 与 `kiana-ai/src/api/anthropic_messages.rs:137` 出现 `notebook_edit` 名字 | P1 | M | 解析 ipynb 的 cells/outputs 并按代码块 + 输出渲染；与 NotebookEdit 共用同一解析器 |
| Read 未变化占位符 | 重复读同范围返回短 stub | 无 | ❌缺失 | `read.rs` 无 FILE_UNCHANGED_STUB；读状态基础已具备：`:529` Registry、`:562` snapshots、`:601` restore_snapshot、`:797` check_prior_read | P2 | S | 同路径同范围且指纹未变时返回一行 stub；跨压缩依赖 `:562/601` 快照 |
| Write 整文件 | Write | apply_patch / shell 写 | ✅完整 | `write.rs:173` schema；`:348` 成功文案；`:375` 工具定义 | P0 | — | 保持；补权限拒绝、父目录是文件等错误用例 |
| Write 先读后写 | 要求先 Read | apply_patch 依赖上下文 | ✅完整 | `write.rs:251` check_write_allowed；`read.rs:797` check_prior_read；`:636` record_read | P1 | — | 保持 |
| Write 外部修改检测 | 读后文件变化会拒绝 | 无显式检测 | ✅完整 | `read.rs:931` fingerprint_bytes；`write.rs:251-310` 比对 dev/ino/mtime/size/hash | P1 | — | 保持 |
| 写入/编辑行尾与 BOM | 编辑保留 CRLF/BOM | apply_patch 保留 | ✅完整 | `edit_diff.rs:115/139/159` detect/normalize/restore；`edit.rs:526-535` split_bom + 检测 + 归一 | P1 | — | 保持；补混合行尾与 UTF-16 BOM 用例 |
| 非 UTF-8 编码 | 有编码探测与回写 | 无（UTF-8） | ❌缺失 | `edit_diff.rs:1620-1623` 固定 UTF-8 非 fatal 解码；`read.rs:1741` 与 `edit.rs:526` 共用；`grep.rs:546` lossy | P1 | M | BOM/chardet 探测 + `tools.read.encoding`；写回保持原编码 |
| Edit 精确替换 + edits[] | Edit 单次替换 | apply_patch 文本 | ✅完整 | `edit.rs:195-215` schema；`:272` prepare_edit_arguments；`:534` plan_file_edits；`:686` 工具定义 | P0 | — | 保持 |
| Edit 唯一性 | 多处命中报错 | 上下文定位 | ✅完整 | `multi_edit.rs:187` NotUnique；`:318-344` 列出全部行号并声明零落盘 | P0 | — | 保持 |
| Edit replace_all | 有 replace_all | 无（按 patch 上下文） | ❌缺失 | `edit.rs:195-215` 无 replaceAll；`multi_edit.rs:344` 固定输出 “replace_all is false” | P1 | S | 每个 edit 增加 replaceAll，命中多处时全替换并返回替换计数 |
| Edit 读门禁与部分读 | 要求先读 | 无门禁 | ✅完整 | `edit.rs:396` check_edit_gate；`:436` check_edit_coverage；`:546` 调用；`read.rs:417-430/474-479` seen_ranges 语义 | P1 | — | 保持；把 READ_RANGE_NOT_SEEN 等错误文案写进文档 |
| Edit 外部修改检测与写串行 | 有 | 无显式 | ✅完整 | `edit.rs:478` try_with_file_mutation_queue；`:517` 内容哈希复检；`:558` 写回；`file_mutation_queue.rs:195/229/309/321` | P1 | — | 保持 |
| Edit 模糊匹配 | 无（精确匹配） | 无（上下文匹配） | ✅完整 | `multi_edit.rs:16-30` Exact → QuoteNormalized → Fuzzy；`:318-344` 错误带逐 edit 策略；`edit_diff.rs:197` normalize_for_fuzzy_match | P2 | — | 保持；加开关与策略遥测，避免静默替换 |
| Edit .ipynb 路由 | 编辑 ipynb 走 NotebookEdit | 无 | ❌缺失 | `edit.rs:195-215` 与 `read.rs:1416` 无 notebook 后缀分派；无 NotebookEdit 实现 | P1 | S | 检测 .ipynb 后缀转 NotebookEdit；在 NotebookEdit 落地后接线 |
| 独立 MultiEdit 工具 | 有 MultiEdit | 无 | ❌缺失 | `index.rs:216` 8 个 ToolName 无 MultiEdit；`multi_edit.rs:526` 由 edit 的 edits[] 调用 | P2 | S | 不新增工具；文档说明 edit.edits[] 与 MultiEdit 等价 |
| apply_patch 格式 | 无 | 有 apply_patch 文本格式 | ✅完整 | `apply_patch.rs:86` 工具名；`:89-95` 描述；`:111-122` schema（required 仅 patch） | P1 | — | 保持；补多文件黄金测试 |
| apply_patch 严格/宽容解析 | 无 | 有 | ✅完整 | `apply_patch.rs:129-150` prepare_apply_patch_arguments（字符串、对象、数组折叠）；`:1164` seek_sequence | P1 | — | 保持；补 CRLF patch 与缺尾行用例 |
| apply_patch 原子性 | 无 | 有 | ✅完整 | `apply_patch.rs:1-58` 模块契约；`:433` 加锁执行；`:936/947` with_locks 按路径排序串行；失败回滚 | P1 | — | 保持 |
| apply_patch 行尾/BOM | 无 | 有 | ✅完整 | `apply_patch.rs:48` 模块文档声明逐字节保留行尾、BOM 视作首行内容 | P1 | — | 保持 |
| apply_patch 读门禁 | 无 | 无 | ❌缺失（设计如此） | `apply_patch.rs:634-660` 不调用 check_prior_read，仅写成功后 record_write/record_write_ranges | P2 | S | 默认维持不要求先读；可选 `tools.applyPatch.requireRead: true` 供保守用户 |
| apply_patch freeform | 无 | 有 freeform 输入 | 🟡部分 | `apply_patch.rs:1256-1258` 定义使用 JsonSchema 约束采样，靠 `:129-150` 折 JSON；`kiana-ai` 已支持 Grammar（`types.rs:1175`、`constrained_sampling.rs:519-555`） | P1 | M | 对支持 grammar 的 provider 改用 Freeform + Lark 语法，其余保持 JSON schema |
| NotebookEdit | 有 NotebookEdit | 无 | ❌缺失 | 无工具实现；仅 `kiana-telemetry/src/names.rs:94-95` 与 `kiana-ai/src/api/anthropic_messages.rs:137` 出现名字 | P1 | M | notebook_path/cell_id/cell_type/edit_mode/new_source；JSON 原子写并保留 outputs |
| find glob | 有 Glob | shell/find | ✅完整 | `find.rs:600` 描述；`:607-617` schema（pattern/path/limit）；`:933-1000` fd argv | P0 | — | 保持 |
| find mtime 排序 | 有（按修改时间） | 无 | ❌缺失 | `find.rs:607-617` 无 sort 参数；`:933-1000` fd argv 无 mtime 相关参数 | P1 | S | 结果取 stat 后按 mtime desc；`tools.find.sort` 可选 path/mtime |
| find 隐藏文件与 .gitignore | 有 | 有 | ✅完整 | `find.rs:933-968` `--hidden` + `--no-require-git`；`grep.rs:499-527` 同样 `--hidden`；描述 `:600` 声明 Respects .gitignore | P1 | — | 保持；文档写清与 ls 的差异 |
| Grep 基础 | 有 Grep | shell rg | ✅完整 | `grep.rs:111` 描述；`:118-132` schema；`:499-527` rg argv（--json/--line-number/--hidden/可选 ignore-case、fixed-strings、glob） | P0 | — | 保持 |
| Grep output_mode | 有 content/files_with_matches/count | 无 | ❌缺失 | `grep.rs:118-132` 无 outputMode；`:499-527` 固定 `--json` 内容模式 | P1 | S | 增加 content / files_with_matches / count；count 从 JSON end 事件累计 |
| Grep before/after | 有 -B/-A | 无 | 🟡部分 | `grep.rs:128` 只有 context；`:217-225` 归一；`:298` format_block 统一前后文 | P2 | S | 增加 before/after 独立参数，context 作为两者快捷方式 |
| Grep multiline | 有 multiline | 无 | ❌缺失 | `grep.rs:118-132` 无 multiline；argv 无 `-U` | P1 | S | `multiline` 映射 rg -U，并限制单 match 输出大小 |
| Grep type | 有 type | 无 | ❌缺失 | `grep.rs:118-132` 无 type；argv 无 `--type` | P2 | S | `type` 映射 rg --type，保留 glob 互斥校验 |
| Grep limit/offset | 有 head_limit/offset | 无 | 🟡部分 | `grep.rs:129` limit，默认 100（`:84`）；`:205-215` effective_limit；无 offset | P1 | S | 增加 offset；默认提到 250，保持 50 KiB 总截断 |
| Grep 行/总量截断 | 有 | 无 | ✅完整 | `truncate.rs:51` 500 字符；`:370-373` truncate_line；`grep.rs:467` 调用 | P1 | — | 保持；maxLineChars 配置化 |
| LS | 有 LS | shell ls | ✅完整 | `ls.rs:106` 描述；`:113` 500 上限；`:215-224` schema；`:371` 排序 | P2 | — | 保持；可选 ignore 列表 |
| LSP 工具 | 有 LSP（definition/references/hover/symbols 等） | 无 | ❌缺失 | `index.rs:216` 8 个 ToolName 无 lsp；Cargo 无 LSP 客户端依赖；`kiana-coding-agent/src/ide/protocol.rs` 是 IDE 扩展 MCP 协议，不是 language server | P1 | L | 增加 LSP 客户端 + definition/references/hover/documentSymbol/workspaceSymbol/implementation 等操作 + servers 配置 + 10 MB 文件上限 |
| 编辑后诊断/格式化 | 有诊断与自动格式化 | 无 | ❌缺失 | 仅 PostToolUse hook（`agent_session/tool_policy.rs:777-858`）；无 LSP didChange/diagnostics；无内建 formatter 工具 | P1 | L | 复用 LSP 客户端，在 write/edit/apply_patch 后收集 diagnostics；格式化走 `tools.lsp.formatOnEdit` 或 hook |
| 二进制文件处理 | 明确拒绝并提示 | shell 自行处理 | 🟡部分 | 图片走 `mime.rs:75`；其它文件 `read.rs:1741` + `edit_diff.rs:1620-1623` 按 UTF-8 非 fatal 解码，NUL/二进制无显式拒绝 | P1 | S | 检测 NUL/非法 UTF-8 比例，返回 binary 错误而非替换字符文本 |
| .gitignore 作用域 | 搜索工具尊重 | 尊重 | ✅完整 | `grep.rs:111`、`find.rs:600` 明确 Respects .gitignore；`ls.rs:106` 含 dotfiles 且无过滤；read/write/edit 不做文件过滤 | P1 | — | 保持；文档写清“搜索过滤、读写不过滤” |
| 大仓/大文件内存 | 流式与上限 | shell | 🟡部分 | `read.rs:1140` 整文件读；`edit.rs:506-558` 整文件缓冲；`multi_edit.rs:526` 全文；apply_patch 全文；仅输出截断 | P1 | M | 流式读 + 大小阈值 + 超限明确错误；edit/apply_patch 对超大文件拒绝 |
| Codemode 文件工具 | 无 | 无 | ✅完整 | `codemode/tool.rs:242` 描述说明 `await tools.<name>({...})`；`:287` ALL_TOOLS；文件工具随工具表可调 | P2 | — | 保持；文档列出 codemode 内可用的文件工具集合 |
| 权限/沙箱 | 有权限规则 | 有沙箱 | ✅完整 | `request.rs:383-395` read/ls/grep/find → Read，edit/write/apply_patch → Write；`execution_policy.rs:348-357/401/418` 写路径校验 | P0 | — | 保持 |
| 工具集选择 | 有 allowedTools | 有 | ✅完整 | `tools.rs:32` 7 个默认；`:57` 校验；`:169` resolve_default_tools；`settings/mod.rs:638/3334`；`args.rs:169-188`；`tool_registry.rs:57`；`tool_loadout.rs:51` | P0 | — | 保持；`defaultTools` 纳入 schema 校验并输出诊断 |

## 用户现在怎么配置

### 配置文件与层级

| 层 | 路径 | 说明 |
|---|---|---|
| User | `~/.kiana/agent/settings.json`（`KIANA_CODING_AGENT_DIR` 可改 `<agentDir>`） | 用户全局设置，`SettingsManager` 读取 |
| Project | `<cwd>/.kiana/settings.json` | 项目设置，项目未受信时跳过 |
| Local | `<cwd>/.kiana/settings.local.json` | 分层合并只对 `permissions`、`hooks` 等原始 JSON 键生效；`defaultTools`、`images.*`、`tools`、`codemode.*` 等经 `SettingsManager` 读取的类型化键不会从该文件读取（`setup.rs:46-47`、`:71-93`） |
| System | `/etc/kiana/settings.json` | 策略层 |
| Managed | `managed-settings.json`（系统配置目录） | 策略层，严格校验 |
| Enterprise | `enterprise-settings.json` | 策略层，严格校验 |

优先级为 Local > Project > User > Managed > Enterprise > System（`layers.rs:70-120`；标准路径见 `:148-163`）。System / Managed / Enterprise 不在 `SettingsManager` 内，由 `load_session_config_layers` 直接读文件（`setup.rs:54-70`）。

### 与本子系统相关的字段

- `defaultTools`（string[]）：缺省时启用 7 个默认工具（`tools.rs:32`）；纯名单整体替换默认名单；纯 `+name` / `-name` 修饰符在默认名单上增删；`[]` 表示空选择。项目层的纯名单会整体替换全局名单，纯修饰符则追加。类型错误（非数组）会静默变成空选择，非字符串项被过滤（`settings/mod.rs:3334-3346`）。CLI `--tools` 与 SDK 的列表必须纯名单或纯修饰符，混用直接报错（`tools.rs:57`）。
- `images.autoResize`（bool，默认 true）与 `images.blockImages`（bool，默认 false）：控制 Read 图片是否缩放、是否禁图（`defaults.rs:219-220`；`settings/mod.rs:3244/3278`）。
- `tools.apply_patch.models` / `tools.applyPatch.models`（string[]）：大小写不敏感、支持 `*` 通配；空或缺省表示永不暴露 apply_patch。该键从合并后 `Settings` 的原始 `tools` 值读取，没有类型化 schema（`builtin_tools.rs:100-113`；`apply_patch.rs:158-219`）。也接受 `tools.apply_patch` 直接是数组。
- `codemode.mode`、`codemode.inlineBudget`：codemode 执行模式与内联预算（`schema.rs:768-774`）。
- `hooks`：`{ 事件: [ { matcher, hooks: [ { type: "command", command, timeout, async } 或 { type: "http", url, headers, allowedEnvVars, timeout } ] } ] }`。matcher 支持精确名、`*` 与正则；PostToolUse 的 stderr 会作为模型反馈追加到工具结果（`hooks/config.rs:25-58/235-290`；`hooks/matcher.rs:7/95-102`；`docs/guide/hooks.md:180-181`）。
- `permissions`：`{ mode 或 defaultMode, rules, allow/deny/ask, addDirs/workspaceRoots/additionalDirectories }`，决定文件工具的动作分类与可写根。

### 环境变量

- `KIANA_PERMISSIONS` / `KIANA_PERMISSION_MODE`：权限模式，支持 `read-only`、`default`、`accept-edits`、`workspace`、`bypass`、`off` 及 `readonly`/`plan`/`accept`/`acceptedits`/`workspace-write`/`bypass-permissions`/`danger-full-access` 等别名（`permissions/mode.rs:34-56`）。
- `KIANA_SANDBOX_POLICY`：bash/powershell 的沙箱策略来源；非法值会让执行 fail-closed（`setup.rs:138-146`、`:182-201`）。
- `KIANA_CODING_AGENT_DIR`：覆盖 `<agentDir>`，同时影响 settings 与 rg/fd 下载目录（`layers.rs:148-163`）。
- `KIANA_OFFLINE`：禁止自动下载 rg/fd，只用 PATH 中已有的二进制（`tools_manager.rs:230-243`）。

### CLI 参数

- `--tools/-t <list>`、`--exclude-tools/-xt <list>`、`--no-tools/-nt`、`--no-builtin-tools/-nbt`：本次运行的工具集（`args.rs:169-188`、`:421-431`）。
- `--permission-mode <mode>`、`--allow <rule>`、`--deny <rule>`、`--add-dir <path>`、`--yes`：写权限与会话级可写根（`args.rs:190-210` 附近）。
- `kiana config`：资源（扩展/技能等）的启用/禁用 TUI，不是 settings 编辑器；`kiana doctor`：只读环境诊断（`args.rs:747-748`）。

### 交互命令

- `/permissions` 查看与调整权限（`kiana-interactive/src/.../panels.rs:30`）。
- `/settings` 查看设置（`kiana-interactive/src/.../commands/mod.rs:889`）。
- `/reload` 重载配置与会话资源（`commands/mod.rs:1113`）；当前不会重载 hooks，hooks 变更需要重启会话（`docs/guide/hooks.md`）。

### 当前问题

1. **没有统一的 `tools` 配置对象**：每个工具的可调参数要么是编译期常量（行数、字符数、上限），要么不存在；用户只能控制“开哪些工具”，不能控制“工具怎么工作”。
2. **`tools` 未类型化、未校验**：`tools` 不在 `Settings` schema 中，也不在严格模式 known keys 里（`schema.rs` 无该字段；`strict.rs:288-294` 只额外登记 hooks/continuity/cron）。在 Managed / Enterprise 等默认严格层写 `tools.*` 会得到未知字段诊断。
3. **`defaultTools` 静默降级**：非数组变成空选择、非字符串项被丢弃，没有启动诊断；用户容易在拼错时得到“所有工具消失”。
4. **模型路由的编辑工具名会变化**：命中 `tools.apply_patch.models` 时 `edit` 槽变成 `apply_patch`（`builtin_tools.rs:119-143`、`index.rs:502/513`），allow/exclude 名单必须使用模型可见名，否则配置看似生效实际不生效。
5. **文档与实现不完全一致**：`docs/guide/settings.md:408` 写 `tools.applyPatch.models`，实现同时接受 `tools.apply_patch` 与数组形式；`docs/guide/settings.md:429` 说明权限是原始对象，但原始键清单（`:373-379`）没有列出 `tools`，等于没有说明 `tools` 也完全绕过 schema。
6. **本地设置只覆盖一部分键**：`.kiana/settings.local.json` 改 `defaultTools` 或 `images.*` 不生效，且没有诊断提示该文件不参与类型化设置读取（`setup.rs:46-47`）。
7. **rg / fd 路径不可配**：只有 PATH 查找或自动下载两条路，企业内网需要预置二进制时无法指向固定路径（`tools_manager.rs`；`KIANA_OFFLINE` 只能禁下载）。
8. **数值上限不可配**：2000 行、50 KiB、500 字符、100 matches、1000 results、500 entries 都是常量（`truncate.rs:46-51`、`grep.rs:84`、`find.rs:87`、`ls.rs:113`），大仓/小模型场景无法按项目调整。

## 建议的配置形态

不新开配置文件：仍用 `settings.json` 的分层体系，只把现有散落的 `tools` 从“raw extra”提升为类型化对象，保持 `defaultTools` 的独特合并语义，并让所有新键可选、默认值等于当前行为（向后兼容）。键名沿用现有 camelCase（`applyPatch`、`autoResize` 已是如此）。

### 全局设置示例

```json
{
  "defaultTools": ["read", "bash", "edit", "write", "grep", "find", "ls"],
  "tools": {
    "read": {
      "lineNumbers": true,
      "maxFileBytes": 262144,
      "maxOutputLines": 2000,
      "maxOutputBytes": 51200,
      "rejectBinary": true,
      "encoding": "auto",
      "pdf": { "maxPages": 20, "inlinePages": 10 },
      "notebook": true
    },
    "write": { "requireRead": true },
    "edit": { "replaceAll": true, "fuzzyMatch": true, "requireRead": true },
    "apply_patch": {
      "models": ["gpt-5*", "o4*"],
      "freeform": true,
      "requireRead": false
    },
    "grep": {
      "outputMode": "content",
      "maxMatches": 250,
      "maxLineChars": 500,
      "multiline": false
    },
    "find": { "sort": "mtime", "maxResults": 1000 },
    "ls": { "maxEntries": 500 },
    "lsp": {
      "enabled": true,
      "maxFileBytes": 10485760,
      "diagnosticsOnEdit": true,
      "servers": {
        "rust": {
          "command": "rust-analyzer",
          "args": [],
          "rootMarkers": ["Cargo.toml"]
        },
        "typescript": {
          "command": "typescript-language-server",
          "args": ["--stdio"],
          "rootMarkers": ["package.json", "tsconfig.json"]
        }
      }
    }
  }
}
```

### 项目设置示例

```json
{
  "defaultTools": ["+lsp"],
  "tools": {
    "grep": { "outputMode": "files_with_matches", "maxMatches": 500 },
    "find": { "sort": "mtime" }
  },
  "permissions": {
    "mode": "accept-edits",
    "addDirs": ["../shared"]
  }
}
```

纯修饰符 `["+lsp"]` 在全局名单上追加；若项目写纯名单则整体替换全局名单（保持 `tools.rs:113-169` 现有语义）。

### 编辑后格式化（沿用现有 hooks）

```json
{
  "hooks": {
    "PostToolUse": [
      {
        "matcher": "^(edit|write|apply_patch)$",
        "hooks": [
          { "type": "command", "command": "cargo fmt --all", "timeout": 60 }
        ]
      }
    ]
  }
}
```

在 LSP 诊断落地前，这是唯一的“编辑后处理”入口；落地后建议 `tools.lsp.diagnosticsOnEdit` 复用同一批事件，避免两套通知。

### CLI 用法

```bash
kiana --tools read,grep,find,lsp
kiana --tools +lsp -find
kiana --exclude-tools apply_patch
```

### 校验与诊断要求

- 把 `tools` 加入 `Settings` schema（`schema.rs`）与严格模式 known keys（`strict.rs`），未知子键在启动时报告；旧 `tools.apply_patch` / `applyPatch` 双写名保留兼容。
- `defaultTools` 类型错误必须产生诊断，而不是静默空选择；`tools.apply_patch.models` 解析失败或无模型命中也要提示（当前 `apply_patch.rs:176-214` 解析失败回退默认、无命中静默）。
- `kiana doctor` 输出“生效工具集 + 每个工具配置来源”；Core 已有 `config_origin`（`builtin_tools.rs:187-202`）与 `config_diagnostics`（`:204-207`）可直接复用。
- `/reload` 应同时重建工具定义（`mod.rs:3819-3856`）与 hooks，或在文档中明确仍需重启。
- 新增 PDF / LSP 依赖必须按 `ARCHITECTURE.md` 附录 A 的依赖政策审批并登记，不得直接升级既有 pin。

## Kiana 独有能力

1. **按模型路由编辑工具**：同一会话可按模型 id 在 `edit` 与 `apply_patch` 之间切换，且不会同时暴露两种编辑格式（`builtin_tools.rs:119-143`；`index.rs:502/513`；`apply_patch.rs:158-219`）。这让 Claude 系模型用精确替换、Codex 系模型用 patch 文本，无需用户手动切换配置。
2. **部分读授权部分编辑**：`ReadStateRegistry` 记录精确的 1-based seen_ranges，截断读之后仍允许编辑“看到过的行”，未看到的行会被 `check_edit_coverage` 拒绝（`edit.rs:436`、`:546`；`read.rs:417-430/450-479/797`）。相比“必须整文件重读”，节省大量上下文。
3. **读状态跨压缩保存与恢复**：压缩前保存读快照，压缩后恢复，先读后写门禁不会因上下文压缩而失效（`read.rs:562/601`；`agent_session/compaction.rs:557/760`；`agent_session/run.rs:764/947`）。
4. **文件级写串行队列**：write / edit / apply_patch 共用 `FileMutationQueue`，按 realpath 归一后串行，排队期间可取消（`file_mutation_queue.rs:195/229/309/321`；`edit.rs:478`；`write.rs:314`；`apply_patch.rs:936/947`）。同回合并行工具调用不会互相覆盖同一文件。
5. **三档匹配 + 策略明细**：Exact → QuoteNormalized → Fuzzy 的降级顺序对空白/引号漂移更宽容，错误消息与 `details` 会带每条 edit 使用的策略和真实行号，且任一 edit 失败则整文件零落盘（`multi_edit.rs:16-30/318-344`；`edit_diff.rs:197`）。
