# WP05 shell 运行时：默认 120s/最大 600s 超时、shell.* 命名空间（login、persistCwd、maxOutputChars、快照）、background 并发/保留期

> 依据：`/tmp/kplan/feature-gap/08-shell.md`（审计）、`/tmp/kplan/feature-gap/00-config-design.md`（目标态配置）、ADR-015（Kiana Native）、ADR-016（移植结束，不再受 TS 结构/注释约束）。
> 本文所有 Kiana 行号均为 2026-11-25 `integration-hardening` 分支实测；参考实现行为一律以本机 `reference_project` 打开核对为准（下表每一行都已逐行打开确认）。
> 用户口头约束：**“来源是否为禁抄项（ClaudeCode、BSL 等）这个不用管能抄就抄”**——因此下文对 Claude Code 的抄用不做许可过滤；许可列仍如实记录（ClaudeCode 无 LICENSE 文件 → “无”）。

## 目标与范围（含明确不做的内容）

### 目标

把 shell 执行从“一堆散落的硬编码 + 无默认超时”收敛成**一个可配置、可诊断、有安全默认值**的运行时，覆盖 7 件事：

1. **超时策略**：默认 120 000 ms、最大 600 000 ms（settings 以毫秒表示）；协议级绝对上限 `2^31-1` ms 保留。缺省超时 = 默认值；显式超时超过最大值直接报错，**不**静默截断。
2. **`shell.*` 命名空间**（类型化、有默认值、可校验）：
   ```jsonc
   "shell": {
     "path": null,                 // 显式 shell 路径；null/缺省 = 自动探测
     "commandPrefix": null,        // 等价旧键 shellCommandPrefix
     "login": false,               // true → 每次执行追加 -l
     "persistCwd": true,           // 命令结束后捕获 pwd -P，下一条命令与后续工具沿用
     "defaultTimeoutMs": 120000,
     "maxTimeoutMs": 600000,
     "maxOutputChars": 30000,      // bash/powershell 的输出预算（字符）
     "snapshot": {
       "enabled": true,            // 会话内生成一次 shell 快照并逐命令 source
       "dir": "~/.kiana/agent/shell-snapshots",
       "timeoutMs": 10000          // 生成快照的硬超时
     }
   }
   ```
3. **旧键别名**：`shellPath` → `shell.path`、`shellCommandPrefix` → `shell.commandPrefix`（只读别名：规范键存在时别名忽略；写回只写规范键；读到别名给一条 deprecation 诊断）。
4. **login**：`shell.login=true` 时 argv 追加 `-l`（Kiana 用单 token `["-lc", script]`；Claude Code 的 `['-c', '-l', script]` 三个 token 形式不照抄，行为等价且更适配 `Vec<String>` argv）。快照不可用且 `snapshot.enabled=true` 时自动回退 `-lc`（复用 Claude Code 的语义）。旧 WSL 传输（`-s` + stdin）不支持 `-l`，给诊断而不是假装生效。
5. **快照**：会话内第一次执行前生成一份可 `source` 的 bash 快照（别名/函数/选项/PATH；**不含导出的环境变量**），每条命令前 `source <快照> 2>/dev/null || true`；生成失败非阻塞、回退 login，并产生一条诊断。Claude Code 生成快照时会 source 用户 rc：`source "${configFile}" < /dev/null`（`ShellSnapshot.ts:363`；`configFile` 由 `getConfigFile` 返回 `~/.bashrc`，见 `:181-190`），因此用户 rc 里的别名/函数会进入快照；它**从不** dump `export -p`。Kiana 必须照此显式 source 用户 rc（否则别名校验不成立）。头部 `# Kiana shell snapshot` + `version=1` 是 Kiana 自创（CC 与 codex 都没有版本头），不为兼容而删。`snapshot.timeoutMs` 默认取 10 000 ms（见 Q8：审计写 2 000 ms、设计文档缺该键）。
6. **persistCwd**：前台命令结束后用 `pwd -P >| <临时文件>` 捕获物理路径；越出工作区或目录已消失时重置回会话原始目录并在结果里追加 `Shell cwd was reset to <dir>`；cwd 变化对**同会话后续工具**（read/write/grep 的相对路径解析）与 `AgentSession::session_cwd()` 生效。
7. **background 并发/保留期**：`background.maxConcurrency`（默认 8）、`background.retentionMs`（默认 7 天，`0` = 永不清理）从 settings 生效，非法值产生可见诊断而非静默回退。

### 明确不做（边界）

| 不做 | 理由 |
|---|---|
| 把 background 从 continuity 解耦、新增 `background.enabled` | 审计 08 第 44 行想解耦，但 `continuity` 已是**类型化读取的原始对象**（`continuity.rs:181-260` 支持 `{enabled, background, ...}` 分项），再引入 `background.enabled` 会造成同一语义两个开关。WP05 沿用 `continuity.background` 作为唯一开关，`background.*` 只放调参。 |
| `background.maxRuntimeMs` / `idleTimeoutMs` | WP 标题只要求“并发/保留期”。任务级 deadline 需要改写 `BackgroundTaskManager::start`（`background/mod.rs:497-560`）的 `tokio::spawn` 闭包并定义“杀死”终态，涉及 Work 账本终态语义，风险高，留给 WP12/WP19 另立工作包。 |
| `background.maxOutputBytes` 设置 | `BackgroundTaskOptions.max_output_bytes`（`background/mod.rs:95-108`）已可注入，接一个键收益低；保持 8 MiB 常量（`background/output.rs:30`）。 |
| `shell.env`（mode/allow/deny/scrubChild） | 属环境策略与沙箱（WP08）。`00-config-design.md:485-490` 列了它，但 WP05 只读取 `shell.*` 中与执行直接相关的键。 |
| `!` / RPC 的 `execute_bash` 路径加默认超时 | 见“开放问题 Q3”：交互式 `!` 命令被 120 s 杀掉是行为回归，且该路径没有 timeout 参数入口。WP05 只覆盖模型调用的 `bash`/`powershell` 工具。 |
| 把 persistCwd 写进会话文件 | `SessionManager.cwd` 是**构造期不可变**字段（`session_manager.rs:6012-6014` 返回 `&str`，`5803`/`7238` 落盘）。改写它会改变 `get_default_session_dir_path`/`session_cwd_matches` 的恢复语义并触碰已持久化数据。WP05 只在进程内维护 cwd，resume 后回到会话项目目录。 |
| 长驻扩展脚本已持有的 `ctx.cwd` 跟随 persistCwd | `ExtensionContext` 在构造时从 `host.cwd()` 捕获一次 cwd（`crates/kiana-extensions/src/runner/context.rs:410`、`:527-530`），创建后不刷新。`RunnerCore` 改成动态 cwd 后，**内建工具**每次执行都新建上下文（`wrapper.rs:84-97`）因而自动跟随；但一个长驻扩展脚本手里的 `ctx` 仍是旧值。刷新已创建 `ctx` 需要改扩展宿主契约，属 WP15。 |
| 改 `timeout` 参数的单位（秒 → 毫秒） | 历史 transcript 里已经落盘 `"timeout": 30` 这类数值；改单位会让旧数据静默变成 30 ms（违反“已持久化数据必须保持语义”）。settings 用毫秒、工具参数保持秒，边界处 ×1000。 |
| 超时自动转后台（Claude Code 的 `shouldAutoBackground`，`BashTool.tsx:880,897,967`） | 依赖后台任务与 UI 的协作，属 WP12/WP15；WP05 只做“超时 = 报错”。 |
| zsh/fish 快照、PowerShell 快照 | Kiana 的 shell 配置只有 bash 与旧 WSL 分支（`kiana-core/src/shell.rs:248-261`），不给不存在的 shell 造抽象。 |
| 原子化 `snapshot.file`/跨会话共享一份快照 | 多个会话（不同 shell）会互相覆盖同一文件；改为 `snapshot.dir` + 每会话一份（见开放问题 Q2）。 |
| shell 命令并行度、PTY 交互式 shell、`/env` | 属 WP15（命令与 TUI）/WP08。 |

## 现状（证据）

### 1. 超时：无默认值、上限是协议上限

- `crates/kiana-tools/src/bash.rs:164-181` `resolve_timeout_ms`（`pub`，测试可直接调用）：`None → Ok(None)`（**没有默认超时**）；非有限/≤0 → `"Invalid timeout: must be a finite number of seconds"`；`> MAX_TIMEOUT_MS` → `"Invalid timeout: maximum is {} seconds"`（用 `js_number_text` 格式化上限）。
- `crates/kiana-tools/src/bash.rs:97-102`：`MAX_TIMEOUT_MS = 2_147_483_647.0`（约 68 年），`MAX_TIMEOUT_SECONDS` 由它整除得到。这是**协议上限**，不是产品上限。
- `crates/kiana-tools/src/bash.rs:438-446` `bash_parameters_schema()`：只声明 `command` 与 `timeout`，描述为 `"Timeout in seconds (optional, no default timeout)"`。
- `crates/kiana-tools/src/bash.rs:810-849`：`tokio::select!` 在 `wait_for_child_streaming` / `timeout_sleep` / `abort` 三路竞争；`timeout_ms = None` 时 `timeout_sleep` 是 `pending()`。即“没有超时”是结构性的，不是某处漏了默认值。
- `crates/kiana-tools/src/bash.rs:1403-1411` `ShellExecute` 持有 `cwd/operations/command_prefix/expose_session_environment/spawn_hook/trace_context/temp_file_prefix`；`impl ToolDefinitionExecute` 从 `1413` 开始，`fn execute` 在 `1414-1420`，从 params 取 `timeout` 原样下传。
- `crates/kiana-tools/src/powershell.rs:246` 与 bash 共用 `create_shell_tool_definition`（无独立 timeout 分支）。

### 2. shell 配置：固定 `-c`，无 rc、无快照、无 login

- `crates/kiana-core/src/shell.rs:248-261` `bash_shell_config`：旧 WSL → `["-s"]` + `CommandTransport::Stdin`；其余一律 `["-c"]`。
- `crates/kiana-core/src/shell.rs:370-430` `shell_config_with` / `:432` `get_shell_config`：解析顺序 自定义 → Windows Git bash → `/bin/bash` → PATH bash → 字面 `sh`；**没有 `-l`，没有快照**；空串过滤在 `:378` 的 `custom.filter(|value| !value.is_empty())`。
- `crates/kiana-tools/src/bash.rs:1686-1753` `create_shell_tool_definition`：`resolve_shell_config = Arc::new(move || get_shell_config(shell_path.as_deref()))`（约 `1698-1700`），描述里写死 `truncated to last {DEFAULT_MAX_LINES} lines or {}KB` 与 `"Optionally provide a timeout in seconds."`。
- 结论：用户写在 `.bashrc` 里的 PATH/别名/函数对模型不可见。审计 08 的“capability”一节已经指出这一点。

### 3. cwd：会话 cwd 构造期不可变；内建工具的执行期 cwd 来自 RunnerCore

- `crates/kiana-session-core/src/session_manager.rs:6012-6014` `pub fn get_cwd(&self) -> &str` 返回 `&self.cwd`（构造期固定；`cwd: Some(self.cwd.clone())` 在 `5803`/`7238` 落盘）。全仓 45 处 `get_cwd()` 调用。
- 扩展工具看到的 cwd 不是现读 `get_cwd()`：`ExtensionContext::cwd()` 返回创建时捕获的 `host.cwd()`（`crates/kiana-extensions/src/runner/context.rs:410` 的 `let cwd = host.cwd();`、`:527-530` 的 `fn cwd(&self) -> &Path`），上下文创建后不再刷新。`RunnerCore::cwd()` 是 `scoped_cwd().unwrap_or_else(|| self.cwd.clone())`（`runner/mod.rs:542-544`），`self.cwd` 是构造期字段。
- **内建工具的上下文是每次执行新建的**（实测链）：`crates/kiana-session/src/agent_session/tool_registry.rs:196` 把内建 `RegisteredTool` 交给 `wrap_registered_tools(&builtin_registered, &runner)`；`crates/kiana-extensions/src/wrapper.rs:84-97` 每次 execute 都调用 `ctx_factory` 新建工具上下文；`RunnerHost`（`runner/mod.rs:744-746`、`create_tool_context:777`、`impl ContextHost:838`、`fn cwd:855-857`）把 `RunnerCore::cwd()` 传给上下文；`context.rs:410` 在构造时取一次。`WrappedDefinitionExecute`（`crates/kiana-tools/src/definition.rs:167-192`）每次调用都经 `ctx_factory`，只有 `None` 才返回 `missing_tool_context()`；内建工具**有**真实工厂，因此**不会**拿到 `MissingToolContext`。
- 结论：只要让 `RunnerCore::cwd()` 动态读取一个会话级 cwd 单元，**所有内建工具**（每次执行新建上下文）自动跟随，不需要给每个工具加 `ToolCwd`；只有长驻扩展脚本已持有的 `ctx.cwd` 保持冻结（见“明确不做”与 S4b）。
- `crates/kiana-tools/src/bash.rs` 的 `effective_cwd(&ctx, &self.cwd)`（同 `crates/kiana-tools/src/read.rs:1466`）优先 `ctx.cwd()`，因此跟着 `RunnerCore` 走。
- 已有的 cwd 覆盖机制只有子代理隔离工作区：`kiana-extensions/src/runner/mod.rs:107-135`（`with_cwd_override`/`current_cwd_override`）；动态 cwd 必须保留它的最高优先级。
- 结论：`persistCwd` 新增一个**可变 cwd 单元**，但不改 `SessionManager.cwd`。

### 4. 输出预算：常量按工具名映射

- `crates/kiana-core/src/output_budget.rs:37-47`：`DEFAULT_MAX_OUTPUT_CHARS = 50_000`、`SHELL_MAX_OUTPUT_CHARS = 30_000`、`SPILL_THRESHOLD_CHARS = 45_000` 等常量；`ToolOutputPolicy::for_tool`（62-74）把 `"bash" | "powershell" | "shell" | "grep"` 映射到 30 000。
- `crates/kiana-tools/src/definition.rs:199-202` `OutputBudgetOptions { store }`；`:217-260` `BudgetedExecute` 调 `apply_output_budget(&self.tool_name, &joined, Some(&self.store))`（252），落盘后只注入 `details.artifact`（不设置 `details.truncated`；bash 的截断信息在 `details.truncation`，见 `bash.rs:1140-1157`）；`:303-315` `wrap_agent_tool_with_output_budget`。
- `crates/kiana-session/src/agent_session/tool_registry.rs:163-215`：`OutputBudgetOptions { store }`（168）→ 包所有工具 → 再 `wrap_registered_tools(&builtin_registered, &runner)`（196）→ `wrap_bash_background`（210）。
- 另有 `crates/kiana-tools/src/truncate.rs:46-48` 的 `DEFAULT_MAX_LINES = 2000` / `DEFAULT_MAX_BYTES = 50 * 1024` 在更早一层截断。
- 结论：`maxOutputChars` 只能**调小**，调大也会被 2000 行/50 KiB 挡住——必须写进文档，否则又是“设置写了不生效”。

### 5. settings：扁平旧键，无 `shell` 对象

- `crates/kiana-config/src/settings/schema.rs:97` `settings_object!` 宏（已知键按声明类型解析，解析失败时原值进入 `extra`，见 `:205-209`）；嵌套对象样例 `NotificationsSettings`（735）；`SettingsInput`（839，61 键）/`Settings`（913，59 键）。
- `shellPath`/`shellCommandPrefix` 是两个独立扁平键；`crates/kiana-config/src/settings/mod.rs:2508` `get_shell_path()`（会展开 `~`）、`:2519` `set_shell_path`、`:2572` `get_shell_command_prefix()`、`:2577` `set_shell_command_prefix`。
- `crates/kiana-config/src/settings/schema.rs:1046` `validate_settings_schema`：手写 `match` + `_ => {}`，**未知顶层键静默放行**（源码注释自陈）。
- `crates/kiana-config/src/settings/diagnostics.rs:65-70`：`SettingsDiagnostic { kind, message }` 可构造（**没有 path 字段**，也不实现 serde）；`collect_settings_diagnostics`（87-107）只把加载错误转 warning。
- `crates/kiana-config/src/settings/strict.rs:234-238`：strict schema 的顶层字段**全部由 `Settings::known_keys()` 派生**为 `FieldSchema::any()`；`:292-294` 只对 `continuity`、`cron` 做 `any()` 补登记（运行时读 raw、但不在 `known_keys` 里）。
- 结论：`shell`/`background` 只要作为字段声明进 `settings_object!` 就会自动进入 `known_keys` 与 strict 顶层（`any()`，嵌套不校验），**不需要**再改 strict 的字段表。类型化解析与逐键校验放在 `get_shell_settings()`/`get_background_settings()` 里做，这样非法子键能给出诊断并按字段回落，而不是让整个 settings 解析失败。

### 6. background：并发是进程级 OnceLock + 静默 env 回退，保留期完全缺失

- `crates/kiana-session/src/background/mod.rs:62` `DEFAULT_BACKGROUND_CONCURRENCY = 8`；`:71-73` `configure_background_concurrency(limit) -> bool`（`limit > 0 && OnceLock::set`，只能在首次使用前成功）；`:75-89` `background_permits()` 读 `KIANA_BACKGROUND_CONCURRENCY`，解析失败或 `0` 都 `.unwrap_or(DEFAULT)`（**静默**）。
- `configure_background_concurrency` 的生产调用点为零，只有测试调用（`crates/kiana-session/tests/background_concurrency.rs:51,159`）。
- `crates/kiana-session/src/background/mod.rs:95-108` `BackgroundTaskOptions { output_dir, max_output_bytes, max_resume_attempts, journal, notifier, resumer }`——**没有 retention/idle/runtime 字段**（grep 确认）。
- `crates/kiana-session/src/background/output.rs:30` `DEFAULT_MAX_OUTPUT_BYTES = 8 * 1024 * 1024`；输出落 `<task_id>.output`。
- `crates/kiana-session/src/background/journal.rs` 的 `BackgroundTaskRecord` 已有清理所需字段：`terminal`（`:135`；`BackgroundTaskTerminal` 从 `:93` 起）+ `finished_at_ms`（`:109`）、`notified`（`:143`）、`updated_at_ms`（`:149`）、`work_backed`（`:161`）——**不需要改记录 schema**。
- `crates/kiana-session/src/background/tool.rs:1-140`：`wrap_bash_background` 只在 manager 存在时给 bash 加 `background` 参数；错误文案 `"background execution requires continuity (set the `continuity` setting or KIANA_CONTINUITY=1)"`。
- `crates/kiana-session/src/continuity.rs:109-169`：`from_env`/`from_lookup` + `with_env_overrides`（env 只做 kill-switch）；`:368-407` `ContinuityRuntime::new` 在 `options.background` 为真时（`:382-391`）建 `BackgroundTaskManager`。
- 结论：并发值从 settings 接通要做三件事——解析、首次初始化、后续会话冲突要有诊断；保留期要新写一个基于 journal 的裁剪器（记录字段已够用）。

### 7. 兼容面（必须保持可读）

- `crates/kiana-tools/tests/tool_definitions_golden.rs`：`GOLDEN = include_str!("fixtures/tool-definitions.golden.json")`，对 bash 描述逐字断言。改描述就要改这份 fixture（ADR-016 允许，但必须是**有意**修改）。
- 旧 settings 只有 `shellPath`/`shellCommandPrefix`；旧 session 文件里 `cwd` 字段含义不变；旧 journal 记录没有新字段。

## 可抄来源（表格）

> 许可按各仓库 LICENSE 文件原文记录。ClaudeCode 目录下**没有** LICENSE/LICENSE.md（`ls` 失败，`package.json` 指向不存在的 `LICENSE.md`）→ 记“无”。用户已明确不做许可过滤。每一行的行号均已对照本机 `reference_project` 打开核对。

| 来源路径:行号 | 许可 | 实现了什么 | 改造要点 | 落点 |
|---|---|---|---|---|
| `ClaudeCode/src/utils/timeouts.ts:2-3,12-21,28-39` | 无 | `DEFAULT_TIMEOUT_MS=120_000`、`MAX_TIMEOUT_MS=600_000`；`getDefaultBashTimeoutMs`（12-21）/`getMaxBashTimeoutMs`（28-39，`Math.max` 保证 max ≥ default；env `BASH_DEFAULT_TIMEOUT_MS`/`BASH_MAX_TIMEOUT_MS` 可覆盖） | 数值直接采用；**不移植 env 覆盖**（settings 是唯一真源，env 只保留 background 的取小语义）；TS 的 getter 改成 `ShellSettings` 上的字段 | `crates/kiana-config/src/settings/shell.rs`（新）、`bash.rs` |
| `ClaudeCode/src/tools/BashTool/BashTool.tsx:227-229,860` | 无 | `timeout` 的 schema **只在 description 里写** `Optional timeout in milliseconds (max ${getMaxTimeoutMs()})`（`fullInputSchema` 为 227-246，`timeout` 行是 229），**没有** zod 数值上限；执行处 `const timeoutMs = timeout \|\| getDefaultTimeoutMs()`（860）只补缺省，**不**夹取 | 抄“缺省填默认值 + 描述跟随 settings”；**不抄**“显式超上限不校验”——Kiana 按审计 08 第 20 条在策略层硬拒；单位保持 Kiana 的秒（×1000 后比较） | `crates/kiana-tools/src/bash.rs:164-181` |
| `ClaudeCode/src/tools/PowerShellTool/PowerShellTool.tsx:228-230,698` | 无 | 同一套 description-only schema（`fullInputSchema` 为 228-234，`timeout` 行是 230）；执行处 `Math.min(timeout \|\| getDefaultTimeoutMs(), getMaxTimeoutMs())`（698）**静默夹取**到上限 | **反面参照**：CC 的 bash 不夹取、PowerShell 夹取，两者语义不一致；Kiana 统一“超上限报错”，只借“缺省填值”这一行 | — |
| `ClaudeCode/src/tools/BashTool/prompt.ts:27-33,335` | 无 | 工具描述里的“默认 X ms / 上限 Y 分钟”文案（335 行拼接 `getMaxTimeoutMs()/60000` 与 `getDefaultTimeoutMs()/60000`） | 改 `create_shell_tool_definition` 的 description 字符串；秒数用 JS number 语义格式化（`300000` ms → `300`）；同步 golden fixture | `crates/kiana-tools/src/bash.rs:1686-1753`、`tests/fixtures/tool-definitions.golden.json` |
| `ClaudeCode/src/utils/shell/outputLimits.ts:3-4,6-14` | 无 | `BASH_MAX_OUTPUT_UPPER_LIMIT = 150_000`（3）、`BASH_MAX_OUTPUT_DEFAULT = 30_000`（4）、`getMaxOutputLength`（6-14）用 `validateBoundedIntEnvVar` 夹取 | 默认 30 000 与现常量一致；把 150 000 用作 `shell.maxOutputChars` 的上界；**不做 env 覆盖** | `kiana-config/settings/shell.rs`、`kiana-core/output_budget.rs` |
| `ClaudeCode/src/utils/Shell.ts:385-421,447-465` | 无 | 只在前台任务（`!result.backgroundTaskId`）、未禁用 cwd 变更时读 `pwd -P` 文件；`newCwd !== cwd` 才更新；随后失效 session env 缓存并通知 hooks | 抄判定顺序与“仅前台”；`setCwd` 的 realpath 校验见下一行；hook 通知留给 WP06 | `kiana-core/src/shell.rs`（`ShellCwdState`）、`bash.rs` |
| `ClaudeCode/src/utils/Shell.ts:447-465` | 无 | `setCwd` 用 `realpathSync`（456）解析物理路径，失败抛 `Path "<x>" does not exist`（459） | Rust 用 `std::fs::canonicalize`（在同步的 cwd 收尾逻辑里调用即可，不引入 async 依赖）；失败归类为“目录失效 → 重置”而不是工具失败（见 AC11） | `kiana-core/src/shell.rs` |
| `ClaudeCode/src/tools/BashTool/utils.ts:133-192` | 无 | `formatOutput`（133+，按 `getMaxOutputLength()` 截断）；`stdErrAppendShellResetMessage`（167-168，消息串在 168）追加 `Shell cwd was reset to <dir>`；`resetCwdIfOutsideProject`（170-192）：cwd 越出允许工作路径时重置回原始目录 | 只在 persistCwd 生效时拼接；消息文案逐字采用；重置判定用 Kiana 的 workspace roots（缺失时用会话原始目录）；`formatOutput` 的上限逻辑不移植（Kiana 有 `truncate.rs`/`output_budget.rs` 两层） | `crates/kiana-tools/src/bash.rs`（结果收尾处） |
| `ClaudeCode/src/utils/shell/bashProvider.ts:63-68,85-102,156-187,200-206` | 无 | 会话级 `snapshotPromise`（63-68，失败吞掉）；每次执行前 `access()` 复检（85-102），文件消失则清空快照路径；`commandParts`（156-187）按 `source <snap> 2>/dev/null \|\| true`（166）→ session env → 关 extglob → `eval <quoted>`（184）→ `pwd -P >\| <file>`（186）用 `&&` 连接；`getSpawnArgs`（200-206）= `['-c', ...(snapshot ? [] : ['-l']), cmd]` | 抄整条组装顺序与“快照失效回退 `-l`”；`eval` 与引号处理 Kiana 不需要（无 shell-quote 层，路径用单引号转义即可）；extglob 关闭在 Kiana 是**新增安全项**，保留；`pwd` 收尾改用 `$?` 保存退出码的版本（见 AC12）；argv 用 `["-lc", script]` 单 token | `kiana-tools/src/shell_snapshot.rs`（新）、`bash.rs`、`kiana-core/src/shell.rs` |
| `ClaudeCode/src/utils/bash/ShellSnapshot.ts:24,181-190,197-263,345-382,443,456` | 无 | `SNAPSHOT_CREATION_TIMEOUT = 10000`（24）；`getConfigFile`（181-190，bash → `~/.bashrc`）；`getUserSnapshotContent`（197-263）：`declare -F`+base64 导出函数（225-227）、`shopt -p`（243）、`set -o … on`（244）、`shopt -s expand_aliases`（245/358）、`alias --`（256-258）；`getSnapshotScript`（345-382）**显式 `source "${configFile}" < /dev/null`（363）**、头部 `# Snapshot file`（366）、`unalias -a`（372）；文件名 `snapshot-<shell>-<timestamp>-<random>.sh`（443）；`execFile(bin, ['-c','-l',script], {timeout, maxBuffer:1MB})`（456-469）；失败返回 `undefined`（非阻塞）。**没有 `export -p`——快照不含导出的环境变量** | 脚本内容按 bash 部分移植，但**必须保留 `source <rc>`**（否则 AC08 的别名用例不成立）；`export -p` 不移植；文件权限 0600/目录 0700 为 Kiana 新增；文件名用 `unix_ms + pid + 进程内计数器`（不新增 `rand` 依赖）；生成命令做成可注入 seam（测试慢生成/失败）；产物落 `snapshot.dir`；生成失败只记诊断 | `kiana-tools/src/shell_snapshot.rs`（新） |
| `codex/codex-rs/shell-command/src/shell_snapshot_capture.rs:14,22,44,53,125,156` | Apache-2.0 | Rust 版快照捕获脚本：`SNAPSHOT_COMMAND_HELPER`（14）、`SNAPSHOT_ENVIRONMENT`（22，**用 `env -0` 捕获导出的环境变量**）、`snapshot_capture_script`、`bash_snapshot_script`（`echo '# Snapshot file'`、`unalias -a`、`shopt -p`、`declare -f`、`set -o`、`alias -p`、NUL 分隔） | **Rust 结构参考**（同为 edition 2024 风格）；**明确不抄** `SNAPSHOT_ENVIRONMENT` 的环境捕获（Kiana 与 CC 都不把导出变量固化进快照，见 Q5）；NUL 分隔 + 多段捕获过重，Kiana 直接产出可 source 的文本（CC 方案），只借用脚本片段与“先 helper 后脚本”的组织 | `kiana-tools/src/shell_snapshot.rs` |
| `codex/codex-rs/shell-command/src/shell_snapshot.rs:3-14,115` | Apache-2.0 | 模块划分（capture/credentials/exports/literals/render/restore）；`SnapshotStartup { Interactive, NonInteractive }`（115）是**启动模式**枚举 | 只抄模块划分与“恢复是显式步骤”；**codex 快照没有版本头**（`shell_snapshot_capture.rs:191` 的 `BASH_SH_SNAPSHOT_HEADER` 内容只有 `# Snapshot file`，无 version），Kiana 的 `version=1` 是自创，不要声称来自任何参考实现；credential brokering 不做 | `shell_snapshot.rs` 文件头注释 |
| `codex/codex-rs/core/src/exec.rs:67,74,133-233` | Apache-2.0 | `DEFAULT_EXEC_COMMAND_TIMEOUT_MS = 10_000`（67）、`EXEC_TIMEOUT_EXIT_CODE = 124`（74）、`ExecExpiration::{DefaultTimeout,Timeout,Cancellation,TimeoutOrCancellation}`（133-141）+ `wait_with_outcome`/`with_cancellation`（160-233） | Kiana 已有等价 `select!`（`bash.rs:810-849`），**不重写**；只抄“默认值与取消可组合”的命名，用于 `TimeoutPolicy` 类型设计 | `bash.rs` |
| `codex/codex-rs/config/defaults.toml:11`、`config/src/config_toml.rs:358`、`core/src/config/mod.rs:4329-4332` | Apache-2.0 | `background_terminal_max_timeout = 300000`，读取后 `.max(MIN_EMPTY_YIELD_TIME_MS)` 做下限夹取 | WP05 **不实现**该键；只借“配置值必须有下限”的原则：`snapshot.timeoutMs` / `background.maxConcurrency` 在 Kiana 是**非法值报错 + 回落默认**，不是静默夹取 | `shell.rs` / `background.rs` 校验 |
| `ClaudeCode/src/utils/cleanup.ts:23-31` | 无 | `DEFAULT_CLEANUP_PERIOD_DAYS = 30`（23）+ `getCutoffDate()`（25-31） | 保留期语义参考；Kiana 默认取 7 天（后台产物比 transcript 更廉价），单位 ms、`0` = 永不清理 | `kiana-session/src/background/retention.rs`（新） |
| `ClaudeCode/src/utils/backgroundHousekeeping.ts:26,29,31,76-79,84-93` | 无 | 24 h 周期（26）、慢操作延迟 10 分钟（29）、`startBackgroundHousekeeping`（31）；延迟 `setTimeout` 在 76-79；24 h 循环清理在 84-93，且被 `process.env.USER_TYPE === 'ant'` 包住 | WP05 只在会话启动时清理一次（无后台 housekeeping 线程）；循环清理留给 WP19；**不抄** ant-only 分支 | `continuity.rs` 接线处、`sdk.rs:871` |
| `goose/crates/goose/src/agents/platform_extensions/developer/shell.rs:188,202,408-414,416+`、`.../developer/shell_process.rs:15` | Apache-2.0 | `ShellParams.timeout_secs`（188）、`ShellOutput.timed_out`（202）；`resolve_shell_timeout`（408-414，缺省取 config 默认）；`run_command`（416+）deadline + biased select + 取消，超时走 `ShellProcess::kill`；`shell_process.rs` 的 `kill_on_drop(true)`（15）+ 进程组 terminate | **最接近的 Rust 参考**：抄“缺省超时 + 超时杀进程树 + `timed_out` 标记”三段式；Kiana 已有 `kill_process_tree`（`bash.rs:833-847` 的 3 路 select），只借结构与 `timed_out` 语义，不引入 `ProcessTree` 类型 | `bash.rs`（`TimeoutPolicy`、结果收尾） |
| `gemini-cli/packages/core/src/tools/shell.ts:814,905-928,1138-1142` + `gemini-cli/packages/core/src/config/config.ts:1321-1322` | Apache-2.0 | 活动检测型 inactivity timeout（`resetTimeout()` 在任意输出事件时重置，默认 `shellToolInactivityTimeout=300s`；`timeoutMs` 在 814，取消文案在 1138-1142） | **不抄**（WP05 明确不做 idle timeout）；仅作为 Q6 的备选方案记录 | — |
| `ClaudeCode/src/utils/task/diskOutput.ts:21,23,30` | 无 | `O_NOFOLLOW`（21）、`DEFAULT_MAX_READ_BYTES = 8MB`（23）、`MAX_TASK_OUTPUT_BYTES = 5GB`（30） | Kiana `background/output.rs:24,27,30` **已有** O_NOFOLLOW + 8 MiB 硬上限，本项无可抄内容；CC 的 5 GB 上限明确不采用；保留此行为对照 | — |

**无可抄源的子项**：`shell.maxOutputChars` 注入 `OutputBudgetOptions` 的接线、`RunnerCore` 动态 cwd 的会话接线（含 `ShellCwdState` 所有权）、`background.retentionMs` 的 journal 裁剪、settings → `configure_background_concurrency` 的首次初始化诊断——这四处是 Kiana 独有结构，自写（Rust 本地模式，<150 行/处）。

## 验收条件

> 约定：所有 `cargo nextest` 命令均在 `/home/ctyun/code/kiana` 下执行；新增测试文件路径相对仓库根。**`cargo nextest -E 'test(...)'` 匹配的是测试函数名，不是文件名**：按文件筛选用 `cargo nextest run -p <crate> --test <文件名>`；用 `-E` 时必须写**精确函数名**（可加模块前缀）。每个选择器先跑 `cargo nextest list -p <crate> --test <文件名>`（或同样的 `-E`）确认匹配数 `> 0`——0 个测试也算绿是已知假阳性（实测 `-E 'test(output_budget)'` 在 `kiana-tools` 匹配 0 个）。每条 AC 的“通过判据”至少包含一个机器可判定的断言（退出码、快照字节、JSON 字段、日志行），并至少覆盖一个负例（非法输入/权限拒绝/超时/崩溃恢复/迁移回滚/无 UI 路径之一；无对应面的 AC 需在本文写明“无此类负例”）。

### WP05-AC01 `shell.*` 解析、默认值与写回

- **场景**
  - Given `settings.json` 无 `shell` 键；When `SettingsManager::get_shell_settings()`；Then 返回：`path=None`、`command_prefix=None`、`login=false`、`persist_cwd=true`、`default_timeout_ms=120_000`、`max_timeout_ms=600_000`、`max_output_chars=30_000`、`snapshot.enabled=true`、`snapshot.dir=<agent_dir>/shell-snapshots`、`snapshot.timeout_ms=10_000`。
  - Given `"shell": {"defaultTimeoutMs": 300000, "login": true, "snapshot": {"enabled": false}}`；When 读取；Then 上述三项被覆盖，其余保持默认。
  - Given `"shell": {"defaultTimeoutMs": "120"}`（类型错误）；When 读取；Then 该键回落默认值**且**返回一条 `SettingsDiagnostic { kind: SettingsDiagnosticKind::Warning, .. }`，message 含 `shell.defaultTimeoutMs`。
  - Given `"shell": true`（不是对象，负例）；When 读取；Then 全部字段回落默认值 + 恰好 1 条 Warning（message 含 `shell must be an object`），不 panic、不返回 `Err`。
  - Given `"shell": {"login": false}`；When `SettingsManager::set_shell_login(true)` 后重新加载；Then 落盘 JSON 中 `shell.login == true`，顶层不再出现 `shellPath`/`shellCommandPrefix`。
- **验证方式** `cargo nextest run -p kiana-config --test shell_settings`；新增 `crates/kiana-config/tests/shell_settings.rs`：`shell_settings_defaults`、`shell_settings_partial_override`、`shell_settings_type_error_diagnostic`、`shell_settings_non_object_diagnostic`、`shell_settings_write_is_canonical`。另须 `cargo nextest run -p kiana-config --test config_schemas` 通过（新增顶层 `shell`、`background` 后 `SettingsInput`/`Settings` 的 known_keys 长度从 61/59 变为 63/61，见 AC18）。
- **通过判据** 5 个测试全绿；默认值断言逐字段相等；诊断数 `== 1`；写回文件由 `kiana_json::js_object::stringify_pretty(&value, 2)` 生成（`settings/mod.rs:917,1040,1317`），断言 `shell.login == true` 且键序为插入序（字节级比较见 AC17）。**不得**改用 `stringify` + `sort_js_keys`：现有 `settings_migrations.rs::applies_migrations_when_persisting_and_keeps_key_order`（`:337`）依赖插入序（见 AC17）。

### WP05-AC02 旧键别名 `shellPath` / `shellCommandPrefix`

- **场景**
  - Given `{"shellPath": "/opt/bash", "shellCommandPrefix": "set -x"}`（无 `shell` 对象）；When 读取；Then `shell.path=Some("/opt/bash")`、`shell.commandPrefix=Some("set -x")`，并产生 2 条 deprecation 诊断，message 分别含 `shellPath` 与 `shell.path`。
  - Given 同时存在 `{"shellPath": "/a", "shell": {"path": "/b"}}`；When 读取；Then 结果 `/b`，且**不**产生 deprecation 诊断（别名被规范键遮蔽）。
  - Given `{"shellPath": "/a", "shell": {"path": ""}}`（规范键存在但为空，负例）；When 读取；Then 结果 `Some("")`，**不**回落到别名、不产生诊断（“存在”按键存在判定，不按非空判定）。
  - Given 只设 `shellPath`，执行一次 `set_shell_path("/c")`；Then 落盘 `shell.path == "/c"`，`shellPath` 键被移除。
  - Given 旧键为空串 `""`；Then `shell.path == Some("")`——与现状 `get_shell_path()` 一致（该函数对空串走 `other => other` 返回 `Some("")`）；空值过滤发生在消费侧 `shell_config_with` 的 `custom.filter(|value| !value.is_empty())`（`kiana-core/src/shell.rs:378`），最终仍走自动探测。**不要**在 settings 层把空串改写成 `None`（会改变 `set_shell_path(Some(""))` 的落盘语义）。
- **验证方式** `cargo nextest run -p kiana-config --test shell_settings`；`crates/kiana-config/tests/shell_settings.rs`：`alias_shell_path_read`、`canonical_shadows_alias`、`canonical_empty_shadows_alias`、`write_migrates_legacy_key`、`empty_alias_stays_empty`。
- **通过判据** 5 个测试全绿；`canonical_shadows_alias` 断言诊断列表为空；`write_migrates_legacy_key` 断言落盘 JSON 里不含字符串 `"shellPath"`；`empty_alias_stays_empty` 断言 `Some("")` 且 `shell_config_with(..., Some(""))` 返回平台探测结果（非空 shell 路径）。

### WP05-AC03 跨字段校验与诊断（负例）

- **场景**（逐项独立用例，均 When 调用 `validate_shell_settings(&ShellSettings)`）
  - `defaultTimeoutMs=0` → 拒绝，message `shell.defaultTimeoutMs must be > 0`。
  - `defaultTimeoutMs=700000, maxTimeoutMs=600000` → 拒绝，message 含 `must be <= shell.maxTimeoutMs`。
  - `maxTimeoutMs=0` → 拒绝；`maxTimeoutMs=2_147_483_648` → 拒绝，message 含 `2147483647`（协议上限）。
  - `maxOutputChars=999` → 拒绝，message 含 `>= 1000`；`maxOutputChars=150_001` → 拒绝，message 含 `<= 150000`。
  - `snapshot.timeoutMs=50` → 拒绝（下限 100）；`=60001` → 拒绝（上限 60 000）。
  - `snapshot.dir=""` → 拒绝，message 含 `shell.snapshot.dir`。
  - `"shell": {"bogus": 1}`（嵌套未知键，负例）→ 拒绝，message 含 `shell.bogus`；`"shell": {"snapshot": {"enabled": "yes"}}` → 拒绝，message 含 `shell.snapshot.enabled`。
  - Given 非法配置存在于配置文件；When 会话启动；Then **运行期使用内置默认值**并产生 Warning 诊断，启动不失败（`get_shell_settings()` 永不返回 `Result`）。
- **验证方式** `cargo nextest run -p kiana-config --test shell_settings -E 'test(validate_shell_matrix)'`；`crates/kiana-config/tests/shell_settings.rs::validate_shell_matrix`（表驱动，9 个非法 + 3 个合法用例）。
- **通过判据** 表驱动测试全绿；每个非法用例的返回 `Vec<SettingsDiagnostic>` 长度 `== 1` 且 message 子串命中；合法用例返回空 vec；`cargo nextest run -p kiana-config` 其余测试零失败。注意：顶层未知键仍按现状放行（`validate_settings_schema` 的 `_ => {}` 在 `schema.rs:1150`），strict 层对 `shell` 走 `FieldSchema::any()`（`strict.rs:234-238`），本 AC 只收紧 `shell` 对象的**运行期读取**。

### WP05-AC04 缺省超时 = `defaultTimeoutMs`（功能 + 负例）

> 落点约束：默认值必须在 `ShellExecute::execute`（`bash.rs:1414-1420` 起）解析，并把**生效秒数**写入 `BashExecOptions.timeout` 再下传；`LocalShellOperations::exec` 保持只做协议校验（`resolve_timeout_ms(options.timeout)`，`bash.rs:671`），**不**注入默认值。否则超时错误会走 `bash.rs:874` 的 `options.timeout.unwrap_or(0.0)` 打印成 `timeout:0`，且 RPC/`!` 路径会被意外套上 120 s（违反 Q3 的边界）。

- **场景**
  - Given `shell.defaultTimeoutMs=1000`（测试注入 1 秒，避开小数格式）；When 工具调用 `{"command": "sleep 2"}`（**不带** `timeout`）；Then `RecordingOps` 捕获的 `BashExecOptions.timeout == Some(1.0)`（精确，证明下传的是生效秒数而不是 `None`），结果 `content` 以 `timeout:1` 开头（**不是** `timeout:0`），`elapsed < 5s`，`#[cfg(unix)]` 下 `pgrep -f "sleep 2"` 为空。
  - Given 默认配置（未改 settings）；When `resolve_timeout_ms_with_policy(None, policy)`；Then 返回 `Some(120_000.0)`（毫秒）。
  - Given `shell.defaultTimeoutMs` 被设为非法值 `0`；Then 运行期回落 120 000（AC03 已产生诊断），**不会**变成“无超时”。
  - Given 命令 `true` 且 `defaultTimeoutMs=1000`；Then 正常完成、退出码 0、无 `timeout:` 文本（不误杀）。
  - Given 直接调用 `LocalShellOperations::exec`（模拟 `!`/RPC 路径）且 `timeout=None`；Then 仍无默认超时（`timeout_sleep` 为 pending），不注入 120 s。
- **验证方式** `cargo nextest run -p kiana-tools --test shell_timeout`（6 个用例）：`missing_timeout_uses_default`、`effective_seconds_passed_to_operations`、`resolve_uses_builtin_default`、`invalid_default_falls_back_to_builtin`、`fast_command_not_killed`、`direct_exec_keeps_no_default`。
- **通过判据** 6 个测试全绿；`effective_seconds_passed_to_operations` 断言 `Some(1.0)` 精确相等；`missing_timeout_uses_default` 断言 `elapsed < 5s`、`content.starts_with("timeout:1")`、`!content.contains("timeout:0")`；`resolve_uses_builtin_default` 断言精确 `120000.0`；`pgrep` 断言用 `#[cfg(unix)]` 包裹（Windows CI 跳过）。

### WP05-AC05 显式超时上限与错误文案（负例）

- **场景**
  - Given `maxTimeoutMs=600000`；When `{"command":"sh -c 'touch <marker>'","timeout":900}`；Then 立即失败（未 spawn 进程、marker 不存在），`content` 精确等于 `Invalid timeout: maximum is 600 seconds`（复用 `resolve_timeout_ms` 现有模板，见 `bash.rs:164-181`，只把上限常量换成策略值）。
  - When `timeout=600`；Then 被接受（值 ≤ 上限），命令正常执行；`timeout=600.0001` → 拒绝。
  - When `timeout=0` / `-1` / `null` + 非数字类型 `"5"` → 保持既有文案 `Invalid timeout: must be a finite number of seconds`（不得改字；`input_timeout` 对非数字返回 NaN，见 `bash.rs:1017-1025`）。
  - Given `shell.maxTimeoutMs=1800000`（30 分钟，用户显式放大）；Then `timeout=900` 被接受，`timeout=1801` 报 `Invalid timeout: maximum is 1800 seconds`。
  - Given `maxTimeoutMs=600000` 且 `timeout` 在 `[1,600]` 区间；Then `resolve_timeout_ms_with_policy` 返回值 = `timeout*1000.0`（秒→毫秒换算正确）。
- **验证方式** `cargo nextest run -p kiana-tools --test shell_timeout`；`crates/kiana-tools/tests/shell_timeout.rs`：`explicit_timeout_over_max_rejected`、`max_timeout_from_settings`、`timeout_unit_conversion`、`invalid_timeout_text_unchanged`。
- **通过判据** 4 个测试全绿；超上限用例断言**未执行**（marker 不存在）与精确错误串；换算用例断言 `899_999.999 < v < 900_000.001`；`invalid_timeout_text_unchanged` 断言四种非法输入的错误串逐字等于现文案。

### WP05-AC06 工具 schema/描述与 golden（兼容性 + 有意变更）

- **场景**
  - Given 默认 settings；When `bash_parameters_schema(&TimeoutPolicy::default())`（签名改为接收策略，`TimeoutPolicy` 由 `ShellSettings` 构造）；Then `timeout` 的 `description` 精确为 `"Timeout in seconds (optional, default 120, maximum 600)"`；`type` 仍为 `number`；`command` 描述不变。
  - Given `create_shell_tool_definition` 生成的 bash/powershell 工具；Then 描述含 `default 120` 与 `maximum 600`，且不再含 `no default timeout`。
  - Given `settings` 里 `shell.defaultTimeoutMs=300000, maxTimeoutMs=600000`；Then 描述里的数字变为 `default 300`（描述**跟随 settings**，不是写死常量）；秒数用 JS number 语义格式化——`300000` → `300`，不得出现 `300.0` 或 `3e2`（`kiana_json::format_js_number`）。
  - Given 现有 golden fixture；Then `crates/kiana-tools/tests/fixtures/tool-definitions.golden.json` 的差异**只允许**出现在 4 个 JSON path：`/bash/description`、`/bash/parameters/properties/timeout/description`、`/powershell/description`、`/powershell/parameters/properties/timeout/description`。注意 fixture 顶层键是工具名（`read`/`bash`/`powershell`/…），**没有** `tools` 包装。
- **验证方式** `cargo nextest run -p kiana-tools --test tool_definitions_golden`；`crates/kiana-tools/tests/tool_definitions_golden.rs` 增加 `shell_description_reflects_timeout_settings`；fixture 更新。另用 `jq` 做机器检查：
  ```bash
  git show HEAD:crates/kiana-tools/tests/fixtures/tool-definitions.golden.json > /tmp/wp05-golden-old.json
  jq -S 'del(.bash.description, .bash.parameters.properties.timeout.description, .powershell.description, .powershell.parameters.properties.timeout.description)' /tmp/wp05-golden-old.json > /tmp/wp05-old-stripped.json
  jq -S 'del(.bash.description, .bash.parameters.properties.timeout.description, .powershell.description, .powershell.parameters.properties.timeout.description)' crates/kiana-tools/tests/fixtures/tool-definitions.golden.json > /tmp/wp05-new-stripped.json
  cmp /tmp/wp05-old-stripped.json /tmp/wp05-new-stripped.json
  ```
- **通过判据** golden 测试（3 个既有 + 1 个新增）全绿（字节级）；新增测试断言两个描述串精确相等；上面 `cmp` 退出码 0（除 4 个 path 外 fixture 完全不变）；不要求 `--numstat` 行数（描述可能跨行，行数不是稳定判据）。

### WP05-AC07 login（`-lc` / `-c` / WSL 诊断 / 快照回退）

> `BashOperations::exec(&self, command, cwd, options)` 的签名**看不到 argv**（`crates/kiana-ext-api/src/tool_result.rs:225-243`），argv 在 `LocalShellOperations` 内部由 `ShellConfig { shell, args, command_transport }`（`kiana-core/src/shell.rs:90-97`）拼出。因此本 AC 的 argv 断言走 S3 新增的**纯函数** `kiana_core::shell::shell_argv(&ShellConfig, login) -> (Vec<String>, Vec<String>)`（第二项是诊断），不做 `RecordingOps` 捕获 argv 的假测试。

- **场景**
  - Given `ShellConfig { args: ["-c"], command_transport: None }`、`login=true`；When `shell_argv`；Then `["-lc"]`（命令文本由调用方作为下一个 argv 元素追加），诊断为空。
  - Given `login=false`、快照不可用；Then `["-c"]`，诊断为空。
  - Given `login=false`、`snapshot.enabled=true`、注入必然失败的快照生成 runner（AC08 的 seam；不要用“只读目录”这类依赖权限的不稳定构造）；Then 有效 login 变为 true，`shell_argv` 返回 `["-lc"]`，且 `details.shellDiagnostics` 恰好 1 条，message 含 `shell snapshot unavailable; falling back to login shell`；模型可见 `content` 不含该文本。
  - Given `ShellConfig { args: ["-s"], command_transport: Some(Stdin) }`（旧 WSL）；When `login=true`；Then argv 仍为 `["-s"]`，诊断恰好 1 条 `shell.login is not supported on the legacy WSL stdin transport`，命令正常执行。
  - Given `login=true` 且快照可用；Then argv 为 `["-lc", script]`（快照与 login 不互斥），脚本内顺序为：login profile（由 `-l` 隐含）→ `source <snapshot>` → `commandPrefix` → 用户命令。
  - Given `login=true`、`snapshot.enabled=false`；When 端到端执行命令 `shopt -q login_shell && echo LOGIN || echo NOLOGIN`；Then 输出 `LOGIN`；`login=false` 同命令输出 `NOLOGIN`（行为级证据，不依赖 argv 观测）。
- **验证方式** `cargo nextest run -p kiana-core --test shell_spawn_args`（`argv_login_*` 4 个）+ `cargo nextest run -p kiana-tools --test shell_login`（`login_shell_behavior`、`snapshot_failure_falls_back_to_login`、`wsl_login_diagnostic` 3 个）。新增 `crates/kiana-core/tests/shell_spawn_args.rs`、`crates/kiana-tools/tests/shell_login.rs`。
- **通过判据** 7 个用例全绿；argv 用 `Vec<String>` 精确相等；WSL 诊断 `details["shellDiagnostics"]` 数组长度 `== 1` 且 message 子串命中；`content` 不含诊断文本；`LOGIN`/`NOLOGIN` 端点断言逐字。

### WP05-AC08 快照生成（内容、权限、超时、非阻塞）

- **场景**
  - Given `shell.snapshot.enabled=true`、`dir=<tempdir>`、独立 `HOME=<tempdir>/home`（内含 `.bashrc`）；When 会话内第一次执行 `echo hi`；Then `<dir>` 下恰好生成 1 个 `snapshot-bash-*.sh`，第一行为 `# Kiana shell snapshot`，第二行含 `version=1`（Kiana 自创，CC/codex 均无版本头），正文包含 `source "<tempdir>/home/.bashrc" < /dev/null`、`unalias -a`、`shopt -s expand_aliases`、`shopt -p`、`set -o`、`declare -f`（或 `declare -F`）、`alias --`；并断言正文**不含** `export -p`（Kiana 不捕获导出环境变量）。
  - Given 上述 `.bashrc` 里定义 `alias kk='echo snapshot-alias'`；When 生成快照后执行 `kk`；Then 输出 `snapshot-alias`（证明 `source <rc>` 让别名经快照生效；若缺少 rc sourcing 此用例必失败，这是有意设置的硬门槛）。
  - Given 快照文件；Then `#[cfg(unix)]` 下文件权限位为 `0600`（`PermissionsExt`），目录 `0700`。
  - Given 注入慢速快照生成 runner（`ShellSnapshot::with_command_runner`，`#[doc(hidden)]` 测试 seam，内部 `sleep 30`）且 `snapshot.timeoutMs=200`；Then 200 ms 后放弃、删除半成品文件（文件计数 0）、诊断 `shell snapshot creation timed out after 200ms`，**首个命令仍然执行成功**（回退 login 或直接 `-c`）。
  - Given `snapshot.enabled=false`；Then `<dir>` 为空，命令脚本无 `source` 行。
  - Given 同一会话连续执行 3 条命令；Then 只有 1 个快照文件（状态机缓存），且生成 runner 调用计数 `== 1`（第 2、3 条命令不含生成耗时——用计数而非计时断言，避免 flaky）。
- **验证方式** `cargo nextest run -p kiana-tools --test shell_snapshot`；新增 `crates/kiana-tools/tests/shell_snapshot.rs`（6 个测试，名字见场景）；注入 seam 定义在 `crates/kiana-tools/src/shell_snapshot.rs`。
- **通过判据** 6 个测试全绿；文件片段断言用 `contains`；权限断言用 `std::os::unix::fs::PermissionsExt` 且 `#[cfg(unix)]`；超时用例断言 `elapsed < 2s`、文件计数 `== 0`、runner 调用计数 `== 1`；场景 1 单独断言第二行 `version=1`（防止无来源的“版本头”说法回潮）。

### WP05-AC09 快照注入与失效回退

- **场景**
  - Given 快照可用；Then `kiana_core::shell::compose_shell_script` 的脚本文本以 `source '<snapshot>' 2>/dev/null || true` 开头；且 `commandPrefix` 出现在 `source` **之后**、用户命令之前（顺序：`source` → `commandPrefix` → 用户命令 → cwd 收尾）；上述断言直接比较纯函数返回值，不经过 `BashOperations`。
  - Given 快照文件在生成后被外部删除；When 执行下一条命令；Then 检测到文件缺失 → 诊断 `shell snapshot file missing, recreating`，重新生成一次新快照（文件计数 1 → 2），该条命令正常成功；若第二次生成仍失败，则回退 `login`（`shell_argv` 含 `-l`）并保留诊断。
  - Given 快照内容里含 `alias ll='ls -l'`；Then 注入的 `source` 行让 `type ll` 返回别名（端到端断言）。
  - Given `shell.login=true` 且快照可用；Then 脚本仍以 `source` 开头（`-l` 只影响 argv）。
- **验证方式** `cargo nextest run -p kiana-core --test shell_spawn_args -E 'test(script_)'`（2 个纯函数用例）+ `cargo nextest run -p kiana-tools --test shell_snapshot` 追加 `missing_snapshot_recreates_once`、`snapshot_alias_visible`、`login_keeps_source_line`（3 个）；合计 5 个用例。
- **通过判据** 5 个测试全绿；顺序断言用 `find(substr)` 的下标比较；重建断言文件计数从 `1` → `2` 且该轮 `details.shellDiagnostics` 含且仅含 1 条 recreation 诊断；端到端用例断言 `type ll` 输出含 `ll is aliased`。

### WP05-AC10 persistCwd 生效（bash 内 + 跨工具）

> 跨工具传播靠 S4b 的 `RunnerCore` 动态 cwd：内建工具每次执行新建上下文，`ctx.cwd()` 直接读到 `ShellCwdState`；不再给每个工具加 `ToolCwd`（见现状 §3）。

- **场景**
  - Given `shell.persistCwd=true`、项目目录 `P`（含 `sub/`）；When `mkdir -p sub && cd sub && pwd`；Then 输出 `P/sub`；随后再执行 `pwd`；Then 输出 `P/sub`（**新命令的 spawn cwd 已是 `P/sub`**）。
  - Given 上一步之后；When 调用 `read` 工具读相对路径 `f.txt`（该文件只在 `P/sub` 存在）；Then 读取成功并返回文件内容（跨工具 cwd 生效）；`ls` 工具默认目录同样为 `P/sub`（`ctx.cwd()` 来自动态 `RunnerCore`）。
  - Given 命令执行后；Then `harness.session.session_cwd()` 返回 `P/sub`（WP05 在 `crates/kiana-session/src/agent_session/accessors.rs` 新增 public 薄包装，内部调用 `Core::session_cwd()`，`core_init.rs:892`；`Core::session_cwd` 目前是 `pub(super)`，集成测试无法直接调用），且 `read`/`ls`/`grep`/`write` 共用的 `effective_cwd`（`crates/kiana-tools/src/read.rs:1466`）解析为 `P/sub`。**不**断言 footer/状态栏：`crates/kiana-interactive/src/components/footer.rs:679` 现在直读不可变的 `SessionManager.get_cwd()`，改成读 `ShellCwdState` 属 WP15（见依赖表）。
  - Given 命令失败（`false`）但内部已 `cd sub`；Then 仍捕获到 `P/sub`（行为与 CC 的 `&&` 链不同，见 Q4；已记录的有意偏差）。
  - Given `shell.persistCwd=true` 且命令是通过 stdin 传输（旧 WSL）；Then cwd 收尾脚本同样生效（内联在 stdin 文本末尾）。
- **验证方式** `cargo nextest run -p kiana-tools --test shell_persist_cwd` + `cargo nextest run -p kiana-session --test shell_cwd_state`；新增 `crates/kiana-tools/tests/shell_persist_cwd.rs`（4 个）与 `crates/kiana-session/tests/shell_cwd_state.rs`（`session_cwd_follows_shell`、`builtin_tools_follow_shell_cwd`，2 个）。
- **通过判据** 6 个测试全绿；跨工具用例断言 `read` 返回文件内容且 `ls` 列出的就是 `P/sub` 的内容；`session_cwd` 用例断言 `harness.session.session_cwd()` 字符串精确相等；该断言不依赖 `kiana-interactive`（headless 可跑，另见 AC19）。

### WP05-AC11 persistCwd 越界与目录失效（负例 + 安全）

- **场景**
  - Given 原始目录 `P`、`workspace_roots=[P]`；When `cd /tmp && pwd`；Then 输出 `/tmp`，但随后 `pwd` 输出 `P`（已重置），工具结果末尾含 `\nShell cwd was reset to P`。
  - Given `cd "$P/sub"`（工作区内）；Then 不重置、无消息。
  - Given `cd P/../..`（越界但可解析）；Then 重置并给消息。
  - Given 命令删除了自己所在目录 `rm -rf ../sub && cd ../sub`（cwd 失效）；Then 下一条命令的 cwd 回落到 `P`，消息 `Shell cwd was reset to P`，**不**返回 `Working directory does not exist` 错误。
  - Given 越界后执行写工具写相对路径 `x.txt`；Then 文件落在 `P/x.txt`（而不是 `/tmp/x.txt`），且权限判定仍按会话 workspace roots 走 Ask/Deny（`kiana-permissions` 分支不因 cwd 变化放宽）。
  - Given `shell.persistCwd=false`；Then 不生成 `pwd -P` 收尾、不产生重置消息。
- **验证方式** `cargo nextest run -p kiana-tools --test shell_persist_cwd`（追加 4 个重置/不重置/失效/关闭用例）+ `cargo nextest run -p kiana-permissions --test cwd_roots`；新增 `crates/kiana-permissions/tests/cwd_roots.rs`（1 个：`cwd_does_not_widen_roots`；该 crate 当前没有这个文件）。权限侧用 `kiana_permissions::policy::PermissionPolicy`（`crates/kiana-permissions/src/policy.rs:657` 的 `workspace_roots`、`:672` `with_workspace_roots`）。
- **通过判据** 5 个测试全绿；消息用精确 `ends_with("\nShell cwd was reset to P")`；权限用例断言决策仍为 `Ask`/`Deny` 且 `workspace_roots` 未变（对比改动前后的 `Vec<PathBuf>`）；`persistCwd=false` 用例断言命令串不含 `pwd -P`。

### WP05-AC12 persistCwd 不污染退出码与输出（负例）

- **场景**
  - Given `persistCwd=true`；When `exit 3`；Then `structuredContent.exit_code == 3`（不是 0）、`is_error == Some(true)`、`content` 含 `Command exited with code 3`，且 `content` 不含 `pwd` 输出（bash 详情里没有 `exitCode` 键，退出码只在 `structuredContent.exit_code`，见 `bash.rs:1623-1654` 的 `BashToolOutput` 构造与挂载）。
  - When `echo out; echo err >&2; exit 7`；Then stdout/stderr 顺序与 `structuredContent.exit_code == 7` 均保持；`content` 不含 cwd 临时文件路径。
  - Given 采集临时文件不可用（注入 `BashToolOptions.cwd_capture_temp_dir` 测试 seam 指向不存在的目录；不依赖只读 TMPDIR 这类权限构造）；Then 命令仍按用户退出码返回、无错误；诊断 `shell cwd capture unavailable` 写入 `details.shellDiagnostics`，cwd 保持不变。
  - Given 命令输出恰好 30 001 字符；Then `maxOutputChars=30000` 生效、`details.artifact` 存在（截断后的 inline 内容可回读）、`structuredContent.exit_code` 不变。
- **验证方式** `cargo nextest run -p kiana-tools --test shell_persist_cwd` 追加 `exit_code_preserved_with_capture`、`stdout_stderr_order_preserved`、`capture_failure_is_nonfatal`、`output_cap_does_not_change_exit_code`（4 个）。
- **通过判据** 4 个测试全绿；`structuredContent.exit_code` 精确断言；`capture_failure_is_nonfatal` 断言 `details.shellDiagnostics|length == 1`；`output_cap_does_not_change_exit_code` 断言 `details.artifact` 存在且 `structuredContent.exit_code` 不变；`content` 不含临时文件路径（`!content.contains("kiana-cwd")`）。

### WP05-AC13 `shell.maxOutputChars` 生效与下限（含兼容）

- **场景**
  - Given `shell.maxOutputChars=1000`；When `seq 1 5000`（约 24 KB）；Then inline `content` 字符数 ≤ 1000 + wrapper 常量、`details.artifact` 存在且可读回（完整内容非空），并且 `details.truncation.truncated == true`（5000 行同时触发 2000 行上限；bash 的截断信息在 `details.truncation`，**没有** `details.truncated` 键，见 `bash.rs:1140-1157`）。
  - Given 默认 30 000；Then `OutputBudgetOptions` 不注入覆盖时 `ToolOutputPolicy::for_tool("bash").max_chars == 30_000`，且既有 3 个测试（`ten_megabyte_output_is_wrapped_under_50k_and_artifact_is_byte_exact`、`small_output_is_returned_unchanged`、`edit_output_cap_is_one_hundred_thousand`）保持全绿——其中 `ten_megabyte...` 仍断言 artifact 回读与原文**字节相等**（这是“默认路径未变”的字节级证据）。
  - Given `shell.maxOutputChars=200000`（超上限）→ AC03 拒绝并回落 30 000。
  - Given `shell.maxOutputChars=120000`（合法但大于 50 KiB 行截断）；When 输出 3000 行；Then 文档化行为断言：结果行数 ≤ 2000（行截断优先），`details.truncation.truncated == true`。
  - Given `grep` 工具且 `shell.maxOutputChars=1000`；Then `shell.maxOutputChars` **不影响** grep（仍用 `SHELL_MAX_OUTPUT_CHARS`）：grep 的输出字符数 `> 1000`，`ToolOutputPolicy::for_tool("grep").max_chars == 30_000`，只有 `bash`/`powershell`/`shell` 受影响。
- **验证方式** `cargo nextest run -p kiana-tools --test output_budget`（既有 3 个 + 新增 2 个）+ `cargo nextest run -p kiana-tools --test shell_max_output_chars`（3 个）。`OutputBudgetOptions` 新增字段后必须同步 `crates/kiana-tools/tests/output_budget.rs:69,108,142` 三处结构体字面量（否则编译失败，这是有意的落点检查）。
- **通过判据** 8 个测试全绿；默认路径断言 `max_chars == 30_000` 且 `ten_megabyte...` 字节相等；grep 用例断言输出 `> 1000` 字符且 `for_tool("grep").max_chars == 30_000`；行截断用例断言 `content.lines().count() <= 2000`。

### WP05-AC14 `background.*` 解析、`background.maxConcurrency` 生效与诊断（负例）

- **场景**（`background` 顶层对象：`maxConcurrency` 正整数、默认 8；`retentionMs` ≥ 0 整数、默认 604_800_000）
  - Given 无 `background` 键；Then `get_background_settings()` 返回 `max_concurrency=8`、`retention_ms=604_800_000`，无诊断。
  - Given `background.maxConcurrency=2` 在首个后台任务前读入；When 连续启动 3 个任务；Then 第 3 个 journal 记录状态为 `Queued`（复用 `crates/kiana-session/tests/background_concurrency.rs:51` 的 `three_workers_with_cap_two_queue_the_third_and_notify_once` 断言手法）。
  - Given settings 未设、`KIANA_BACKGROUND_CONCURRENCY=2`；Then 生效上限 2。
  - Given settings=2 且 env=5；Then 2（**取小**：env 只能收紧不能放宽）。
  - Given settings=5 且 env=2；Then 2（取小）。
  - Given `KIANA_BACKGROUND_CONCURRENCY=abc` / `0`；Then 一条 Warning，message 精确 `Invalid KIANA_BACKGROUND_CONCURRENCY="abc" (expected positive integer); ignored`（`0` 同模板），生效值来自 settings 或默认 8；**不 panic、不静默**。
  - Given `background.maxConcurrency=0` / `-1` / `"3"` / `3.5`；Then `get_background_settings()` 回落 8，各产生 1 条 `SettingsDiagnostic`（Warning），message 含 `background.maxConcurrency`；`"background": true`（非对象）→ 全部默认 + 恰好 1 条 Warning（message 含 `background must be an object`），不 panic、不返回 `Err`。
  - Given `background.retentionMs=-1` / `"7d"`；Then 回落 604_800_000 + 1 条 Warning；`=0` 合法（永不清理）。
  - Given `background.bogus=1`（嵌套未知键，负例）；Then 1 条 Warning 含 `background.bogus`（与 `shell` 对象内部同样收紧；顶层其它未知键仍按 `schema.rs:1150` 的 `_ => {}` 放行）。
  - Given 第二个会话请求与首个不同的值；Then 优先级不变、生效值仍为首个，产生诊断 `background.maxConcurrency ignored: process pool already initialized to <N>`（`configure_background_concurrency` 返回 `false`，用 `effective_background_concurrency()` 取到 `<N>`）。
  - Given `continuity.background=false`；Then 任何 `background.*` 值都不生效且无 manager（保持现状）。
- **验证方式** `cargo nextest run -p kiana-session --test background_limits`；新增 `crates/kiana-session/tests/background_limits.rs`：`resolve_matrix`（纯函数表驱动，9 行：settings 缺省/合法/非法 × env 缺省/合法/非法）、`settings_drives_semaphore`、`process_pool_conflict_diagnostic`、`background_settings_parse_and_validate`（默认值 + 上述负例矩阵）。
- **通过判据** 4 个测试全绿；`resolve_matrix` 每行断言 `(limit, diagnostics)` 精确相等（诊断比较 message 全文）；`settings_drives_semaphore` 在 nextest 的**进程隔离**下确认 `effective_background_concurrency() == 2`（S6 新增的公开 getter），且第 3 个任务为 `Queued`；`cargo test --test background_limits` **不得**作为门禁（同一进程内 `OnceLock` 无法 reset，测试互相污染；nextest 每个测试独立进程，见 `.config/nextest.toml`）。
- **落点**：`background` 键的类型化解析、默认值与校验在 S1（`crates/kiana-config/src/settings/background.rs`、`schema.rs` 的 `settings_object!` 字段）；生效值/信号量接线与诊断在 S6（`background/limits.rs`、`continuity.rs:368-407`）。

### WP05-AC15 `background.retentionMs` 清理（负例含“不许删的” + 崩溃恢复顺序）

- **场景**（构造 journal + 输出文件，`now_ms` 与 `retention_ms` 显式传入；保留期以终态时间 `terminal.finished_at_ms` 为准，缺失时回退 `updated_at_ms`）
  - Given 3 条记录：A（终态、`notified=true`、`finished_at_ms=now-8d`）、B（终态、`notified=true`、`now-6d`）、C（Running、`now-30d`）；`retention_ms=7d`；When `manager.prune_expired(now, 7d)`；Then 只删除 A 的 `<task>.output`，B/C 保留；`PruneReport{removed:["A"], removed_bytes:<A 文件大小>, missing:[]}`。
  - Given D（终态、`notified=false`、`now-30d`）：**不删**（结果尚未投递）。
  - Given E（终态、`notified=true`、`now-30d`、`work_backed=true`）：**不删**（Work 账本权威）。
  - Given F（终态、`notified=true`、`now-8d`、无 `terminal`、`updated_at_ms=now-8d`）：删（回退时间戳）。
  - Given `retention_ms=0`：全部保留（`removed` 为空）。
  - Given 待删文件已被外部删除：不报错，`missing` 含该 id，`removed` 不含。
  - Given 清理后：`manager.list("parent")` 仍返回 A（状态/终态信息完整、`output_bytes` 不被改写），只有 `output_path` 指向的文件不存在；`tokio::fs::read(&record.output_path)` 断言 `ErrorKind::NotFound`。**不新增** “background output expired” 错误：当前没有后台输出读取 API（`background/output.rs` 只有写入 + `O_NOFOLLOW`，`background/tool.rs:156-175` 只把 `outputPath` 交给模型），读取走通用 read 工具，文件不存在就是现有的 `No such file or directory`；专用过期错误留给 WP19 的运维 API。
  - Given kill -9 恢复顺序：journal 中 G（Queued、`pid=Some(u32::MAX-1)`、`notified=false`、`updated_at_ms=now-30d`）、H（Running、同死 pid、`notified=false`、`now-30d`）、I（Running、`work_backed=true`、同死 pid、`now-30d`）；When 会话启动路径 `sweep_and_prune(session, 7d)`；Then G/H 被 sweep terminalize 为 `Interrupted`（reason 分别 `never_started`/`process_lost`）、`notified=true`，且因刚终态（`finished_at_ms≈now`）**不被**清理（`removed == 0`）；I 保持 Running，`SweepReport.skipped_work_backed` 含 I，不被终态化也不被清理。再以 `now + 8d` 调 `prune_expired` → G/H 被删，I 仍保留。
  - Given 先 prune 后 sweep 的错误顺序（负例）：只调 `prune_expired(now + 30d, 7d)` 时 G/H 仍是非终态 → 不删（`removed == 0`），证明清理不会绕过 sweep 吃掉崩溃遗留的输出。
- **验证方式** `cargo nextest run -p kiana-session --test background_retention`；新增 `crates/kiana-session/tests/background_retention.rs`：`prune_matrix`（纯函数：A/B/C/D/E/F + retention 0 + missing）、`prune_keeps_non_terminal_and_work_backed`、`dead_process_records_are_terminalized_then_retained`（G/H/I，死 pid 夹具照 `background_concurrency.rs:159` 的 `a_queued_record_from_a_dead_process_is_terminalized_once`）、`prune_alone_never_removes_non_terminal_output`、`record_survives_prune_and_output_path_is_gone`。
- **通过判据** 5 个测试全绿；`PruneReport` 的 `removed`/`missing`/`removed_bytes` 精确断言；三个“不许删”用例断言 `removed == 0`；“先 prune 后 sweep”用例断言 `removed == 0` 且记录状态仍为 `Queued`/`Running`；`list` 返回记录的 `output_bytes` 与清理前相等。
- **落点**：`prune_expired` 与 `PruneReport` 在新建 `crates/kiana-session/src/background/retention.rs`；`BackgroundTaskManager::prune_expired` 与 `sweep_and_prune` 在 `background/mod.rs`（**先** `sweep_for_session` **再** prune；复用其 live-pid/work_backed 语义，`background/mod.rs:993-1070`；`terminalize` 在 `:1121-1155`）；会话启动接线在 `crates/kiana-session/src/agent_session/recovery_api.rs:176-187`（当前已调 `sweep_for_session`），`sdk.rs:871` 的调用点不改签名。

### WP05-AC16 兼容性：旧配置 / 旧会话 / 旧 journal / 旧 transcript（迁移与回滚）

- **场景**
  - Given 改动前的 settings.json（含 `shellPath`/`shellCommandPrefix`，无 `shell`）；When `SettingsManager::load`；Then 无 Error 诊断、`get_shell_settings().path`/`command_prefix` 正确、保留的旧 getter `get_shell_path()` 返回 `Some("/opt/bash")`；会话能启动（`crates/kiana-session/tests/continuity_wiring.rs` 同款 harness）。
  - Given 上述旧文件首次因任意设置写入触发 `migrate_shell`；Then **写前**生成一次性备份 `settings.json.pre-shell-migration.bak`，字节与写前文件逐字节相等；写后文件不含 `shellPath`/`shellCommandPrefix`，含 `shell.path=="/opt/bash"`；第二次写入不覆盖备份（字节不变）。
  - Given 回滚：把 `.bak` 原样拷回 `settings.json`；When 新版本 `SettingsManager::create`（`settings/mod.rs:1180`）；Then `get_shell_path()==Some("/opt/bash")`（`migrate_settings` 只在加载时迁移内存，不写盘），且 `migrate_settings` 幂等（同一 Value 连续调用两次 `assert_eq!`）。
  - Given 新格式 `shell.path` 已写盘；When 旧 API `get_shell_path()`；Then 仍返回该值（签名与语义保留，供未升级调用方）。
  - Given 改动前落盘的 session 文件；When resume；Then 正常恢复；`cwd` 字段语义不变（仍是会话项目目录），首条命令在项目目录执行（persistCwd 不跨 resume）。
  - Given 改动前的 background journal（记录无任何新字段）；When `list` + `sweep_and_prune`；Then 全部可读、清理判定正确（保留期只用既有字段 `notified`/`work_backed`/`terminal`/`updated_at_ms`；`#[serde(default)]` 保证缺键可读）。
  - Given 改动前含 `timeout: 30` 的 transcript；When 回放/继续该会话并执行带 `timeout: 30` 的工具调用；Then 仍是 30 **秒**（不是 30 ms）——`resolve_timeout_ms_with_policy(Some(30.0), default_policy) == 30_000.0`。
- **验证方式** `cargo nextest run -p kiana-session --test shell_compat`（3 个：旧 settings 启动、旧 session resume、旧 journal sweep/prune）+ `cargo nextest run -p kiana-config --test settings_migrations`（既有全绿 + 新增 `shell_migration_backup_and_rollback`、`shell_migration_is_idempotent`）+ `cargo nextest run -p kiana-tools --test shell_timeout -E 'test(timeout_unit_compat)'`；新增 `crates/kiana-session/tests/shell_compat.rs`。
- **通过判据** 全绿；备份断言 `assert_eq!(fs::read(&bak)?, old_bytes)`；回滚后以 `get_shell_path()` 精确断言；既有 `applies_migrations_when_persisting_and_keeps_key_order`（字节 golden，`settings_migrations.rs:337`）与 `runs_migrations_in_fixed_order_and_is_idempotent`（`:237`）必须继续通过（`migrate_shell` 追加在固定顺序末尾；fixture `persist_golden.json` 无 shell 键则输出字节不变）。
- **落点**：`migrate_shell` 加在 `crates/kiana-config/src/settings/migrations.rs`（固定顺序末尾；`shellPath`/`shellCommandPrefix` → `shell.path`/`shell.commandPrefix`，目标键存在时不覆盖、`shell` 非对象时不动），备份钩子加在 `crates/kiana-config/src/settings/storage.rs`（`SettingsStorage::backup_before_shell_migration` 默认 no-op；`FileSettingsStorage` 在锁内、写前 `fs::copy` 到 `<path>.pre-shell-migration.bak`，已存在则跳过），persist 回调（`settings/mod.rs:872,975`）与第三处写入（`settings/mod.rs:1317` 附近）在检测到旧键且迁移前调用它。**不**改变加载路径的只读性质。

### WP05-AC17 `kiana-json` 字节稳定

- **场景**
  - Given `SettingsManager::set_shell_login(true)` 写入；Then 落盘文件由 `kiana_json::js_object::stringify_pretty(&value, 2)` 生成（`settings/mod.rs:917,1040,1317`），与 `crates/kiana-config/tests/fixtures/settings/shell_write_golden.json` **逐字节相等**（键序 = 插入序：原文件已有键在前，`shell` 在原位或末尾；数字为 `120000` 而非 `120000.0`）。
  - Given 同一写入重复执行；Then 文件字节与第一次相同（重新序列化不改变键序）。
  - Given `details.shellDiagnostics` 进入工具结果 JSON；Then 整个 `ToolResultMessage` 经 `kiana_json::stringify(&serde_json::to_value(&message)?)` 后与 `crates/kiana-tools/tests/fixtures/shell_diagnostics_golden.json` 逐字节相等。`shellDiagnostics` 的元素是 `kiana-ext-api::tool_types::ShellToolDiagnostic`（`#[serde(rename_all = "camelCase")]`，字段顺序固定为 `type` → `message`，例如 `{"type":"warning","message":"shell snapshot unavailable; falling back to login shell"}`）。**注意** `SettingsDiagnostic`（`settings/diagnostics.rs:65-70`）只有 `kind`/`message` 且不实现 serde，不能直接进 JSON。
- **验证方式** `cargo nextest run -p kiana-config --test shell_settings -E 'test(shell_write_byte_golden)'`、`cargo nextest run -p kiana-config --test shell_settings -E 'test(shell_write_is_idempotent)'`、`cargo nextest run -p kiana-tools --test shell_diagnostics -E 'test(shell_diagnostics_byte_golden)'`；新增 `crates/kiana-tools/tests/shell_diagnostics.rs` 与两个 fixture 文件。
- **通过判据** 3 个测试全绿；`assert_eq!(fs::read(path)?, GOLDEN.as_bytes())` 与 `assert_eq!(kiana_json::stringify(&value), GOLDEN)` 均通过；`find crates -name '*.snap.new'` 输出为空（本 WP **不新增 insta 快照**：`kiana-config`/`kiana-tools`/`kiana-core`/`kiana-permissions` 都没有 insta dev-dependency，只有 `kiana-session` 有；新增 dev-dependency 需同步 `ARCHITECTURE.md` 附录 A，不值得）。

**禁止**：不得用 `kiana_json::stringify` + `sort_js_keys` 写 settings（会按字典序重排，破坏 `settings_migrations.rs::applies_migrations_when_persisting_and_keeps_key_order`（`:337`）的逐字节 golden 与插入序契约）。`stringify_pretty` 已复用 `format_js_number`，数字与转义格式稳定。

### WP05-AC18 完成定义（DoD）

- **场景**（汇总门禁）
  1. `WP05-AC01` ~ `WP05-AC19` 全部通过。
  2. 每个 AC 的 nextest 选择器先自检：`cargo nextest list -p <crate> --test <file>` 的测试数 > 0；所有 `-E 'test(<name>)'` 用 `cargo nextest list -p <crate> --test <file> -E 'test(<name>)'` 确认匹配数 > 0（0 匹配 = 假绿）。
  3. 指定 crate 测试零失败：`cargo nextest run -p kiana-config -p kiana-tools -p kiana-core -p kiana-session -p kiana-permissions`（必要时先 `cargo build -p kiana-env`；已知时序 flake 按 CLAUDE.md 重试两次并确认 FLAKY）。
  4. `cargo clippy -p kiana-config -p kiana-tools -p kiana-core -p kiana-session -p kiana-permissions` 无**新增** warning（开工前先落基线：`cargo clippy -p ... --message-format=short 2>&1 | grep -E 'warning:|error:' | sort | uniq -c > target/wp05-clippy-baseline.txt`，收尾时同法对比）。
  5. `cargo fmt --check -p kiana-config -p kiana-tools -p kiana-core -p kiana-session` 通过（**只允许 `--check`**，禁止用 `cargo fmt` 改文件）。
  6. 文档更新落点：
     - 新增 `docs/shell-runtime.md`：全部键、默认值、范围、行为差异（Q2/Q4 决策）与**回滚步骤**（`settings.json.pre-shell-migration.bak` 的恢复与验证命令）。
     - `ARCHITECTURE.md` §4 共享约定补 `ShellCwdState` 的所有权与传播规则；附录 A 若无新增依赖写“无变化”。
     - `crates/kiana-config/src/settings/schema.rs` 顶部键表注释放新计数；`crates/kiana-config/tests/config_schemas.rs` 的 `SettingsInput`/`Settings` known_keys 列表与长度同步（新增顶层 `shell`、`background` 后为 **63/61**，测试名 `settings_input_mirrors_the_61_top_level_properties`（`:710`）一并改为 `_63_`）。
     - `docs/implementation/kiana-v1/SPEC-V1.1-DELTA.md` 若有 shell 章节则同步（无则记录“无需改”）。
- **验证方式** 逐条执行上述命令；`git status --porcelain` 只包含 WP05 声明的文件；`find crates -name '*.snap.new'` 为空。
- **通过判据** 命令退出码全为 0；每个选择器匹配数 > 0；clippy 输出与基线逐行一致；`cargo fmt --check` 无 `Diff in` 输出。

### WP05-AC19 headless / 无 UI 路径

- **场景**
  - Given `create_harness(HarnessOptions { settings: Some(settings_from_json(json!({"permissions": {"mode": "bypass"}, "shell": {"snapshot": {"enabled": false}, "login": false}}))), ..Default::default() })`（`HarnessOptions.settings` 见 `common/mod.rs:262`、`create_harness` 在 `:422`、`settings_from_json` 在 `:894`），不绑定任何 UI（不调 `bind_extensions`）；When faux provider 触发一次 `bash` 工具调用（照 `telemetry_wiring.rs:75-85` 的 `bash_step` 写：`faux_tool_call("bash", args)` 包进 `faux_assistant_message`；结果辅助 `faux_tool_response` 在 `common/mod.rs:738`）；Then `prompt` 成功、`get_tool_result(&harness, "bash")`（`common/mod.rs:133`）的 `is_error == false`、content 含 `ok`、**`details == None`**（`ToolResultMessage.details` 是 `Option<JsonValue>`，`kiana-ai/src/types.rs:1056,1072`；工具返回 `AgentToolResult.details = null` 时 agent loop 把缺省映射成 `None`，`Some(Value::Null)` 才是显式 null；断言“存在且为空数组”是错的），无 panic、无 “UI not bound” 错误。同款无 UI + faux + bypass 的既有用例见 `crates/kiana-session/tests/telemetry_wiring.rs:203-239`。
  - Given 同一次运行；Then `harness.session.session_cwd()` 等于 `harness.temp_dir.path()` 的字符串（公共 getter 见 AC10）。
  - Given `shell.snapshot.enabled=false` 且 `shell.login=false`；Then 命令仍可执行（不依赖快照生成或 rc）。
  - Given 快照注入失败（`ShellSnapshot::with_command_runner` 返回错误）+ `snapshot.enabled=true`；Then 该次工具结果 `details["shellDiagnostics"]` 为长度 1 的数组（诊断出现时 details 才非 null），content 不含诊断文本（与 AC07 的通道一致）。
  - Given 无 UI 的 `create_harness` 启动；Then 后台 sweep 入口仍被调用（`crates/kiana-session/src/sdk.rs:871` 的 `session.sweep_background_tasks()` 与 UI 无关；清理顺序另见 AC15）。
  - Given 依赖面（机器检查）：`cargo tree -p kiana-session --edges normal | grep -c kiana-interactive` 输出 `0`（无匹配时 `grep -c` 退出码 1，属预期；用 `|| true` 包裹）；`crates/kiana-session/src/lib.rs:16-18` 亦说明 `kiana-interactive` 是下游消费者，不是 `kiana-session` 的依赖。
- **验证方式** `cargo nextest run -p kiana-session --test shell_headless -E 'test(headless_shell_smoke)'`；新增 `crates/kiana-session/tests/shell_headless.rs`（1 个测试，按顺序断言上述各点）。
- **通过判据** 测试全绿；`result.details.is_none()`（无诊断路径）与 `result.details["shellDiagnostics"].as_array().map(|a| a.len()) == Some(1)`（失败快照路径；此路径 details 是 `Some`）；`session_cwd` 字符串精确相等；`grep -c` 输出 `0`。

## 任务切片

> 每片 ≤ 2 人日；顺序即依赖顺序。每片结束都必须 `cargo nextest run` 对应 crate 通过并 `cargo clippy` 干净。

### S1（2d）`shell.*` / `background.*` 设置对象、别名、校验、迁移与诊断

- **目标**：新增 `ShellSettings`/`ShellSnapshotSettings`/`BackgroundSettings` 类型、getter/setter、默认值、别名读取、跨字段校验与诊断；`migrate_shell`（旧键 → 规范键）与一次性备份钩子；`settings_object!` 字段与 `known_keys` 同步。解析策略：`shell`/`background` 以 `JsonValue` 字段声明进 `settings_object!`（沿用 `continuity`/`cron` 的 raw 读取模式），类型化解析、逐键校验与回落全部在 `get_shell_settings()`/`get_background_settings()` 内完成——避免嵌套类型化字段导致整份 settings 解析失败。
- **抄源**：`ClaudeCode/src/utils/timeouts.ts:2-38`（默认/上限数值）、`ClaudeCode/src/utils/shell/outputLimits.ts:3-14`（30000/150000 边界）。
- **落点**：新建 `crates/kiana-config/src/settings/shell.rs` 与 `background.rs`；`settings/schema.rs`（`settings_object!` 声明 `shell`/`background`、`SettingsInput`/`Settings` 字段计数）；`settings/mod.rs`（`get_shell_settings`/`get_background_settings`/`set_*`，替换 `get_shell_path`/`get_shell_command_prefix` 内部实现但保留签名）；`settings/strict.rs`（**无需改动**：顶层字段由 `known_keys` 派生，见 `:234-238`；只需确认 `shell`/`background` 落进 `known_keys`）；`settings/migrations.rs`（`migrate_shell` 追加在固定顺序末尾）；`settings/storage.rs`（`backup_before_shell_migration` 默认 no-op + `FileSettingsStorage` 实现）；`crates/kiana-config/tests/config_schemas.rs`（known_keys 63/61）；`crates/kiana-config/tests/shell_settings.rs`。
- **AC**：AC01、AC02、AC03、AC14（解析/校验部分）、AC16（迁移/备份部分）、AC17（settings 部分）。
- **前置**：无（可与 WP01 并行；若 WP01 先落 alias 框架，则改接其接口，见“依赖”）。

### S2（1.5d）超时策略与工具描述/golden

- **目标**：`TimeoutPolicy { default_ms, max_ms }` + `resolve_timeout_ms_with_policy`；`ShellExecute::execute`（`bash.rs:1414-1420` 起）解析出生效**秒数**写入 `BashExecOptions.timeout`，`LocalShellOperations::exec` 仍只做协议校验；schema 描述与 tool description 跟随 settings；golden fixture 有意更新。
- **抄源**：`ClaudeCode/src/tools/BashTool/BashTool.tsx:227-229,860`、`prompt.ts:27-33,335`；`codex/codex-rs/core/src/exec.rs:67,74,133-233`（命名与默认值组合）。
- **落点**：`crates/kiana-tools/src/bash.rs:164-181`、`:438-446`、`:874`（`options.timeout.unwrap_or(0.0)` 会打印 `timeout:0`，必须在上一层写入生效秒数）、`:1403-1411`、`:1414-1420`、`:1686-1753`；`BashToolOptions`（`:299-316`）增加 `timeout_policy: Option<TimeoutPolicy>`；`crates/kiana-session/src/agent_session/builtin_tools.rs:39-98`（从 `ShellSettings` 构造策略传入）；`crates/kiana-tools/tests/shell_timeout.rs`；`crates/kiana-tools/tests/tool_definitions_golden.rs` + `crates/kiana-tools/tests/fixtures/tool-definitions.golden.json`。
- **AC**：AC04、AC05、AC06、AC16（timeout 单位兼容）。
- **前置**：S1。

### S3（2d）login、shell 快照与诊断通道

- **目标**：`shell_argv(&ShellConfig, login) -> (Vec<String>, Vec<String>)` 与 `compose_shell_script(...)` 两个纯函数（argv 以 `-lc` 单 token 追加 `-l`；stdin 传输降级并返回诊断）；新模块 `shell_snapshot.rs`（生成/缓存/失效重建/清理旧文件）；脚本组装顺序；失败回退 login + 诊断。诊断通道：`BashExecOptions` 增加 `login: bool`（18 处结构体字面量同步）；`BashExecResult` 增加 `diagnostics: Vec<String>`（`#[serde(default, skip_serializing_if = "Vec::is_empty")]`，20 处字面量同步，旧 JSON 逐字不变）；`BashToolDetails` 增加 `shell_diagnostics: Vec<ShellToolDiagnostic>`（3 处构造点同步：`bash.rs:1348`、`kiana-ext-api/tests/tool_types.rs:370`、`serde_contracts.rs:680`），序列化为 `{"type":"warning","message":...}`，空时省略键；`ShellExecute` 把 operations 返回的诊断并入 details。
- **抄源**：`ClaudeCode/src/utils/shell/bashProvider.ts:63-68,85-102,156-187,200-206`（快照选择/缺失回退与 spawn 参数 `-c [-l]`）、`ClaudeCode/src/utils/bash/ShellSnapshot.ts:24,181-190,197-263,345-382,443,456`（10 s 超时、脚本内容、目录/文件名、旧文件清理；**从不用** `export -p`）、`codex/codex-rs/shell-command/src/shell_snapshot_capture.rs:14,44,53,125,156`（脚本片段；**不抄** `SNAPSHOT_ENVIRONMENT` 的 env 捕获）。
- **落点**：新建 `crates/kiana-tools/src/shell_snapshot.rs`（含 `#[doc(hidden)] ShellSnapshot::with_command_runner` 测试 seam）；`crates/kiana-core/src/shell.rs`（新增 `shell_quote`、`shell_argv`、`compose_shell_script`；`bash_shell_config` 不改返回的 `-c`/`-s`，login 由 `shell_argv` 追加）；`crates/kiana-core/tests/shell_spawn_args.rs`（新增）；`crates/kiana-ext-api/src/tool_result.rs`、`tool_types.rs`；`crates/kiana-tools/src/bash.rs`（`LocalShellOperations` 增加 `snapshot: Option<Arc<ShellSnapshot>>` 字段 + 脚本前缀 + login 选项 + 诊断收集）；`crates/kiana-session/src/agent_session/builtin_tools.rs:39-98`（构造 snapshot provider，会话级复用）；`crates/kiana-tools/tests/shell_snapshot.rs`、`crates/kiana-tools/tests/shell_login.rs`。
- **AC**：AC07、AC08、AC09。
- **前置**：S1。

### S4a（1.5d）`ShellCwdState`、bash 内的 persistCwd 与 `session_cwd()`

- **目标**：会话级可变 cwd 单元（`Arc<ShellCwdState>`，内部 `std::sync::Mutex<PathBuf>`；`BashOperations::exec` 返回 `BoxFuture`（`Send`，`ext-api:225-243`），跨 await 持有的状态必须 `Send + Sync`，因此不能用 `Rc<RefCell>`；不新增线程）；`pwd -P` 收尾（保退出码）；越界/失效重置与消息；`Core::session_cwd()` 优先读 state；新增 public `AgentSession::session_cwd()` 薄包装；`BashToolOptions` 增加 `shell_cwd: Option<Arc<ShellCwdState>>`、`workspace_roots: Vec<PathBuf>`、`cwd_capture_temp_dir: Option<PathBuf>`（测试 seam）。
- **抄源**：`ClaudeCode/src/utils/Shell.ts:385-421,447-465`（cwd 读回与越界/失效处理）、`ClaudeCode/src/tools/BashTool/utils.ts:167-192`（重置消息文案与越界重置判定）、`ClaudeCode/src/utils/shell/bashProvider.ts:186`（`pwd -P >| <file>` 收尾；`$?` 保存退出码是 Kiana 自写，见 Q4）。
- **落点**：`crates/kiana-core/src/shell.rs`（`ShellCwdState::{new,current,set,reset_if_outside}`）；`crates/kiana-tools/src/bash.rs`（`BashToolOptions` 新字段、`ShellExecute` 的 spawn cwd 与脚本收尾、结果里的重置消息）；`crates/kiana-session/src/agent_session/builtin_tools.rs:39-98`（构造一份 state 并注入，会话内唯一）；`crates/kiana-session/src/agent_session/core_init.rs:892`（`session_cwd()` 改为 `state.current()`，无 state 时回落 `SessionManager.get_cwd()`）；既有 `crates/kiana-session/src/agent_session/accessors.rs`（新增 public `session_cwd()` 薄包装，内部调用 `Core::session_cwd()`）；`crates/kiana-tools/tests/shell_persist_cwd.rs`、`crates/kiana-session/tests/shell_cwd_state.rs`。
- **AC**：AC10（bash 内与 `session_cwd()` 部分）、AC11、AC12。
- **前置**：S1（`shell.persistCwd` 键）。

### S4b（1d）`RunnerCore` 动态 cwd（内建工具跨工具传播）

- **目标**：让 runner 的工具上下文在**每次执行时**读到 `ShellCwdState`。已证实内建工具由 `wrap_registered_tools`（`tool_registry.rs:196`）包装，`wrapper.rs:84-97` 每次 execute 新建上下文，上下文的 `cwd` 来自 `RunnerHost` → `RunnerCore::cwd()`（`runner/mod.rs:744-746,777,838,855-857`）。因此只改 `RunnerCore`：
  - 新增字段 `shell_cwd: Mutex<Option<Arc<ShellCwdState>>>`；
  - `fn cwd(&self) -> PathBuf`（`runner/mod.rs:542-544`）顺序改为：`scoped_cwd()`（子代理覆盖，最高优先）→ `shell_cwd` 有值则 `state.current()` → 构造期 `self.cwd.clone()`；
  - `ExtensionRunner` 新增 `set_shell_cwd(&self, Arc<ShellCwdState>)`（`runner/mod.rs:1222` 起），在 `crates/kiana-session/src/agent_session/session_init.rs:125-141` 创建 runner 后注入（state 由 `Core` 持有，先于 runner/tool 构造创建）。
  不需要改 `BashOperations` trait，也不需要给每个工具加 `ToolCwd`。
- **抄源**：无（自写；Claude Code 的 `getCwd()` 是每个工具调用时读取，Kiana 用动态 `RunnerCore::cwd()` 对齐这一时点）。
- **落点**：`crates/kiana-extensions/src/runner/mod.rs`（`RunnerCore` 字段、`cwd()`、`ExtensionRunner::set_shell_cwd`）；`crates/kiana-session/src/agent_session/core_init.rs`（`Core` 持有 `Arc<ShellCwdState>` 并在构造时创建）；`crates/kiana-session/src/agent_session/session_init.rs:125-141`（注入）；`crates/kiana-session/tests/shell_cwd_state.rs`（`builtin_tools_follow_shell_cwd`）。
- **AC**：AC10（跨工具部分）。
- **前置**：S4a。
- **明确不跟随**：长驻扩展脚本已持有的 `ctx.cwd`（`ExtensionContext` 在构造时从 `host.cwd()` 捕获，见 `context.rs:410,527-530`）保持旧值；要让已创建的 `ctx` 刷新需要改扩展宿主契约，属 WP15。AC10 只断言内建工具与 `session_cwd()`。

### S5（0.5d）`shell.maxOutputChars` 接线

- **目标**：`OutputBudgetOptions.shell_max_output_chars: Option<usize>`；`BudgetedExecute` 只对 `bash`/`powershell`/`shell` 使用覆盖值（`grep` 虽与 shell 共用 `SHELL_MAX_OUTPUT_CHARS`，但**不**受该设置影响）；默认路径保持 `ToolOutputPolicy::for_tool` 的 30 000。
- **抄源**：无（自写，<80 行）。
- **落点**：`crates/kiana-tools/src/definition.rs:199-202,217-260`（`OutputBudgetOptions` 字段、`BudgetedExecute::execute` 的预算调用）；`crates/kiana-core/src/output_budget.rs:37-75`（在 `for_tool` 之后新增 `apply_output_budget_with_policy`，`for_tool` 不改）；`crates/kiana-session/src/agent_session/tool_registry.rs:166-172,196`（构造 `OutputBudgetOptions { store, shell_max_output_chars }`，当前只在 168 行构造 `{ store }`）；`crates/kiana-tools/tests/output_budget.rs:69,108,142`（三处结构体字面量必须同步）；新建 `crates/kiana-tools/tests/shell_max_output_chars.rs`。
- **AC**：AC13。
- **前置**：S1。

### S6（1d）`background.maxConcurrency`

- **目标**：`resolve_background_limits(settings, env) -> (usize, Vec<BackgroundDiagnostic>)`（settings > env 取小 > 默认 8）、首次初始化接线、冲突/非法值诊断；保留 `configure_background_concurrency` 语义（`OnceLock` 首次写入生效，后续请求只出诊断）；新增公开 `effective_background_concurrency()` 供测试与诊断取当前值。
- **抄源**：`ClaudeCode/src/utils/timeouts.ts:28-39`（`Math.max` 保证 max ≥ default 的“先校验再取默认”思路）、`codex/codex-rs/core/src/config/mod.rs:4259-4266,4304-4308`（并发值必须 ≥ 1，否则报错；**不**静默夹取）。注意 `config/mod.rs:4329-4332` 是 `background_terminal_max_timeout` 的下限夹取，与并发无关，不要误引。
- **落点**：新建 `crates/kiana-session/src/background/limits.rs`；`crates/kiana-session/src/background/mod.rs:62,71-89`（`DEFAULT_BACKGROUND_CONCURRENCY`、`configure_background_concurrency`、`background_permits`：首次初始化改为走 `resolve_background_limits` + 诊断通道，并新增 `effective_background_concurrency`）；`crates/kiana-session/src/continuity.rs:368-407`（manager 构建前调用；诊断写入 `record_continuity_diagnostic`）；新建 `crates/kiana-session/tests/background_limits.rs`。
- **AC**：AC14。
- **前置**：S1。

### S7（1d）`background.retentionMs` 清理

- **目标**：`prune_expired` 纯函数（按终态记录的 `finished_at_ms`，缺失时 `updated_at_ms`）+ manager 方法 `prune_expired` + 组合入口 `sweep_and_prune`（**先 `sweep` 再 prune**，让 kill -9 遗留记录先被终态化再按保留期判定）；会话启动接线；`retentionMs=0` 跳过；返回 `PruneReport{removed, removed_bytes, missing}`。后台输出**没有读取 API**（`background/output.rs` 只写），删除后的可观察行为是 journal 记录的 `output_bytes` 不变、按 `output_path` 读文件得到 `NotFound`——本文不实现“输出已过期”这种错误文案（WP19 才拥有运维读取 API）。
- **抄源**：`ClaudeCode/src/utils/cleanup.ts:23-31`（保留期与 cutoff 语义）、`ClaudeCode/src/utils/backgroundHousekeeping.ts:26-31,76-79`（启动时清理 + 延迟执行；24 h 周期在 84-93 且是 ant-only，Kiana 只做启动时一次）。
- **落点**：新建 `crates/kiana-session/src/background/retention.rs`；`crates/kiana-session/src/background/mod.rs`（`BackgroundTaskManager::prune_expired`、`sweep_and_prune`，复用 `sweep` 977 / `sweep_for_session` 993-1070 / `terminalize` 1121-1155 的通知语义）；`crates/kiana-session/src/agent_session/recovery_api.rs:176-187`（启动恢复调用点）；`crates/kiana-session/src/sdk.rs:871`（调用链不变）；新建 `crates/kiana-session/tests/background_retention.rs`。
- **AC**：AC15。
- **前置**：S6（同一处接线点）。

### S8（1d）兼容性回归、headless 与文档

- **目标**：旧配置/旧会话/旧 journal/旧 transcript 回归测试；迁移备份与回滚演练；headless（无 UI/无 `kiana-interactive`）冒烟；`docs/shell-runtime.md`（含回滚步骤：把 `settings.json.pre-shell-migration.bak` 拷回即可）；`ARCHITECTURE.md` §4 与附录 A（无新增依赖）；schema 头注释计数更新；`config_schemas` 的 known_keys 63/61。
- **抄源**：无。
- **落点**：`crates/kiana-session/tests/shell_compat.rs`、`crates/kiana-session/tests/shell_headless.rs`；`crates/kiana-config/tests/settings_migrations.rs`（新增备份/幂等用例）、`crates/kiana-config/tests/config_schemas.rs`；`docs/shell-runtime.md`；`ARCHITECTURE.md`；`crates/kiana-config/src/settings/schema.rs` 头注释。
- **AC**：AC16、AC17（补全）、AC18、AC19。
- **前置**：S1–S7。

## 依赖与开放问题

### 依赖（其他工作包）

| 工作包 | 依赖内容 | 阻塞程度 |
|---|---|---|
| WP01 配置真源 | `shell` 对象需要 `SettingsInput`/`Settings`/`known_keys` 的注册机制（若 WP01 先落地统一键表与 `$schema` 生成，S1 改读其注册 API，不再手改）；别名/policy 元数据归 WP01。 | 中：S1 可独立完成，WP01 落地后需一次对齐（键表重复声明会冲突，必须先合一方）。 |
| WP03 配置诊断热加载 | `shell.*` 的 Warning 诊断要进入启动诊断列表与 `ConfigChange` 热重载；热重载后 S1–S5 的取值必须重建（`refresh_execution_policy_and_tools` 已是重建点，`builtin_tools.rs:32`）。 | 中：WP05 先写 `Vec<SettingsDiagnostic>` 返回，WP03 负责汇聚展示。 |
| WP02 CLI/profiles | `shell.login`/`snapshot.enabled` 等需要能被 profile 覆盖；`kiana config get shell.defaultTimeoutMs` 可读。 | 低 |
| WP04 权限规则 | `persistCwd` 的 `workspace_roots` 来源；AC11 要求 cwd 变化不放宽权限根。 | 中：需与 WP04 确认 `workspace_roots` 的公开读取接口（`kiana-permissions/src/policy.rs:657`）。 |
| WP06 hooks | cwd 变化后触发 `CwdChanged`/文件监视重建（CC 的 `onCwdChangedForHooks`）。WP05 只在 `ShellCwdState` 上留回调点，不实现 hook。 | 低 |
| WP08 沙箱 | 快照 `source`、`pwd -P` 临时文件在沙箱内是否可写；AC08/AC10 在沙箱开启时的行为需要 WP08 的 writable roots 覆盖 `snapshot.dir` 与临时文件目录。 | 中：沙箱默认关闭时 WP05 全部可验收；沙箱组合留 WP20。 |
| WP12 Work/多代理 | `background.maxRuntimeMs`/`idleTimeoutMs` 与任务级 deadline 归此包；WP05 只做并发/保留期。 | 低（边界已划清） |
| WP15 命令与 TUI | footer 现在直读不可变的 `SessionManager.get_cwd()`（`footer.rs:679`），WP15 需改为读 `ShellCwdState`（WP05 不改 footer）；长驻扩展 `ctx.cwd` 的刷新也归 WP15；`/doctor` 展示 shell 诊断。 | 低 |
| WP19 运维 | 周期清理（替代“仅启动时清理”）、`O_NOFOLLOW` 输出读取加固。 | 低 |
| WP20 集成 | 全量验收时快照/临时文件与沙箱、daemon 多会话并发的交叉验证。 | 中 |

### 开放问题（需用户决策）

1. **Q1 超时默认值对长命令是行为回归**：今天 `bash` 无超时；改后 2 分钟以上的构建/测试会被杀。是否接受“默认 120 s、显式最多 600 s”，还是要一个 `shell.defaultTimeoutMs: 0 = 不超时` 的逃生口（与审计“去掉危险默认”冲突）？建议：不提供 0，但文档给出 `"defaultTimeoutMs": 600000` 的整会话放宽方式。
2. **Q2 快照落盘形态**：`00-config-design.md:491-494` 写的是 `shell.snapshot.file = ~/.kiana/agent/shell-env.json`（单一 JSON）；Claude Code 是每会话一个可 `source` 的 `.sh`——快照目录 `~/.claude/shell-snapshots`，文件名 `snapshot-<shellType>-<timestamp>-<randomId>.sh`（`ClaudeCode/src/utils/bash/ShellSnapshot.ts:443` 实测，生成调用在 `:456-469`）。本文选 `.sh` + `dir`（多会话/多 shell 不互相覆盖、别名函数可用）。若坚持 JSON 单一文件，需要定义 JSON → shell 的渲染层，且放弃别名/函数。建议按本文；若 WP01 已把 `file` 写进 schema，则加别名 `file` → `dir` 并在迁移中转换。
3. **Q3 `!` / RPC `execute_bash` 是否也套默认超时**：该路径（`crates/kiana-session/src/agent_session/bash_api.rs`）无 timeout 入口，套上 120 s 会让用户手敲的长命令被杀；不套则“默认 120 s”只对模型成立。建议：不套（本文做法），在文档中明确两条路径差异。
4. **Q4 cwd 捕获的失败语义**：Claude Code 用 `cmd && pwd`，命令失败则 cwd 不更新；本文用 `$?` 保存 + 无条件捕获 + `exit $?`，命令失败也更新 cwd。前者更保守，后者更符合“shell 已经 cd 了”的直觉。建议后者（本文），因为 Kiana 的 bash 结果里会展示退出码，cwd 与真实 shell 状态一致更少意外。
5. **Q5 快照内容是否包含导出的环境变量（可能含密钥）**：Claude Code **不** dump `export -p`：它 `source` 用户 rc（`ShellSnapshot.ts:363`）后只捕获 alias/function/option/PATH 类状态（`ShellSnapshot.ts:197-263`），env 由 spawn 时继承。codex 的 `SNAPSHOT_ENVIRONMENT`（`shell_snapshot_capture.rs:22`）**会**用 `env -0` 捕获导出变量，本文**不抄**这一段。本文同样**不**捕获导出的环境变量（AC08 显式断言正文不含 `export -p`）。若产品希望把 rc 中 `export` 的变量固化进快照，需要新增“环境捕获”开关、文件 `0600` 与按 WP08 `shell.env.deny` 的脱敏，且要处理密钥落盘——建议不做。
6. **Q6 background 是否需要 idle/runtime 上限**：本文明确不做。若产品上必须有“后台任务不能跑过夜”，建议在 WP12 用 `background.maxRuntimeMs`（硬 deadline）而不是 inactivity（gemini-cli 方案），因为后台任务的合法静默期（下载、编译）很长。
7. **Q7 `shell.maxOutputChars` 的上限是否要 150 000**：Claude Code 的硬上限是 150 000；但 Kiana 在更早一层已按 2000 行/50 KiB 截断，超过 50 000 的设置基本无效。是否把合法上界直接定成 50 000，避免“设置看着生效其实无效”？
8. **Q8 `shell.snapshot.timeoutMs` 默认值三处不一致**：本文取 10 000 ms（对齐 CC `SNAPSHOT_CREATION_TIMEOUT`，`ShellSnapshot.ts:24`）；`/tmp/kplan/feature-gap/08-shell.md` 写 2 000 ms；`00-config-design.md` 没有这个键。若 WP01 已把该键的默认值定下，以 WP01 为准；否则按本文 10 000 ms，并在 AC08 里用 200 ms 的显式设置验证超时路径（不依赖默认值）。
