# WP04-S4：诊断通道、fail-closed 与 CLI --ask

【上一切片已提交（e92ad173ac436b79c55dfe32195d39a84a3c1846）：test(shell): cover legacy formats, headless acceptance and diagnostics golden (WP05-S8)】

## 目标

WP04-S4 是 `plan/WP04-permission-rules.md` 中「权限规则统一解析」的第五刀，主题是**让非法规则可见、可恢复、绝不静默丢弃**。

三件事：

1. **诊断通道**：`RuleDiagnostic` 增加 `summary()`；`PermissionEngine` 落盘解析诊断与逐规则 `key_path`，对外暴露不 drain 的 `rule_diagnostics()`；settings 的 `permissions.rules` / `allow` / `deny` / `ask` 与 CLI overrides 的每一条非法输入都产出诊断，并按决策表恢复成 Tool-wide / Global / Dropped，绝不静默吞掉。
2. **fail-closed 语义**：deny/ask 的非法路径 glob 降级为 Tool-wide（任何路径都命中），allow 的非法项永不放行；对象内 `decision` 与数组上下文冲突时以数组为准且报 `invalid-rule-decision`。
3. **CLI `--ask` 与错误退出**：新增 `--ask` 解析进 `PermissionFlags` / `permission_ask` 并进引擎；非法 `--allow/--deny/--ask` 在参数解析阶段记 Error，进程退出码 1（`--print` 下同样不进入审批等待）；`apply_cli_permission_overrides` 不再 `filter_map` 丢弃。

诊断同时并入两条已有的配置诊断通道：`AgentSessionCore` 的 `config_diagnostics()`（`core_init.rs`）与 `session_config_diagnostics()`（`setup.rs`），使 CLI、TUI、`--print` 都能看到。

### AC13：settings 规则诊断的形状与稳定性

`rule_diagnostics.rs::diagnostics_have_key_path_code_and_disposition`：

- settings `{"permissions":{"deny":["Bash(git *"]}}` 构引擎，`rule_diagnostics()` **恰好 1 条**；
- `key_path == "permissions.deny.0"`；
- `code == "unbalanced-bracket"`；
- `severity == RuleSeverity::Error`；
- `disposition == RuleDisposition::DowngradedToToolWide`；
- `raw` 含原输入 `Bash(git *` 且长度 ≤ 200；
- `format!("{diagnostic}") == "permissions.deny.0: <message>"`（`Display` 固定 `"{key_path}: {message}"`）；
- 连续调用 `rule_diagnostics()` 两次，结果**相等**（顺序稳定、不重复、不 drain）。

### AC14：deny/ask 非法项 fail-closed 降级为 Tool-wide

`rule_diagnostics.rs::invalid_deny_ask_downgrade_to_action_tool_wide`，settings 必须含 `"mode":"workspace"`：

```json
{"permissions":{
  "mode":"workspace",
  "deny":["Read(**/[)","WebFetch(domain:*)"],
  "ask":["Bash(git *"]
}}
```

- cwd 用 tempdir A，越界路径用另一个 tempdir B（平台无关）；在 workspace 模式下对 B 下文件的 read / ls / grep / find 请求，最终 decision 全部是 **Deny**（来自 `Read(**/[)` 的降级，而不是 Ask）；
- 对 B 的 write 请求**不受**这条读规则影响（不是 Deny）；
- bash 请求降级为 **Tool-wide Ask**；
- web_fetch 请求降级为 **Tool-wide Deny**；
- `rule_diagnostics()` 恰 3 条，`code` 分别为 `invalid-glob`、`unbalanced-bracket`、`invalid-domain`，`disposition` 均为 `downgraded-to-tool-wide`，`key_path` 分别为 `permissions.deny.0`、`permissions.ask.0`、`permissions.deny.1`。

机制（已核实）：`Read(**/[)` 能通过 `parse_glob` 浅校验，在引擎编译阶段由 `GitignoreBuilder::allow_unclosed_class(false)` 失败 → 诊断 `invalid-glob` 由 `compile_rule_paths` 产生；`Bash(git *` 与 `WebFetch(domain:*)` 在 `parse_rule_spec` 阶段由 `recover()` 产生 `unbalanced-bracket` / `invalid-domain`，直接返回 Tool-wide 规则（`Tool("bash")` / `Tool("web_fetch")`）。

### AC15：allow 非法项被丢弃、永不放行、绝不变成 Tool-wide allow

`rule_diagnostics.rs::invalid_allow_is_dropped_and_never_grants`，settings 同样必须 `"mode":"workspace"`：

```json
{"permissions":{
  "mode":"workspace",
  "allow":["Read(**/[)","Edit(./secret/**","WebFetch(domain:*)"]
}}
```

- 三条均 `disposition == dropped`、`severity == warning`；
- 对 `./secret/x` 的 write、对任意路径的 read、对任意 URL 的 web_fetch，最终 decision **都不是 Allow**（workspace 模式下分别落回 Ask 或 Deny，按既有默认）；
- 不存在「Tool-wide allow」扩大（引擎里没有 `Tool("*")` 的 Allow 规则）；
- `rule_diagnostics()` 恰 3 条。

机制：`Edit(./secret/**` 缺右括号 → `recover()` 对 Allow 返回 None/Dropped；`Read(**/[)` 的 PathGlob Allow 永不匹配（未编译的 PathGlob 在 Allow 分支要求 `is_compiled()`）；`WebFetch(domain:*)` 的 `normalize_domain_host` 失败 → Allow Dropped。

### AC16：条目类型与 decision 冲突

`rule_diagnostics.rs::entry_type_and_decision_errors`。逐项构造引擎（用小 settings 片段，避免相互干扰），条目错误用 `"mode":"bypass"` 观察（bypass 下只有显式 deny 能拒绝）：

1. `deny: [42, null]` → 两条 `invalid-entry-type`（`key_path` 分别 `permissions.deny.0` / `.1`），disposition `downgraded-to-global`，severity Error；之后任何请求都被 Deny（Global `Tool("*")`）。
2. `ask: [{}]` → **恰好 1 条** `invalid-entry-type`（不得再叠加 `invalid-rule-decision`），disposition `downgraded-to-global`，severity Error；bypass 下任何请求变为 Ask。
3. `allow: [true]` → 1 条 `invalid-entry-type`，disposition `dropped`，severity Warning；不产生任何 allow。
4. `rules: ["Bash"]` → 1 条 `invalid-entry-type`（**`rules` 数组只接受对象，字符串不走 `parse_rule_spec`**），disposition `dropped`，severity Error；`rule_diagnostics()` 不含该 key_path 以外的额外诊断，且不影响其他规则生效。空 `rules` 数组另测：无诊断。
5. deny 数组内对象 `{"tool":"bash","decision":"allow"}` → 1 条 `invalid-rule-decision`，且最终 bash 请求仍被 **Deny**（采用数组 decision，不得放行）。
6. 同一对象缺 `decision` → 按数组 decision 生效并产生 1 条 `invalid-rule-decision`；`rules` 数组内缺 `decision` → 1 条 `invalid-rule-decision`，severity Error，规则 Dropped。
7. 全部场景跑完无 panic。

### AC17：诊断进入 session 可见通道；CLI 非法规则退出 1；`--ask` 可用

- `kiana-session/tests/permissions_integration.rs::malformed_permission_rule_is_reported`：用 `create_local_approval_harness(json!({"deny":["Bash(git *"]}))` 写入 settings（user settings 层，cwd 为临时项目目录；与项目 settings 走同一条 effective config 合并路径），建会话后 `session.settings_config_diagnostics()` 的字符串里**同时**含 `permissions.deny.0` 与 `unbalanced-bracket`。
- `kiana-coding-agent/tests/args.rs::invalid_permission_rule_is_an_error` 扩展：`--deny "Bash(git *"` 产出的诊断 `level == Error` 且 message 含 `Bash(git *`；**保留**既有 `--allow "   "` 精确文案断言不变。
- `kiana-coding-agent/tests/permission_cli.rs::invalid_permission_rule_exits_1_in_print_mode`（进程级）：`CARGO_BIN_EXE_kiana` 带 `--print` + 非法 `--deny` 启动，退出码 **1**，stderr 含原规则文本，且不挂起等待审批（用带超时的轮询等待进程退出）。
- `--ask "Read(./src/**)"` 解析进 `permission_ask`，并出现在引擎 flags（`permission_cli.rs::parses_all_permission_flags` 补 ask 断言）；合法 `--ask` 不报错；既有 `--allow`/`--deny` 测试全部通过。

### AC19：全入口覆盖与诊断守恒

`rule_diagnostics.rs::every_invalid_rule_produces_a_diagnostic`：

- 枚举 AC06 / AC14 / AC15 / AC16 的全部非法输入（settings 三条数组 + `rules` 数组 + CLI `parse_rule_spec` 入口），逐个调用公开解析入口；
- 每个非法输入**至少 1 条诊断**；
- 守恒：每个输入恰好归入「有效规则（无诊断） / 降级 Tool-wide / 降级 Global / Dropped」之一，条目数 = 各类之和；引擎内 `policy().rules.len()` 等于「有效 + Tool-wide + Global」之和（Dropped 不进规则集）；
- 严重度只有 `Error` / `Warning` 两种；
- `rg "Ignored malformed" crates` 在 `kiana-permissions` 与 `kiana-session` 零命中。**本仓现存 3 处命中，全部在 `kiana-interactive/src/components/permissions_dialog.rs:329,354,362`，属 S6（AC18）范围，本切片不改面板**，报告中须显式说明该差异。
- CLI 路径同样改造：`apply_cli_permission_overrides` 不再 `filter_map` 丢弃非法规则。
- `rg -n "parse_cli_rule\(" crates --glob '*.rs'` 期望生产代码只剩薄封装定义（`policy.rs`）与 interactive 面板调用（S6 改造）；测试文件命中不算。**skills 的封装点 `kiana-resources/src/skills/activation.rs` 在 S6 改文件清单里，本切片不覆盖**，报告中说明。

### 验证命令（codex 必须逐条跑并在报告贴原始结果）

```bash
cargo check -p kiana-permissions -p kiana-session -p kiana-coding-agent
cargo nextest run -p kiana-permissions
cargo nextest run -p kiana-session
cargo nextest run -p kiana-coding-agent
rg "Ignored malformed" crates | tee /dev/stderr | wc -l        # 期望：3，且全部在 kiana-interactive
rg -n "parse_cli_rule\(" crates --glob '*.rs'
git diff --stat -- Cargo.lock                                   # 期望：空
cargo fmt --check -p kiana-permissions -p kiana-session -p kiana-coding-agent
```

## 背景与现状（已核实，直接照用，不要重新猜）

### 类型与解析入口（`crates/kiana-permissions/src/rule_parse.rs`）

- `RuleDiagnostic`（:22-40）字段：`key_path: String`、`raw: String`、`code: &'static str`、`message: String`、`severity: RuleSeverity`、`disposition: RuleDisposition`。`Display` 固定 `write!(formatter, "{}: {}", self.key_path, self.message)`。空 `key_path` 会显示前导 `": "`。
- `RuleSeverity { Warning, Error }`；`RuleDisposition { Accepted, DowngradedToToolWide, DowngradedToGlobal, Dropped }` + `as_str()` 返回 `"accepted"` / `"downgraded-to-tool-wide"` / `"downgraded-to-global"` / `"dropped"`；`RULE_DIAGNOSTIC_RAW_LIMIT = 200`。
- `RuleParseOutcome { rule: Option<PermissionRule>, diagnostics: Vec<RuleDiagnostic> }`，构造私有（`parsed` / `diagnostic`）。
- `pub fn parse_rule_spec(spec: &str, decision: RuleDecision) -> RuleParseOutcome`（:95 起）：
  - trim 后空串 → `parsed(None)` **无诊断**（args 与 settings 必须各自特判空白串）；
  - 前缀分支 `path:` / `command:` / `tool:` / `exact:` / `wildcard:` / `argv:` / `glob:` / `domain:` / `approved:`（`:` 或 `=` 分隔，前缀小写，支持 `*_` 形式）；
  - `approved` → Dropped `approved-not-creatable`；
  - `parse_path` 动作列表非法 → Dropped `invalid-entry-type`；
  - `parse_glob` 不完整（浅校验失败）→ Dropped `invalid-glob`；
  - `parse_path_glob`：`parse_glob` Err 且带工具名 → `recover(tool, code, msg, error_severity())`；Err 且 Allow → Dropped；Err 且 Ask/Deny 无工具 → unparsed PathGlob + Error + `DowngradedToToolWide`；
  - `parse_domain` Err → `recover(tool.unwrap_or("web_fetch"), "invalid-domain", ..., error_severity())`；
  - 括号未闭合 → `recover(tool.as_deref(), "unbalanced-bracket", "规则的工具名或括号不完整", error_severity())`；
  - `recover` 行为：Allow → None/Dropped；Ask/Deny + Some(tool) → `Tool(tool)`/`DowngradedToToolWide`；Ask/Deny + None → `Tool("*")`/`DowngradedToGlobal`；
  - `error_severity()`：Allow → Warning，否则 Error；`dropped()` 用之；`diagnostic()` 把 `raw` 截到 200 字符。
- `parse_tool_content`：空/`*` → Tool；bash → CommandPrefix / CommandWildcard / ExactCommand；read/grep/find/ls → PathGlob Read；edit/write/apply_patch → PathGlob Write；web_fetch 的 `domain:` → Domain；其他工具带内容 → `recover(Some(tool), "unknown-tool-content", ..., Warning)`。

### 路径 glob（`crates/kiana-permissions/src/path_glob.rs`）

- `PathGlobPattern` 私有字段 `source/root/anchored/pattern/actions/compiled`；`pub(crate) fn is_compiled()`（:75）为 `compiled.as_ref().is_some_and(|c| !c.invalid)`；`pub(crate) fn unparsed(source, actions)`（:86）构造 `compiled: None`、`pattern: ""`；`pub(crate) fn invalid()`（:132）返回 `invalid: true` 的 `CompiledGlob`，其 `matches_path` 返回 **false**。
- **不存在 `is_unparsed()` 方法**，本切片新增 `pub(crate) fn is_unparsed(&self) -> bool { self.compiled.is_none() }`。
- `pub fn parse_glob(source, actions) -> Result<PathGlobPattern, RuleDiagnostic>`（:175）：`>1024` 字节、空 pattern、`!`/`#` 开头、含 `\`、`>64` 段、任一段 `..` → Err `invalid-glob`。
- `pub fn compile(pattern, roots)`：`allow_unclosed_class(false).add_line(...)`；matcher 空 → `invalid-glob`。因此 `Read(**/[)` 能过 `parse_glob`、只能在引擎编译阶段失败。
- `PermissionRule::matches` 的 PathGlob 分支：Deny/Ask 在 `!pattern.is_compiled()` 时返回 `action_matches || paths.next().is_some()`（fail-closed Tool-wide 命中来源）；Allow 要求 `pattern.is_compiled()`，未编译永不匹配。

### 引擎（`crates/kiana-permissions/src/policy.rs`）

- `PermissionEngine` 字段：`policy: RwLock<PermissionPolicy>`、`session_allow: Mutex<HashSet<String>>`、`glob_home: Option<PathBuf>`、`glob_diagnostics: Mutex<Vec<RuleDiagnostic>>`、`bypass_disabled: bool`。
- `new(mut policy)`：取 home + 局部诊断，`normalize_rule_paths(&mut policy, home, &mut diagnostics, 0)` 后存 `glob_diagnostics`。`with_glob_home` 用 get_mut 后 `compile_rule_paths(..., 0)`。
- `compile_rule_paths(policy, home, diagnostics, first_rule, ...)`：`first_rule == 0` 时清空 `glob_diagnostics`；对每条 PathGlob 规则 `compile(...)` 失败时推送诊断（`decision != Allow` → disposition 改 ToolWide；Allow 且 `code == "invalid-glob"` → severity 改 Warning）并 `set_compiled(CompiledGlob::invalid())`。
- `normalize_updated_rules(&self, policy, first_rule)`（:1402-1414）：**先锁 `glob_diagnostics` 再 normalize**。`set_rules`（:1416）first_rule=0；`add_rules`（:1428）first_rule=len；`add_workspace_root`（:1441）首根时 normalize(0)；`remove_workspace_roots`（:1461）只清 session allow。
- `from_settings_and_flags(cwd, settings, flags)`（:1079-1122）：`bypass_disabled = settings.is_some_and(settings_disable_bypass)`；`Some(None)` → `flags.mode.map(|m| Self::new(PermissionPolicy::new(m, cwd)))`；`Some(Some(engine))` → 用之；`None` → `from_env`，否则 **`if flags.mode.is_none() && flags.allow.is_empty() && flags.deny.is_empty() && flags.add_dirs.is_empty()` 时返回 None**（本切片须补 `ask.is_empty()`）→ `Self::new(PermissionPolicy::new(flags.mode.unwrap_or_default(), cwd))`；最后 `with_flags_and_bypass(flags, bypass_disabled)`。
- `settings_engine(value)`（:1173-1280）：null → None；非对象 → `Some(Some(new(default)))`；`mode` / `defaultMode`；roots 取 `addDirs` / `workspaceRoots` / `additionalDirectories`；**先 `rules` 数组 `if let Some(rule) = rule_from_settings_value(entry) { rules.push(rule) }`，再 `allow` → `deny` → `ask` 字符串数组 `entry.as_str().and_then(|spec| parse_cli_rule(spec, decision))`**；`off && !settings_disable_bypass(value)` → `Some(None)`；「无配置」判定 `mode.is_none() && rules.is_empty() && roots.len() == 1 && !settings_disable_bypass(value)` → None；最终 `Some(Some(new(policy)))`。doc 注释声称 rules 支持 `{allow:[...]}` 简写但**未实现**（既有漂移，本切片不改，报告说明）。
- `apply_flags(&self, flags)`（:1282-1320）：写锁内 mode/bypass；`first_rule = if policy.workspace_roots.is_empty() && !flags.add_dirs.is_empty() { 0 } else { policy.rules.len() }`；allow/deny 各 `for spec { if let Some(rule) = parse_cli_rule(spec, decision) { policy.rules.push(rule) } }`；roots.extend；`normalize_updated_rules(&mut policy, first_rule)`；锁外 `clear_session_allow()`。
- `rule_from_settings_value(value) -> Option<PermissionRule>`（:1987-2131）全部失败都是静默 `None`：`value.as_object()?`；`rule_decision(object.get("decision"))?`；形状顺序 argv → glob → domain → tool → command → path → pattern；globs 用 `PermissionRule::path_glob(actions, glob, decision)` **程序化构造、静默吞 `parse_glob` 错误**；domain 用 `normalize_domain_host(...).ok()?`；command 空白 → None；path 用宽容的 `parse_rule_actions`；`approved: true` 时 `origin` 必须是 `"builtin"`/`"custom"` 否则 None。仅被 `settings_engine` 与 policy.rs 一个单测引用。
- `rule` 构造辅助：`PermissionRule::tool(name, decision)`、`PermissionRule::path_glob(actions, source, decision) -> Option<Self>`（失败返回 None）。
- `pub fn policy(&self) -> PermissionPolicy`（Clone）、`pub fn mode()`、`pub fn evaluate(...)` 已公开。

### 已落地的 S1–S3 事实

- `RuleDiagnostic` / `RuleSeverity` / `RuleDisposition` / `RuleParseOutcome` / `parse_rule_spec` 已由 S1 落地并从 `lib.rs:99` 导出；`parse_cli_rule(spec, decision)` 是 `parse_rule_spec(...).rule` 的薄封装。
- `compile_rule_paths` 已把编译失败写进 `glob_diagnostics`，但**没有 `rule_diagnostics()` 公开读取者**，诊断目前只被 `policy.rs` 内部单测观察到。
- 既有测试 `crates/kiana-permissions/tests/rule_diagnostics.rs` 只有 `raw_is_truncated`（`!{汉🙂×110}` 的 Read 规则 → 1 条诊断，`raw` 与最终诊断 `raw` 均为 200 字符）。

### CLI（`crates/kiana-coding-agent`）

- `cli/args.rs`：字段 `permission_mode: Option<PermissionMode>`、`permission_allow: Vec<String>`、`permission_deny: Vec<String>`（:191-195）；`--allow=` 分支 `if parse_cli_rule(value, Allow).is_none() { push_error(format!("Invalid --allow rule \"{value}\"")) }` 且原串仍 push；`--allow` 下一 token 以 `-` 开头或缺值 → `push_error("--allow requires a rule value")`；`--deny` 同构；help :832-846（`--permission-mode <mode>`、`--allow <rule>`、`--deny <rule>`、`--yes, -y`、`--add-dir <dir>`，描述列 34）；golden `tests/golden/help.txt` :50-53 同序。
- **关键缺口**：`Bash(git *` 经 `recover()` 返回 `Some(Tool(bash))`，`parse_cli_rule(...).is_none()` 为 false → 现状既不报错也不退出 1。
- `app.rs:412-441`：解析出 `Args.diagnostics` 后逐条打印，存在 Error 时 `return Ok(1)`（**早于会话创建**，交互与 `--print` 都覆盖）——AC17 的进程级退出码由这里保证。
- `app.rs::apply_cli_permission_overrides(&created.session, &captures.parsed)` 定义 :2669-2697，返回 `()`：mode → add dirs → `permissions_disabled() && permission_mode.is_none()` 早退 → `filter_map(parse_cli_rule Allow).chain(filter_map(Deny))` → `add_permission_rules`。调用点 :2653。
- `app.rs::permission_flags_from_args` :2753-2760 是 `PermissionFlags` 全字段字面量 `{mode, allow, deny, add_dirs}`（只被 `install_default_mcp_sandbox_for_permissions` 使用），须补 `ask`。
- `tests/args.rs:1187-1193` 既有断言：`parse(&["--allow", "   "])` 诊断**精确等于** `error("Invalid --allow rule \"   \"")`；`permission_flags_reject_a_following_option_as_value` 依赖 `--deny requires a rule value`。两条都不得改动文案。
- `tests/permission_cli.rs` 是独立测试二进制，`flags_from_args`（:25-42）是 `PermissionFlags` 全字段字面量，须补 `ask`；**不能复用 `tests/cli_smoke.rs` 的私有 `run_cli`**，新进程级测试需自带 helper：复制其 `env_clear()` + 7 个环境变量（`PATH=/usr/local/bin:/usr/bin:/bin`、`HOME=<root>`、`KIANA_CODING_AGENT_DIR=<root>/agent`、`KIANA_PACKAGE_DIR=<package_root()>`、`KIANA_SKIP_VERSION_CHECK=1`、`KIANA_OFFLINE=1`、`FORCE_COLOR=0`、`TERM=dumb`）+ stdin null + stdout/stderr 重定向，外加 10s 轮询等待子进程退出。

### session 接线

- `kiana-session/src/agent_session/core_init.rs`（:180-320）：`permission_settings = effective_config.value().get("permissions")`；`permissions_disabled = PermissionEngine::configuration_disables(...)`；`permissions = PermissionEngine::from_settings_and_flags(cwd, permission_settings, &PermissionFlags::default()).map(Arc::new)`；无配置且未显式关闭 → 默认 Workspace 引擎。`config_diagnostics` = `settings_manager.layer_load_diagnostics()` + `effective_config.diagnostics().iter().map(ToString::to_string)` + `config_diagnostics_tail`（env / PREBUILT_RUNTIME_ENV_WARNING / memory / recovery / execution_refusal），随后 hooks 诊断 `extend`，再组装 `ConfigSnapshot { fingerprint, origins, diagnostics }`。**引擎诊断应在 tail 之后、hooks extend 之前追加**，按 `effective_config.diagnostics()` 的非空 `key_path` 去重（strict 优先）。
- `setup.rs::session_config_diagnostics(settings_manager, _cwd)`（:47-60）：`let (_, resolved, _) = settings_manager.resolved_with_layers();` → `layer_load_diagnostics()` + `resolved.diagnostics()`（过滤 `StrictDiagnosticKind::UnknownProfile`）`.map(ToString::to_string)`；`_cwd` 未用。由 `agent_session/mod.rs:783` 重导出。约束测试 `config_single_source.rs::session_diagnostics_keep_manager_layer_load_errors`（:193-227）：**无 permissions 配置**的 manager 上调用两次结果相等、修好后不含错误——引擎诊断为 0 条时不破坏。
- `permissions_api.rs::settings_config_diagnostics()`（:313-315）返回 `self.core.config_diagnostics()`。AC17 依赖 core_init 把引擎诊断并入；本切片只更新其 doc。
- `StrictDiagnostic`（`kiana-config/src/settings/strict.rs:122-140`）：`pub` 字段含 `key_path: String`（点号路径；根/语法错误为空）；`EffectiveConfig::diagnostics() -> &[StrictDiagnostic]`。
- `AgentSessionRuntimeDiagnostic`（`kiana-session/src/agent_session_services.rs:82`，构造 `new(kind: DiagnosticKind, message: impl Into<String>)` :148-156），从 `kiana_session::index` 导入（`app.rs:120`）。

### 其他已核实事实

- 磁盘/协议 JSON 走 `kiana_json`；settings 对象的条目 `raw` 用 `kiana_json::js_object::stringify(value)` 后再按字符截 200。
- `permissions_integration.rs` 里 `settings_with_permissions(json)` 写 `Settings.extra["permissions"]`；`create_local_approval_harness(permissions)` 用 `ConfigPaths` + `SettingsManager::create_with_config_paths` 写 user settings（`kiana_json::js_object::stringify_pretty`）；测试用 `run(async { ... })`，参照文件头 imports。
- `Cargo.lock` 与依赖不得变化；全套 JSON 序列化不得用 `serde_json`。

## 设计

### D1 `RuleDiagnostic::summary()`

在 `rule_parse.rs` 的 `impl RuleDiagnostic`（或相邻 `impl`）中新增：

```rust
/// 供 session / CLI 汇总通道使用的单行摘要：有 key_path 时带 key_path，否则省略前缀。
pub fn summary(&self) -> String {
    if self.key_path.is_empty() {
        format!("{}: {}", self.code, self.message)
    } else {
        format!("{}: {}: {}", self.key_path, self.code, self.message)
    }
}
```

`Display` 保持 `"{key_path}: {message}"` **不变**（AC13 依赖）；`Debug` 沿用 derive。

### D2 符号扩展：错误构造、key_path 覆盖、`Tool` 决策名

- `rule_parse.rs` 内的 `RuleParseOutcome` 构造器保持私有；在 `policy.rs` 需要「合成诊断不产出规则」与「恢复规则 + 自造诊断」的能力，因此：
  - 在 `policy.rs` 里写私有辅助 `fn synthesized_diagnostic(code, message, severity, disposition, raw, key_path) -> RuleDiagnostic`（直接构造 pub 字段，无需新 API）；
  - 恢复规则用现有公开构造器（`PermissionRule::tool(name, decision)`）；PathGlob 用 `parse_glob` 成功后的对象再 `set_compiled` 由引擎照常完成，或复用 `parse_rule_spec` 恢复路径已有的 `Approved`/unparsed 结果。
- `PermissionRule` 新增 `pub fn tool_decision_name(&self) -> Option<&str>` 之类判定**不需要**；GA 规则与「恰好 1 条诊断」测试通过 `matches` 行为断言即可（见 D5 测试设计），不新增 API 面。
- `PathGlobPattern` 新增 `pub(crate) fn is_unparsed(&self) -> bool { self.compiled.is_none() }`（`path_glob.rs`，紧挨 `is_compiled`）。
- `PermissionMode` 无改动。

### D3 引擎：解析诊断落盘 + `rule_diagnostics()`

字段与构造：

```rust
pub struct PermissionEngine {
    policy: RwLock<PermissionPolicy>,
    session_allow: Mutex<HashSet<String>>,
    glob_home: Option<PathBuf>,
    glob_diagnostics: Mutex<Vec<RuleDiagnostic>>,
    /// 解析阶段诊断（settings / CLI 条目），与 glob 编译诊断分开保存。
    parse_diagnostics: Mutex<Vec<RuleDiagnostic>>,
    /// 与 policy.rules 等长的 settings key_path；CLI 追加的规则为 None。
    rule_keys: Mutex<Vec<Option<String>>>,
    bypass_disabled: bool,
}
```

- 新增私有构造 `fn build(mut policy: PermissionPolicy, parse_diagnostics: Vec<RuleDiagnostic>, mut rule_keys: Vec<Option<String>>) -> Self`：`rule_keys.resize(policy.rules.len(), None)`；取 home；局部 `glob_diagnostics`；`normalize_rule_paths(&mut policy, home, &mut glob_diagnostics, 0, &rule_keys)`；组装。`new(policy)` 委托 `build(policy, Vec::new(), Vec::new())`。`with_glob_home` 在 get_mut 后同样传 `&rule_keys`（锁内克隆）。
- `normalize_rule_paths(policy, home, diagnostics, first_rule, keys: &[Option<String>])` 与 `compile_rule_paths(..., keys)` 增加 `keys` 参数；编译失败时 `d.key_path = keys.get(index).cloned().flatten().unwrap_or_default()`；**若 `keys[index]` 为 `Some` 且 `parse_diagnostics` 已含同 `key_path` + 同 `code` 的诊断，则不再 push**（unparsed 规则在 parse 阶段已有诊断，避免 AC13 的「恰好 1 条」被编译阶段重复计数；仍照常 `set_compiled(CompiledGlob::invalid())` 保持 fail-closed）。实现方式：把 parse 诊断的「key_path+code 集合」作为参数传入，或让 `compile_rule_paths` 接收 `&[RuleDiagnostic]` 只读切片并在内部比较；**不要**在持锁顺序上让 `glob_diagnostics` 套 `parse_diagnostics`。
- `pub fn rule_diagnostics(&self) -> Vec<RuleDiagnostic>`：先克隆 `parse_diagnostics`，再克隆 `glob_diagnostics`，顺序 = 解析发现顺序 + 规则序编译诊断；**不 drain**，可重复调用。锁顺序固定 policy → rule_keys → glob_diagnostics → parse_diagnostics；`rule_diagnostics()` 只碰后两者，不锁 policy。
- `normalize_updated_rules(policy, first_rule)`：先锁 `rule_keys` 克隆 + resize 到 `policy.rules.len()`，释放锁；再按现有逻辑锁 `glob_diagnostics` 调用 normalize（把克隆的 keys 传下去）。
- `set_rules`：first_rule=0，并清空 `parse_diagnostics` 与 `rule_keys`。`add_rules`：first_rule=len，`rule_keys` resize 补 None。

### D4 settings 条目解析：`settings_engine` 与 `rule_from_settings_value` 改造

保留 `rule_from_settings_value(&Value) -> Option<PermissionRule>` 作为**兼容薄壳**（policy.rs 单测仍用），新增：

```rust
fn rule_from_settings_value_with_diagnostics(
    value: &Value,
    context: Option<RuleDecision>,   // 数组上下文；rules 数组为 None
    key_path: &str,                  // "permissions.deny.3" / "permissions.rules.0"
) -> RuleParseOutcome
```

供 `settings_engine` 使用。决策表（全部**逐条**实现，不得合并条件绕过）：

| 输入 | 诊断 | 规则 |
|---|---|---|
| `allow`/`deny`/`ask` 数组，字符串 trim 非空 | `parse_rule_spec(spec, 数组 decision)` 的诊断（key_path 覆盖为该条目路径） | `parse_rule_spec` 的规则（Tool-wide / Global / unparsed 均已在其内恢复） |
| 同上，字符串 trim 为空 | `invalid-entry-type`（Error/Warning 按数组：allow Warning+Dropped；deny/ask Error+`downgraded-to-global`） | deny/ask → `Tool("*")`；allow → None |
| 同上，条目 42 / null / true / 数组 | 同上 `invalid-entry-type` | 同上 |
| `rules` 数组，字符串 | `invalid-entry-type` + Dropped + Error | None（**不走 `parse_rule_spec`**） |
| `rules` 数组，非对象（数字/null/布尔/数组） | 同上 | None |
| `rules`/数组内对象：形状解析成功 | 无 | 规则（见下逐形状） |
| 对象：`decision` 缺失或非法，无数组上下文（`rules`） | 1 条 `invalid-rule-decision`（Error/Dropped） | None |
| 对象：`decision` 缺失或非法，有数组上下文 | 1 条 `invalid-rule-decision`（作者更宽松→Error，否则 Warning；按 Allow<Ask<Deny 宽松序），Dropped **指诊断处置**，规则保留并采用数组 decision | 规则 |
| 对象：`decision` 合法但与数组不同 | 1 条 `invalid-rule-decision`，采用数组 decision | 规则 |
| 对象：`decision` 合法且相同 | 无 | 规则 |
| 对象：无任何形状键（如 `{}`） | **恰 1 条** `invalid-entry-type`（Error；数组上下文 deny/ask → `downgraded-to-global` 并使用 `Tool("*")`；allow → Dropped） | 按上下文恢复；不再叠加 decision 诊断（`{}` 的 decision 缺失不报，保证 AC16 恰 1 条） |
| 对象：`argv` 非「全字符串非空数组」 | `invalid-entry-type` | 恢复：对象含字符串 `tool` → Tool-wide；否则 deny/ask Global `Tool("*")`；allow None |
| 对象：`glob` 非字符串 / `actions` 缺失或非数组或反序列化失败 | `invalid-entry-type` | 同上 |
| 对象：`glob` + 合法 actions，但 `parse_glob` Err | `invalid-glob`（Error；数组上下文 deny/ask → ToolWide） | deny/ask 构 unparsed PathGlob（fail-closed Tool-wide）；allow None + Dropped + Warning |
| 对象：`domain` 非字符串 | `invalid-entry-type` | 同上恢复 |
| 对象：`normalize_domain_host` Err | `invalid-domain` | deny/ask → `Tool("web_fetch")` ToolWide；allow None |
| 对象：`tool` 非字符串（但存在其他形状键） | `invalid-entry-type` | 恢复 |
| 对象：`command` 类型非法 / 空白文本 | `invalid-entry-type` | deny/ask → `Tool("bash")` ToolWide；allow None |
| 对象：`path`/`pattern` 非字符串 | `invalid-entry-type` | 恢复 |
| 对象：`approved: true` 且 `origin` 非 `builtin`/`custom` | `invalid-entry-type` | 恢复 |
| 对象：`glob` 成功但引擎编译失败 | 由 D3 的编译通道产生（deny/ask → `downgraded-to-tool-wide`；allow → Warning + Dropped） | 规则保留（unparsed / invalid compiled） |

说明与取舍：

- **诊断只报第一条失败就返回**（与 `parse_rule_spec` 一致），避免一个条目刷出多条同类诊断；`{}` 的「无形状」优先于「decision 缺失」，从而 AC16 恰 1 条。
- 对象条目的 `raw` 用 `kiana_json::js_object::stringify(value)` 后截 200；字符串条目 `raw` = 原串截 200（`parse_rule_spec` 已做）。
- 数组上下文里对象 `decision` 与数组冲突时，**采用数组 decision**；若对象 decision 更宽松（Allow 在 deny/ask 数组里）→ Error，否则 Warning。
- `rules` 数组**只接受对象**：字符串/其他类型直接 `invalid-entry-type` + Dropped + Error，不进入 `parse_rule_spec`。D9 明示。
- 恢复规则的「工具名来源」：对象里字符串 `tool` → `Tool(tool)`；没有则 deny/ask `Tool("*")`（Global），allow 丢弃。
- `settings_engine` 的「是否有配置」判定改为：

```rust
let has_rules_config = value.get("rules").and_then(Value::as_array).is_some_and(|a| !a.is_empty());
let has_array_config = ["allow", "deny", "ask"].iter()
    .any(|key| value.get(*key).is_some());
let has_boundary_keys = ["blockReadsOutsideWorkingDirectories",
    "blockWritesOutsideWorkingDirectories", "denyInsteadOfPrompting"]
    .iter().any(|key| value.get(*key).is_some());
if mode.is_none() && !has_rules_config && !has_array_config && !has_boundary_keys
    && roots.len() == 1 && !settings_disable_bypass(value) && parse_diagnostics.is_empty() {
    return None;
}
```

（边界键在 S5 消费行为，本切片只把它们算进「有配置」，避免 S5 再改判定。）
- `off && !settings_disable_bypass(value)` → `Some(None)` **保持现状**：该层显式关闭后规则不生效，诊断随之丢弃；列为已知偏差，报告写明。
- 非对象 `permissions` 不新增引擎诊断：strict schema 已报 `key_path == "permissions"`，session 侧按 key_path 去重；报告写明。
- `settings_engine` doc 注释与实现的漂移（rules 简写）报告写明，不在本切片修。
- 诊断顺序：`rules` → `allow` → `deny` → `ask`（保持现有遍历序），`rule_diagnostics()` 因此对 settings 而言是稳定的。

### D5 `apply_flags`：CLI overrides 不再丢弃

- `PermissionFlags` 增加 `pub ask: Vec<String>`（默认空）。
- `from_settings_and_flags` 的空判定补 `flags.ask.is_empty()`；`PermissionFlags` 的 9 处字面量中，全字段字面量只有两处：`app.rs:2753`（`permission_flags_from_args`）与 `tests/permission_cli.rs:25`；其余 7 处用 `..Default::default()` 无需改。
- `apply_flags` 内 allow / deny / ask 各自遍历：

```rust
for (spec, decision) in flags.allow.iter().map(|s| (s, Allow))
    .chain(flags.deny.iter().map(|s| (s, Deny)))
    .chain(flags.ask.iter().map(|s| (s, Ask)))
{
    let outcome = parse_rule_spec(spec, decision);
    if spec.trim().is_empty() {
        // 空白串：parse_rule_spec 无诊断；合成 invalid-entry-type，deny/ask Global，allow dropped
        ...
    }
    for d in outcome.diagnostics { parse_diagnostics.push(d) } // key_path 为空
    if let Some(rule) = outcome.rule { policy.rules.push(rule); rule_keys.push(None) }
}
```

  CLI 文本规则的诊断 `key_path` 保持空串（无文件位置）；`summary()` 会输出 `"code: message"`。规则保留时 `rule_keys` 同步 push None；`first_rule` 计算与 `normalize_updated_rules` 不变。
- 空白 `--allow "   "` 的合成诊断：`invalid-entry-type` + Dropped + Warning（allow）；`--deny/--ask` 空白 → `Tool("*")` + `downgraded-to-global` + Error。CLI 层（args.rs）随后仍会因 `rule.is_none() && diagnostics.is_empty()` 走**旧精确文案**（见 D6），不会被这条引擎诊断改变。

### D6 CLI：`--ask`、错误退出、help

`cli/args.rs`：

- 字段 `pub permission_ask: Vec<String>`，doc `/// --ask 规则（在审批前强制询问）。`（英文 doc 注释保持仓库惯例；人读文案中文）。紧挨 `permission_deny`。
- `--ask=` 分支与 `--allow=`/`--deny=` 同构：`let outcome = parse_rule_spec(value, Ask); let is_error = outcome.diagnostics.iter().any(|d| d.severity == RuleSeverity::Error); if is_error { push_error(format!("Invalid --ask rule \"{value}\": {}: {}", d.code, d.message) 聚合) } else if outcome.rule.is_none() && outcome.diagnostics.is_empty() { push_error(format!("Invalid --ask rule \"{value}\"")) }`；原串仍 push（现有 `--allow` 行为保持）。
- `--allow` / `--deny` 同样改为 `parse_rule_spec` 判定：有 **Error** 诊断 → `push_error`（message 聚合所有 Error 诊断的 `code: message`，以 `; ` 连接，前缀 `Invalid --allow rule "<原串>": `）；只有 Warning 或无诊断且 `rule.is_none()` → **保留旧精确文案** `Invalid --allow rule "   "`（AC17 与既有测试）。`--deny` 同构。Warning 诊断不在 args 阶段打印（留给运行时诊断通道，避免重复）。
- `--allow`/`--deny`/`--ask` 的「下一 token 以 `-` 开头或缺值」分支保留原文案（`--ask requires a rule value` 新增）。
- help 在 `--deny <rule>` 之后插入 `  --ask <rule>`（描述列 34），同步 `tests/golden/help.txt`。

`app.rs`：

- `permission_flags_from_args` 补 `ask: args.permission_ask.clone()`。
- `apply_cli_permission_overrides` 改为返回 `Vec<AgentSessionRuntimeDiagnostic>`：
  - mode / add dirs 两个分支不产诊断；
  - `permissions_disabled() && permission_mode.is_none()` 早退时返回空；
  - allow / deny / ask 各自 `parse_rule_spec`（空白串合成诊断，与 `apply_flags` 同口径），Warning → `DiagnosticKind::Warning`，Error → `DiagnosticKind::Error`，message 用 `RuleDiagnostic::summary()`；
  - 合法规则照 old 逻辑 `add_permission_rules`。
- 调用处 :2653 改为 `let overrides = apply_cli_permission_overrides(...); diagnostics.extend(overrides);`，位置落在现有诊断汇总之后、`report_diagnostics` 之前（具体以 `agent_session` 构建后的现有汇总代码为准）。

### D7 session 接线：core_init 与 setup

`core_init.rs`（在 `config_diagnostics_tail` 组装完成后、hooks `extend` 之前）：

```rust
if let Some(engine) = permissions.as_ref() {
    let strict_keys: HashSet<&str> = effective_config.diagnostics().iter()
        .map(|d| d.key_path.as_str()).filter(|k| !k.is_empty()).collect();
    for diagnostic in engine.rule_diagnostics() {
        if !diagnostic.key_path.is_empty() && strict_keys.contains(diagnostic.key_path.as_str()) {
            continue; // strict schema 优先
        }
        config_diagnostics.push(diagnostic.summary());
    }
}
```

`permissions` 是 `Option<Arc<PermissionEngine>>`，本切片已把它在 hooks 构建前确定（现有顺序如此），无需移动构造点。

`setup.rs::session_config_diagnostics(settings_manager, cwd)`（`_cwd` 改名 `cwd`）：

- 构造 `let engine = PermissionEngine::from_settings_and_flags(cwd, resolved.value().get("permissions"), &PermissionFlags::default());`
- 收集 strict 诊断的 `(key_path) -> ()` 集合（仅非空），构建 `Vec<String>`：strict 诊断在前，引擎 `rule_diagnostics()` 的 `summary()` 在后，跳过 key_path 与 strict 非空 key_path 相同者。
- 返回类型不变（`Vec<String>`）。`config_single_source.rs` 的既有测试在无 permissions 配置时引擎为 None 或诊断为空，两处返回一致——须实跑确认。

`permissions_api.rs::settings_config_diagnostics()` 只更新 doc（说明含引擎规则诊断）。

### D8 测试落点与写法

`crates/kiana-permissions/tests/rule_diagnostics.rs` 新增五个测试（保留 `raw_is_truncated`）：

- 引擎构造 helper（测试内私有）：`fn engine_with(settings: Value, cwd: &Path) -> PermissionEngine` = `PermissionEngine::from_settings_and_flags(&cwd.to_string_lossy(), Some(&settings), &PermissionFlags::default()).expect("engine")`；调用方 `tempfile::tempdir()` 的路径先 canonicalize（引擎 normalize 需要绝对路径）。
- 请求 helper：`engine.evaluate(&PermissionRequest { ... })` 的现有构造方式从 `security_baseline.rs` / `read_boundary.rs` 抄，不要另造。
- AC16 的 bypass 观察：`{"permissions":{"mode":"bypass", ...}}`——但注意 `settings_disable_bypass` 会读 `disableBypassPermissions`，测试里不要带该键。
- **AC19 守恒**：只枚举 parse 阶段失败的输入；不要包含「allow 的 PathGlob 编译失败但规则仍保留」这一 retained-inert 特例（该规则在 policy 中存在但永不匹配，disposition 为 Dropped 却计数在规则集，会破坏等式），在测试注释里点名排除。
- 等价断言写法：`assert_eq!(diagnostics.len(), 1, "{diagnostics:#?}")`，再逐字段断言；`disposition` 比较用枚举；`code` 比较字符串。

`crates/kiana-session/tests/permissions_integration.rs` 新增 `malformed_permission_rule_is_reported`：直接用现有 `create_local_approval_harness(json!({"deny":["Bash(git *"]}))`（它把内容写成 user settings 并建 harness），`let diagnostics = harness.session.settings_config_diagnostics();` 断言 `diagnostics.iter().any(|d| d.contains("permissions.deny.0"))` 且 `any(|d| d.contains("unbalanced-bracket"))`；`harness.cleanup()` 与 `run(async { ... })` 按文件既有模式收尾。

`crates/kiana-coding-agent/tests/args.rs`：扩展 `invalid_permission_rule_is_an_error`——保留 `--allow "   "` 精确断言，新增 `--deny "Bash(git *"` 诊断 `level == Error` 且含原串；`--ask` 合法值不产诊断、非法值产 Error。

`crates/kiana-coding-agent/tests/permission_cli.rs`：`flags_from_args` 补 `ask`；`parses_all_permission_flags` 补 `--ask "Read(./src/**)"` 断言；新增进程级 `invalid_permission_rule_exits_1_in_print_mode`（自带 `run_cli` helper 复制自 `cli_smoke.rs:38-97` 的 env/重定向设置 + 10s 轮询）。

### D9 与 plan 的已知偏差（报告中逐条说明）

1. `rg "Ignored malformed"` 的 3 处命中在 `kiana-interactive/src/components/permissions_dialog.rs:329,354,362`，属 S6（AC18）；本切片不改，AC19 的零命中只对 `kiana-permissions` / `kiana-session` / `kiana-coding-agent` 成立。
2. skills 的 `parse_allowed_tool` 封装点在 `kiana-resources/src/skills/activation.rs`，属 S6 改文件清单；本切片不覆盖，AC19 的「skills 封装」路径不验。
3. `off` 层（`disableBypassPermissions` 语义）显式关闭后规则不生效，引擎诊断随 `Some(None)` 丢弃。
4. 非对象 `permissions` 不新增引擎诊断（strict schema 已报 `permissions`），靠 session 去重避免重复。
5. `settings_engine` doc 注释的 rules 简写漂移不在本切片修。
6. AC17 的 `args.rs` 既有精确文案断言保持不变；`--allow` 合法但 Warning 的诊断只在运行时报一次。

## 硬性约束

1. 不得执行 `git commit`、`git push`、`git stash`、`git reset`、`git checkout` 等任何改写仓库状态或历史的操作；改动留在工作区。
2. 不升级、不新增任何依赖；`Cargo.lock` 必须零变化（`git diff -- Cargo.lock` 为空）。
3. 禁止用 `cargo fmt` 修改既有文件，只能 `cargo fmt --check`。改动前基线（本机实测，2026-11-28）：
   - `cargo fmt --check -p kiana-permissions` 退出 0、0 处差异；
   - `cargo fmt --check -p kiana-coding-agent` 退出 0、0 处差异；
   - `cargo fmt --check -p kiana-session` 退出 1、**54 处差异、18 个文件**（既有基线，其中 `src/agent_session/core_init.rs` 2 处属基线）。
   本切片在 `kiana-permissions` 与 `kiana-coding-agent` 的所有改动（含新增测试）必须保持 0 差异；`kiana-session` 的改动不得让差异总数超过 54 或文件数超过 18。统计命令：`grep -c '^Diff in '`，按文件聚合 `grep '^Diff in ' <log> | sed -E 's/:[0-9]+:?$//' | sort -u | wc -l`。报告里贴改后计数。
4. 不得删除既有用例、不得新增 `#[ignore]`、不得放宽既有断言。**只允许改触点表内的既有测试文件**（`rule_diagnostics.rs`、`permissions_integration.rs`、`args.rs`、`permission_cli.rs`、`golden/help.txt`），且只做**追加**或最小必要修改；`policy.rs`、`rule_parse.rs`、`path_glob.rs` 内的既有 `#[cfg(test)]` 单测**不得修改**，必须原样通过。特别地：
   - `policy.rs::malformed_rule_actions_do_not_widen_the_rule` 依赖 `rule_from_settings_value` 对 `path` 形状的 `actions: "write"` **保持宽容**（返回规则、不匹配任何动作）。新诊断不覆盖 path 形状的 actions 类型错误。
   - `policy.rs::rules_round_trip_through_settings_json` 要求 `to_settings_value` → `rule_from_settings_value` 往返后 `policy().rules` 与原规则**完全相等**；对象解析必须复用既有构造路径（`PermissionRule::command/path/tool/exact_command` + `with_reason`），不得改变任何字段。
   - `policy.rs::cli_rule_syntax_is_parsed` 要求 `parse_cli_rule("   ", Allow)` 仍为 `None` 且不 panic。
   - `policy.rs::malformed_permissions_object_does_not_disable_the_engine` 要求非对象 `permissions: 5` 仍启用 default 引擎。
5. 测试不得在 `ENV_LOCK` 之外修改进程环境变量；本切片新增用例**一律不得调用 `std::env::set_var` / `remove_var`**。`permission_cli.rs` 的进程级测试通过 `Command::env_clear()` + 显式环境变量构造子进程，属既有 `cli_smoke.rs` 模式，允许。
6. 落盘/协议 JSON 走 `kiana-json`：settings 对象条目的 `raw` 用 `kiana_json::js_object::stringify` 后按字符截 200；不得用 `serde_json::to_string` 生成写盘/诊断 JSON，不得使用 `sort_js_keys`（会改变既有键序）。
7. 保持单线程 `LocalSet` 语义：会话相关新增代码不得引入线程；取消仍用 `CancellationToken`（本切片无新增异步取消逻辑）。`kiana-permissions` 保持同步。
8. 只改「触点表」列出的文件；发现必须触及其它文件时，先在报告「未做/偏离」里说明理由，不要静默扩大范围。
9. 不修改 `reference_project/`、`CLAUDE.md`、`ARCHITECTURE.md`、`docs/implementation/`、`schemas/`；`docs/plans/` 只写 `WP04-S4_result.md`（不要碰 `README.md`、`ROADMAP.md`、`slices/` 下的既有文件）。
10. 新增注释/文档全部中文；`Display`/`summary()` 的 key_path、code、disposition 字符串保持英文；CLI 既有英文文案（`Invalid --allow rule "..."`、`--deny requires a rule value`）逐字保留。
11. **`cargo test` 不得作为验收门禁**；门禁一律用 `cargo nextest run`。新增测试必须能在 nextest 下独立通过。
12. `cargo check` 的 `--tests` 每包只出现一次；clippy/fmt 的退出码重定向到文件后单独 `echo $?`。
13. 严格保持锁次序：`policy` → `rule_keys` → `glob_diagnostics` → `parse_diagnostics`。`rule_diagnostics()` 只克隆后两者，不取 `policy` 写锁；`normalize_updated_rules` 先克隆 `rule_keys` 并释放锁，再锁 `glob_diagnostics`。不得在持 `glob_diagnostics` 锁时再锁 `parse_diagnostics`（改为传入只读切片）。
14. `settings_config_diagnostics()` 返回类型保持 `Vec<String>`；`apply_cli_permission_overrides` 的调用点必须把返回值并入既有诊断汇总，不得只打印。

## 触点表（只允许改这些文件）

生产代码：

| 文件 | 改动 |
|---|---|
| `crates/kiana-permissions/src/rule_parse.rs` | 新增 `RuleDiagnostic::summary()`；其余不动 |
| `crates/kiana-permissions/src/path_glob.rs` | 新增 `pub(crate) fn is_unparsed()`（紧挨 `is_compiled`） |
| `crates/kiana-permissions/src/policy.rs` | `PermissionFlags.ask`；引擎字段/构造/`rule_diagnostics()`；`rule_from_settings_value_with_diagnostics`；`settings_engine` 判定；`apply_flags`；`normalize_*` 传 keys |
| `crates/kiana-session/src/agent_session/core_init.rs` | 引擎诊断并入 `config_diagnostics`（hooks extend 之前、按 strict key_path 去重） |
| `crates/kiana-session/src/agent_session/setup.rs` | `session_config_diagnostics` 用 `cwd` 建引擎并追加诊断 |
| `crates/kiana-session/src/agent_session/permissions_api.rs` | 仅更新 doc 注释 |
| `crates/kiana-coding-agent/src/cli/args.rs` | 新增 `permission_ask`、`--ask` 分支、`--allow/--deny` 改 `parse_rule_spec` 判定、help 行 |
| `crates/kiana-coding-agent/src/app.rs` | `permission_flags_from_args` 补 `ask`；`apply_cli_permission_overrides` 返回诊断并并入汇总 |

测试与夹具：

| 文件 | 改动 |
|---|---|
| `crates/kiana-permissions/tests/rule_diagnostics.rs` | 追加 AC13/14/15/16/19 五个测试；保留 `raw_is_truncated` |
| `crates/kiana-session/tests/permissions_integration.rs` | 追加 `malformed_permission_rule_is_reported` |
| `crates/kiana-coding-agent/tests/args.rs` | 扩展 `invalid_permission_rule_is_an_error`；新增 `--ask` 断言 |
| `crates/kiana-coding-agent/tests/permission_cli.rs` | `flags_from_args` 补 `ask`；`parses_all_permission_flags` 补 `--ask`；追加进程级 `invalid_permission_rule_exits_1_in_print_mode` |
| `crates/kiana-coding-agent/tests/golden/help.txt` | 在 `--deny <rule>` 后加 `--ask <rule>` 一行 |

报告：`docs/plans/slices/WP04-S4_result.md`。

明确不动：`kiana-permissions/src/lib.rs`（`summary()` 是方法、`is_unparsed` 是 `pub(crate)`，预计无需导出；若编译确需，先在报告说明）、`kiana-interactive/**`（S6）、`kiana-resources/**`（S6）、`tests/common/**`、`tests/session_support/**`、`tests/cli_smoke.rs`（只作 helper 模板参考）。

## 构建与自检

```bash
export RUSTC_WRAPPER=
export CARGO_TARGET_DIR=/data/cargo-target

# 编译
cargo build -p kiana-env
cargo check -p kiana-permissions --tests
cargo check -p kiana-session --tests
cargo check -p kiana-coding-agent --tests

# 选择器自检（匹配数必须 > 0）
cargo nextest list -p kiana-permissions --test rule_diagnostics
cargo nextest list -p kiana-session --test permissions_integration -E 'test(malformed_permission_rule_is_reported)'
cargo nextest list -p kiana-coding-agent --test args -E 'test(invalid_permission_rule_is_an_error)'
cargo nextest list -p kiana-coding-agent --test permission_cli -E 'test(invalid_permission_rule_exits_1_in_print_mode)'

# 新增验收（必须用 nextest）
cargo nextest run -p kiana-permissions --test rule_diagnostics
cargo nextest run -p kiana-session --test permissions_integration
cargo nextest run -p kiana-coding-agent --test args
cargo nextest run -p kiana-coding-agent --test permission_cli

# 既有回归（不修改，只跑）
cargo nextest run -p kiana-permissions
cargo nextest run -p kiana-session --test config_single_source
cargo nextest run -p kiana-coding-agent --test cli_smoke

# 全量（三 crate；已知时序 flake 允许重试两次并注明）
cargo nextest run -p kiana-permissions -p kiana-session -p kiana-coding-agent

# 诊断通道口径
rg "Ignored malformed" crates | tee /tmp/wp04-s4-ignored.txt | wc -l   # 期望 3，全部在 kiana-interactive
rg -n "parse_cli_rule\(" crates --glob '*.rs' | tee /tmp/wp04-s4-parse-cli.txt

# 依赖面与格式
git diff -- Cargo.lock
cargo fmt --check -p kiana-permissions > /tmp/wp04-s4-fmt-perm.txt 2>&1; echo $?
cargo fmt --check -p kiana-coding-agent > /tmp/wp04-s4-fmt-agent.txt 2>&1; echo $?
cargo fmt --check -p kiana-session > /tmp/wp04-s4-fmt-session.txt 2>&1; echo $?
grep -c '^Diff in ' /tmp/wp04-s4-fmt-session.txt
grep '^Diff in ' /tmp/wp04-s4-fmt-session.txt | sed -E 's/:[0-9]+:?$//' | sort -u | wc -l

# clippy：开工前先记录基线，收尾逐行 diff
cargo clippy -p kiana-permissions -p kiana-session -p kiana-coding-agent --all-targets --message-format=short 2>&1 | grep -E 'warning:|error:' | sort | uniq -c > /tmp/wp04-s4-clippy-baseline.txt
# ……改代码与测试……
cargo clippy -p kiana-permissions -p kiana-session -p kiana-coding-agent --all-targets --message-format=short 2>&1 | grep -E 'warning:|error:' | sort | uniq -c > /tmp/wp04-s4-clippy-after.txt
diff /tmp/wp04-s4-clippy-baseline.txt /tmp/wp04-s4-clippy-after.txt

# 工作区
git diff --stat
git status --short
find crates -name '*.snap.new'
```

已知环境限制：`kiana-session` 的个别用例依赖 bwrap；若出现 `bwrap: loopback: Failed to create NETLINK_ROUTE socket: Operation not permitted`，用 `KIANA_SANDBOX=landlock` 补充复跑并在报告注明，不得修改用例绕过。已知时序 flake 重试两次，仍失败如实报告。

## 完成定义

- [ ] `RuleDiagnostic::summary()` 落地：空 `key_path` 输出 `"{code}: {message}"`，非空输出 `"{key_path}: {code}: {message}"`；`Display` 仍为 `"{key_path}: {message}"`。
- [ ] `PermissionEngine::rule_diagnostics() -> Vec<RuleDiagnostic>` 公开、可重复调用、顺序 = parse 诊断（发现序）+ glob 编译诊断（规则序）；`PathGlobPattern::is_unparsed()` 落地并在 unparsed 规则上跳过编译期重复诊断（同 key_path + 同 code 判重；仍 `set_compiled(invalid)` 保持 fail-closed）。
- [ ] `PermissionFlags` 有 `ask: Vec<String>`；`from_settings_and_flags` 空判定含 `ask`；全仓 `PermissionFlags` 字面量编译通过（9 处，只有 `app.rs::permission_flags_from_args` 与 `permission_cli.rs::flags_from_args` 是全字段字面量）。
- [ ] `settings_engine` 的「无配置」判定含 `parse_diagnostics.is_empty()`、三个数组键与三个边界键；`off` 的 `Some(None)` 保持。
- [ ] `rule_from_settings_value_with_diagnostics` 按任务书 D4 决策表实现；`rule_from_settings_value` 薄壳保留且行为不变（既有单测通过）。
- [ ] `apply_flags` 对 allow/deny/ask 全部走 `parse_rule_spec`，诊断入 `parse_diagnostics`，规则入 policy 时 `rule_keys` 同步补 `None`；空白串按 D5 合成诊断。
- [ ] `crates/kiana-permissions/tests/rule_diagnostics.rs` 恰有 6 个测试：`raw_is_truncated`、
      `diagnostics_have_key_path_code_and_disposition`（AC13）、
      `invalid_deny_ask_downgrade_to_action_tool_wide`（AC14，`"mode":"workspace"`）、
      `invalid_allow_is_dropped_and_never_grants`（AC15，`"mode":"workspace"`）、
      `entry_type_and_decision_errors`（AC16，bypass 观察）、
      `every_invalid_rule_produces_a_diagnostic`（AC19，守恒，仅 parse 阶段失败输入）。
- [ ] AC13 逐条断言（1 条、key_path=`permissions.deny.0`、code=`unbalanced-bracket`、Error、DowngradedToToolWide、raw 含原串且 ≤200、Display 前缀、两次调用相等）全部落地。
- [ ] AC14 断言：read/ls/grep/find 越界全部 Deny；write 非 Deny；bash Ask；web_fetch Deny；三条诊断 code/disposition/key_path 精确。
- [ ] AC15 断言：三条 dropped/Warning；三处请求均非 Allow；无 Tool-wide Allow。
- [ ] AC16 七个场景全部落地，`ask:[{}]` 恰 1 条 `invalid-entry-type`，`rules:["Bash"]` 为 `invalid-entry-type` + Dropped/Error，deny+`decision:"allow"` 仍 Deny。
- [ ] AC17：`permissions_integration.rs::malformed_permission_rule_is_reported` 通过（含 `permissions.deny.0` 与 `unbalanced-bracket`）；`args.rs::invalid_permission_rule_is_an_error` 扩展且旧精确文案断言保留；`permission_cli.rs::invalid_permission_rule_exits_1_in_print_mode` 进程级退出 1、stderr 含原规则、不挂起；`--ask` 合法值不报错并进引擎。
- [ ] AC19：每个非法输入至少 1 条诊断；守恒等式成立；严重度只有 Error/Warning；`kiana-permissions` 与 `kiana-session` 内 `Ignored malformed` 零命中（`kiana-interactive` 3 处属 S6，报告说明）；`rg -n "parse_cli_rule\(" crates --glob '*.rs'` 生产命中只剩 `policy.rs` 薄封装定义（报告列出全部命中并解释）。
- [ ] `--ask` 进入 help 且 `tests/golden/help.txt` 同步；`--ask requires a rule value` 缺值分支有测试或报告说明（若仅由 `--allow` 同构覆盖，说明即可）。
- [ ] 新增验收 4 条 nextest 命令全部通过；`config_single_source`、`cli_smoke` 回归通过；三 crate 全量零失败（已知 flake 重试后通过并注明）。
- [ ] `kiana-permissions` / `kiana-coding-agent` fmt 零差异；`kiana-session` fmt 差异不超过 54 处/18 文件；clippy 与开工基线逐行一致；`Cargo.lock` 零差异；`find crates -name '*.snap.new'` 为空。
- [ ] 未删除用例、未新增 `#[ignore]`、未放宽断言；未修改既有 `#[cfg(test)]` 单测；新增注释为中文。
- [ ] `docs/plans/slices/WP04-S4_result.md` 报告包含六节：
      1. 改动文件与每个文件的行为变化；
      2. 新增验收的原始命令与结果（逐用例列出关键断言结论，AC13–AC19 一一对应）；
      3. 回归与自检的原始命令与结果（fmt 计数、clippy 基线 diff、`rg` 命中清单、`Cargo.lock`）；
      4. 与任务书的偏差（逐条理由；**必须覆盖「与 plan 的已知偏差」第 1–6 条**：interactive 3 处属 S6、skills 属 S6、`off` 层丢弃、非对象 permissions 不新增诊断、settings_engine doc 漂移、args 既有文案保留）；
      5. 未做/偏离（如有，逐条理由；若发现并修复了产品缺陷单列）；
      6. `git status --short` 与 `git diff --stat` 原始输出。
